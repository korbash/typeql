//! Slot-local views never use the public active route as an input. An old
//! reader must see its own accepted prefix even after another release opens.
use super::super::program;
use super::{registry, Address, Definition, Result};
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
        if !d.view {
            self.projections
                .insert(d.target.clone(), (plan.reads.clone(), None));
        } else {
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
}
pub(crate) fn check_address(physical: &Address, slot: &str, logical: &Address) -> Result<Address> {
    Ok(Address {
        database: physical.database.clone(),
        table: generation_table(slot, &format!("_TQ_CHECK_{}", fingerprint(logical)))?,
    })
}
