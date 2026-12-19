//! Slot-local views never use the public active route as an input. An old
//! reader must see its own accepted prefix even after another release opens.
use super::super::{placement, program, ty};
use super::{lit, quote, registry, table, Address, Definition, Object, Result};
use serde::Deserialize;
use serde_json::value::RawValue;
use std::collections::{BTreeMap, BTreeSet};
use typeql_protocol::{
    read_manifest::generation_table,
    refresh::{fingerprint, HistorySchema, RefreshPlan, SchemaProfile},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Format {
    source: String,
    schema_version: u64,
    version: u64,
    input_table: String,
    layout: Box<RawValue>,
    columns: Box<RawValue>,
}

type Formats = BTreeMap<u64, HistorySchema>;
#[derive(Default)]
pub(crate) struct Catalog {
    formats: BTreeMap<String, Formats>,
    checks: BTreeMap<String, String>,
    projections: BTreeMap<String, (Vec<Address>, Option<String>)>,
}

impl Catalog {
    pub fn parse(bytes: &[u8], input: &str) -> Result<Self> {
        let rows: Vec<Format> =
            serde_json::from_slice(bytes).map_err(|_| "server: invalid --schemas array")?;
        let mut catalog = Self::default();
        let mut used = BTreeSet::new();
        for row in rows {
            let (path, name) = row
                .source
                .rsplit_once('.')
                .ok_or("server: expected qualified source")?;
            if path != input
                || name.is_empty()
                || row.schema_version == 0
                || row.input_table.trim().is_empty()
                || row.input_table.contains(['.', '\0'])
                || row.input_table.chars().count() > 255
                || matches!(row.input_table.as_str(), "SCHEMAS" | "BATCHES")
                || !used.insert(row.input_table.clone())
            {
                return Err("server: invalid or shared history carrier in --schemas".into());
            }
            let schema = HistorySchema {
                version: row.version,
                address: Address {
                    database: path.into(),
                    table: row.input_table,
                },
                layout: registry::parse_layout(row.layout.get()).map_err(|e| e.to_string())?,
                columns: registry::unique(row.columns.get()).map_err(|e| e.to_string())?,
            };
            schema.validate_state_columns()?;
            if catalog
                .formats
                .entry(row.source)
                .or_default()
                .insert(row.schema_version, schema)
                .is_some()
            {
                return Err("server: repeated input schema version".into());
            }
        }
        Ok(catalog)
    }
    pub fn observe(&mut self, plan: &RefreshPlan) -> Result<()> {
        let d = &plan.definition;
        if d.view {
            if let Some(input) = &d.input {
                let formats = self
                    .formats
                    .get(&input.scan())
                    .ok_or_else(|| format!("server: missing --schemas for {}", input.scan()))?;
                for schema in formats.values() {
                    d.validate_history_schema(schema, SchemaProfile::Snowflake)?;
                }
                let versions: BTreeSet<_> = formats.values().map(|s| s.version).collect();
                if !versions.iter().eq(d
                    .history
                    .as_ref()
                    .ok_or("server: missing view history")?
                    .branches
                    .keys())
                {
                    return Err(format!(
                        "server: incomplete history formats for {}",
                        input.scan()
                    ));
                }
            } else if plan
                .view_query
                .as_deref()
                .is_none_or(|sql| !program::one_query(sql.trim().trim_end_matches(';')))
            {
                return Err(format!(
                    "server: no independent view projection for {}",
                    d.target
                ));
            }
            if let Some(sql) = &plan.view_check {
                if !program::one_query(sql.trim().trim_end_matches(';')) {
                    return Err("server: invalid view validation".into());
                }
                self.checks.insert(d.target.clone(), sql.clone());
            }
            self.projections.insert(
                d.target.clone(),
                (plan.reads.clone(), plan.view_query.clone()),
            );
        }
        Ok(())
    }

    pub fn reads(&self, d: &Definition) -> &[Address] {
        self.projections
            .get(&d.target)
            .map_or(&[], |p| p.0.as_slice())
    }
    pub fn query(&self, d: &Definition) -> Option<&String> {
        self.projections.get(&d.target)?.1.as_ref()
    }
    pub fn formats(&self, d: &Definition) -> Option<&Formats> {
        self.formats.get(&d.input.as_ref()?.scan())
    }

    // Only edges between views affect creation order. Physical tables have
    // already been provisioned and are independent of their refresh order.
    pub fn ordered<'a>(
        &self,
        definitions: impl Iterator<Item = &'a Definition>,
    ) -> Result<Vec<&'a Definition>> {
        let (mut pending, mut done): (Vec<_>, Vec<_>) = definitions.partition(|d| d.view);
        while !pending.is_empty() {
            let addresses: BTreeSet<_> = pending.iter().map(|d| &d.address).collect();
            let (later, ready): (Vec<_>, Vec<_>) = pending
                .into_iter()
                .partition(|d| self.reads(d).iter().any(|a| addresses.contains(a)));
            if ready.is_empty() {
                return Err("server: cycle in selected view projections".into());
            }
            done.extend(ready);
            pending = later;
        }
        Ok(done)
    }

    pub fn check(&self, d: &Definition) -> Option<&String> {
        self.checks.get(&d.target)
    }

    // A counterexample relation is private and is checked in the publishing
    // transaction after the source receipt becomes visible to that transaction.
    pub fn guard(&self, d: &Definition, physical: &Address, slot: &str) -> Result<Option<Object>> {
        let Some(sql) = self.check(d) else {
            return Ok(None);
        };
        let body = placement::route(sql.trim().trim_end_matches(';'), |a| {
            if *a != d.address {
                return Err("unexpected reader check dependency".into());
            }
            Ok(physical.clone())
        })
        .map_err(|e| e.to_string())?;
        let address = check_address(physical, slot, &d.address)?;
        Ok(Some(Object {
            ddl: format!(
                "CREATE VIEW {} AS SELECT 1 AS INVALID FROM ({body})",
                table(&address)
            ),
            kind: "view_check",
            address,
            target: Some(d.target.clone()),
            columns: [(
                "INVALID".into(),
                super::SchemaColumn {
                    ty: super::NUMBER.into(),
                    nullable: false,
                },
            )]
            .into(),
            seed: None,
        }))
    }

    pub fn render(
        &self,
        relation: &mut Object,
        d: &Definition,
        slot: &str,
        input: &str,
        models: &str,
    ) -> Result<()> {
        let tech = &relation.address.database;
        let local = |name: &str| -> Result<Address> {
            Ok(Address {
                database: tech.clone(),
                table: generation_table(slot, name)?,
            })
        };
        let profile = SchemaProfile::Snowflake;
        let database = tech
            .split_once('.')
            .ok_or("unqualified technical schema")?
            .0;
        let body = if let Some(source) = &d.input {
            let generation = lit(&fingerprint(source));
            let family = lit(&source.scan());
            if relation.kind == "history_registry" {
                let runs = table(&local("_TQ_RUNS")?);
                let headers = table(&Address {
                    database: input.into(),
                    table: "BATCHES".into(),
                });
                let target = lit(&d.target);
                let address = lit(&profile.resolved_key(&d.address, database));
                format!(
                    r#"SELECT CAST({generation} AS VARCHAR) AS GENERATION,b.BATCH_ID,b.PUBLISHED_AT,b.BREAKING,b."ROWS",b.CONTENT_HASH
FROM {headers} b JOIN (
 SELECT PARSE_JSON(RECEIPT):positions[0] AS pos FROM {runs}
 WHERE TARGET={target} AND ADDRESS={address} AND WRITTEN
 QUALIFY RUN_SEQ=MAX(RUN_SEQ) OVER ()
) cut ON b.BATCH_ID <= cut.pos:version::NUMBER
WHERE b.SOURCE={family} AND cut.pos:generation::VARCHAR={generation}"#
                )
            } else {
                let batches = table(&local(&d.address.batches().table)?);
                let log = table(&Address {
                    database: tech.clone(),
                    table: "_TQ_BATCH_LOG".into(),
                });
                let h = d.history.as_ref().ok_or("missing history contract")?;
                let mut selects = vec![];
                for (id, schema) in self.formats(d).ok_or("missing schema for history view")? {
                    let version = if schema.version == 0 {
                        "NULL".into()
                    } else {
                        schema.version.to_string()
                    };
                    let fields = h.project(
                        &d.slots,
                        schema,
                        &generation,
                        r#"r."_batch_id""#,
                        &version,
                        |k| format!("r.{}", quote(k)),
                    )?;
                    let raw = table(&schema.address);
                    selects.push(format!(
                        r#"SELECT {fields},b.PUBLISHED_AT FROM {raw} r
JOIN accepted b ON r."_batch_id"=b.BATCH_ID
WHERE GET(b.doc:formats,'{id}') IS NOT NULL"#
                    ));
                }
                let aliases = d
                    .slots
                    .iter()
                    .map(|s| quote(&s.name))
                    .collect::<Vec<_>>()
                    .join(", ");
                let projected = casts(d)?;
                let union = selects.join(" UNION ALL ");
                format!(
                    r#"WITH accepted AS (
 SELECT b.BATCH_ID,b.PUBLISHED_AT,PARSE_JSON(l.BODY) AS doc FROM {batches} b
 JOIN {log} l ON l.SOURCE={family} AND l.BATCH_ID=b.BATCH_ID
 WHERE GET_PATH(PARSE_JSON(l.BODY),'input.generation')::VARCHAR={generation}
), states ({aliases}, UPDATED_AT) AS ({union})
SELECT {projected}, UPDATED_AT FROM states"#
                )
            }
        } else {
            let sql = self
                .query(d)
                .ok_or("missing view query")?
                .trim()
                .trim_end_matches(';');
            let sql = placement::route(sql, |a| {
                let key = profile.resolved_key(a, database);
                if key == format!("{models}.{}", a.table) {
                    return Ok(local(&a.table)?);
                }
                if key != format!("{input}.{}", a.table) {
                    return Err("unapproved view dependency".into());
                }
                Ok(Address {
                    database: input.into(),
                    table: a.table.clone(),
                })
            })
            .map_err(|e| e.to_string())?;
            format!("SELECT {} FROM ({sql}) src", casts(d)?)
        };
        relation.kind = if relation.kind == "history_registry" {
            "history_registry"
        } else if d.history.is_some() {
            "history_view"
        } else {
            "formula_view"
        };
        relation.ddl = format!("CREATE VIEW {} AS {body}", table(&relation.address));
        Ok(())
    }
}

pub(crate) fn check_address(physical: &Address, slot: &str, logical: &Address) -> Result<Address> {
    Ok(Address {
        database: physical.database.clone(),
        table: generation_table(slot, &format!("_TQ_CHECK_{}", fingerprint(logical)))?,
    })
}

fn casts(d: &Definition) -> Result<String> {
    d.slots
        .iter()
        .map(|s| {
            let name = quote(&s.name);
            let carrier = ty(s).map_err(|e| e.to_string())?;
            Ok(format!("CAST({name} AS {carrier}) AS {name}"))
        })
        .collect::<Result<Vec<_>>>()
        .map(|v| v.join(", "))
}
