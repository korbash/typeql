//! Snowflake storage for the history jobs emitted by the planner. Delivery
//! tables retain multiplicity and exact carriers until every row is checked.
use super::*;
use std::collections::BTreeMap;

/// Keep a maximum and a delivery witness even for a deleted fact.
pub(super) fn image_projection(
    h: &HistoryContract,
    current: &[Slot],
    source: &str,
) -> (Vec<String>, String) {
    let fields = h
        .image_fields(current)
        .iter()
        .map(|name| quote(name))
        .collect::<Vec<_>>();
    let projection = fields.join(", ");
    let partition = quote(&h.key);
    let revision = quote(&h.revision);
    let select=format!("SELECT {projection} FROM {source} QUALIFY ROW_NUMBER() OVER(PARTITION BY {partition} ORDER BY {revision} DESC)=1");
    (fields, select)
}

pub(super) fn same_id(h: &HistoryContract, left: &str, right: &str) -> String {
    format!("{left}.{0}={right}.{0}", quote(&h.key))
}

fn extend_image(p: &mut Program, plan: &RefreshPlan, h: &HistoryContract) {
    let d = &plan.definition;
    let target = table(&d.address.key_image());
    let source = quote(&Stage::Changed(&d.address).name());
    let (_, select) = image_projection(h, plan.current_fields(), &source);
    let join = same_id(h, "t", "s");
    let r = quote(&h.revision);
    p.dml(format!("MERGE INTO {target} t USING ({select}) s ON {join} WHEN MATCHED AND s.{r}>t.{r} THEN UPDATE ALL BY NAME WHEN NOT MATCHED THEN INSERT ALL BY NAME"));
}

/// Columns follow the delivery scan in slot order, then its two witnesses.
/// DDL must run before BEGIN. No history or input rows are read here.
fn prepare_candidates(p: &mut Program, d: &Definition, h: &HistoryContract) -> Result<()> {
    let name = quote(&Stage::PairCandidates.name());
    let mut fields = d
        .slots
        .iter()
        .filter(|s| d.key.contains(&s.name))
        .map(|s| Ok(format!("{} {}", quote(&format!("new_{}", s.name)), ty(s)?)))
        .collect::<Result<Vec<_>>>()?;
    let revision = ty(d
        .slots
        .iter()
        .find(|s| s.name == h.revision)
        .ok_or("missing history revision")?)?;
    fields.push(format!(r#""new_batch" NUMBER, "new_version" NUMBER, "old_revision" {revision}, "old_batch" NUMBER, "old_version" NUMBER"#));
    p.ddl(format!(
        "CREATE TEMPORARY TABLE {name} ({})",
        fields.join(",")
    ));
    Ok(())
}

pub(super) fn build(p: &mut Program, plan: &RefreshPlan, publication: &Position) -> Result<()> {
    let d = &plan.definition;
    let contract = d.history.as_ref().ok_or("expected a history definition")?;
    let discovery = plan
        .request
        .discovery
        .as_ref()
        .ok_or("missing history discovery")?;
    let [input] = discovery.intervals.as_slice() else {
        return Err("expected one history source".into());
    };
    let target = table(&d.address);

    if !plan.migration.copies.is_empty() {
        let copies = plan
            .migration
            .copies
            .iter()
            .map(|(to, from)| format!("{} = {}", quote(to), quote(from)))
            .collect::<Vec<_>>()
            .join(", ");
        p.dml(format!("UPDATE {target} SET {copies}"));
    }
    if discovery
        .previous
        .as_ref()
        .is_some_and(|r| r.definition != *d)
    {
        p.ddl(format!(
            "CREATE TEMPORARY VIEW {} AS SELECT * FROM {target}",
            quote(&Stage::Old.name())
        ));
    }
    if discovery
        .previous
        .as_ref()
        .is_some_and(|r| r.definition.contract != d.contract)
    {
        let image = table(&d.address.key_image());
        let (fields, select) = image_projection(contract, plan.current_fields(), &target);
        let fields = fields.join(", ");
        p.dml(format!("DELETE FROM {image}"));
        p.dml(format!("INSERT INTO {image} ({fields}) {select}"));
    }
    let columns = d
        .slots
        .iter()
        .map(|s| quote(&s.name))
        .collect::<Vec<_>>()
        .join(", ");
    let registry = discovery
        .history
        .as_ref()
        .ok_or("missing history registry")?;
    let generation = &input.to.generation;
    if plan.action == Action::Verify
        && (!registry.batches.is_empty() || !plan.migration.copies.is_empty())
    {
        return Err("refresh: verification cannot change Snowflake history".into());
    }
    for batch in &registry.batches {
        prepare(p, d, contract, &registry.formats, batch, generation)?;
        record(p, d, batch, generation);
    }

    if !registry.batches.is_empty() {
        prepare_candidates(p, d, contract)?;
    }
    let mut previous_patch = false;
    for job in &plan.jobs {
        match job.role {
            JobRole::PairCandidates => {
                let name = quote(&Stage::PairCandidates.name());
                if previous_patch {
                    p.dml(format!("DELETE FROM {name}"));
                }
                p.dml(format!("INSERT INTO {name} {}", job.sql));
                p.dml("tq_has_pairs := (SQLROWCOUNT > 0)");
                p.job("0");
            }
            JobRole::PairCheck(scope) => p.pair_check(scope, &job.sql),
            JobRole::Check => p.check(&input.to.address.scan(), &job.id, &job.sql),
            JobRole::Patch { batch: Some(id) } if plan.action != Action::Verify => {
                append(p, d, publication, id, &job.sql, &columns, previous_patch)?;
                previous_patch = true;
                extend_image(p, plan, contract);
            }
            _ => return Err("unexpected job in a history plan".into()),
        }
    }

    Ok(())
}

fn prepare(
    p: &mut Program,
    d: &Definition,
    h: &HistoryContract,
    formats: &BTreeMap<u64, HistorySchema>,
    batch: &HistoryBatch,
    generation: &str,
) -> Result<()> {
    let id = batch.batch_id;
    let delivery = quote(&Stage::Delivery(id).name());
    let layout = d
        .slots
        .iter()
        .map(|s| Ok(format!("{} {}", quote(&s.name), ty(s)?)))
        .collect::<Result<Vec<_>>>()?
        .join(", ");
    p.ddl(format!(
        "CREATE TEMPORARY TABLE {delivery} (\"_batch_id\" NUMBER(38,0), {layout})"
    ));

    for part in &batch.parts {
        let schema = formats
            .get(&part.schema_version)
            .ok_or("missing format for history part")?;
        if schema.version != part.version {
            return Err("wrong branch for history part".into());
        }
        // Check the bytes of the *same* rows that will be projected,
        // including unused columns. A second scan under READ COMMITTED
        // could otherwise see a different delivery.
        let raw = quote(&format!("_tq_part_{id}_{}", part.version));
        let source = table(&schema.address);
        p.ddl(format!("CREATE TEMPORARY TABLE {raw} LIKE {source}"));
        p.dml(format!(
            "INSERT INTO {raw} SELECT * FROM {source} WHERE \"_batch_id\" = {id}"
        ));
        let digest = registry::digest_sql(&raw, &schema.layout)?;
        p.require(format!(
            "(SELECT N = {} AND DIGEST = {} FROM ({digest}))",
            part.rows,
            lit(&part.content_hash)
        ));
        let fields = projection(&d.slots, h, schema, generation)?;
        p.dml(format!(
            "INSERT INTO {delivery} SELECT \"_batch_id\", {fields} FROM {raw}"
        ));
    }

    Ok(())
}

fn record(p: &mut Program, d: &Definition, batch: &HistoryBatch, generation: &str) {
    let id = batch.batch_id;
    let manifest = batches(d);
    // A numeric count of nanoseconds avoids both float conversion and
    // dependence on the session's timestamp input format.
    let at = u128::from(batch.published_at) * 1_000_000_000 + u128::from(batch.published_at_nanos);
    let generation = lit(generation);
    p.require(format!(
        "(SELECT COUNT(*) = 0 FROM {manifest} WHERE GENERATION = {generation} AND BATCH_ID = {id})"
    ));
    p.dml(format!(
        "INSERT INTO {manifest} (GENERATION, BATCH_ID, PUBLISHED_AT, BREAKING, \"ROWS\", CONTENT_HASH) \
        SELECT {generation}, {id}, TO_TIMESTAMP_TZ({at}, 9), {}, {}, {}",
        batch.breaking,batch.parts.iter().map(|p|p.rows).sum::<u64>(),lit(&batch.content_hash())
    ));
}

fn projection(
    slots: &[Slot],
    h: &HistoryContract,
    schema: &HistorySchema,
    generation: &str,
) -> Result<String> {
    let version = if schema.version == 0 {
        "NULL".into()
    } else {
        schema.version.to_string()
    };
    Ok(h.project(
        slots,
        schema,
        &lit(generation),
        &quote("_batch_id"),
        &version,
        quote,
    )?)
}

fn append(
    p: &mut Program,
    d: &Definition,
    publication: &Position,
    id: u64,
    sql: &str,
    columns: &str,
    reuse: bool,
) -> Result<()> {
    let patch = quote("_tq_history_patch");
    let changed = quote(&Stage::Changed(&d.address).name());
    let mut layout = vec!["VALID BOOLEAN".to_owned()];
    let mut valid = vec![
        "NOT \"was_present\"".to_owned(),
        "\"is_present\"".to_owned(),
    ];
    let mut values = Vec::new();
    let mut fields = Vec::new();
    for s in &d.slots {
        let field = |prefix| quote(&format!("{prefix}_{}", s.name));
        let new = field("new");
        layout.push(format!("{new} {}", ty(s)?));
        valid.push(format!("{} IS NULL", field("old")));
        valid.push(field("write"));
        valid.push(field("changed"));
        fields.push(format!("{new} AS {}", quote(&s.name)));
        values.push(new);
    }
    // Checks and the maximum-revision index consume exactly the images
    // appended by this job. Reuse that projection until the next patch.
    if reuse {
        p.dml(format!("DELETE FROM {patch}"));
    } else {
        p.ddl(format!(
            "CREATE TEMPORARY TABLE {patch} ({})",
            layout.join(", ")
        ));
        p.ddl(format!(
            "CREATE TEMPORARY VIEW {changed} AS SELECT {} FROM {patch}",
            fields.join(", ")
        ));
    }
    p.dml(format!(
        "INSERT INTO {patch} SELECT {}, {} FROM ({sql})",
        valid.join(" AND "),
        values.join(", ")
    ));
    p.job("SQLROWCOUNT");
    p.require(format!(
        "(SELECT COUNT(*) FROM {patch}) = (SELECT COUNT(*) FROM {})",
        quote(&Stage::Delivery(id).name())
    ));
    p.require(format!(
        "(SELECT COUNT(*) = 0 FROM {patch} WHERE NOT COALESCE(VALID, FALSE))"
    ));
    p.dml(derived::insert_log(d, publication, &changed));
    p.dml(format!(
        "INSERT INTO {} ({columns}, UPDATED_AT) SELECT {columns}, :tq_written_at FROM {changed}",
        table(&d.address)
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consecutive_batches_share_a_patch_without_copying_changed_rows() {
        let (_, receipt) = super::super::inputs::tests::publication();
        let d = &receipt.definition;
        let mut p = Program::default();
        append(&mut p, d, &receipt.publication, 1, "SELECT 1", "ID", false).unwrap();
        let single = p.server_transaction().unwrap();
        let changed = quote(&Stage::Changed(&d.address).name());
        assert!(single.contains(&format!("CREATE TEMPORARY VIEW {changed}")));
        assert!(!single.contains("DELETE FROM"));
        assert!(!single.contains(&format!("INSERT INTO {changed}")));
        append(&mut p, d, &receipt.publication, 2, "SELECT 2", "ID", true).unwrap();
        let both = p.server_transaction().unwrap();
        assert_eq!(both.matches("CREATE TEMPORARY TABLE").count(), 1);
        assert_eq!(both.matches("DELETE FROM").count(), 1);
        assert_eq!(
            both.matches(&format!("INSERT INTO {} ", table(&d.address)))
                .count(),
            2
        );
    }

    #[test]
    fn managed_lookups_exclude_archive_payload() {
        let (_, contract, _) = fixture();
        assert_eq!(contract.pair_fields(), ["id", "revision", "V", "B"]);
    }
    fn fixture() -> (Vec<Slot>, HistoryContract, HistorySchema) {
        let slots = [
            ("id", "key"),
            ("KEY_COPY", "key"),
            ("revision", "revision"),
            ("V", "version"),
            ("V2", "version"),
            ("G", "generation"),
            ("B", "batch"),
            ("A", "value"),
            ("A2", "value"),
        ]
        .into_iter()
        .map(|(name, formula)| Slot {
            name: name.into(),
            ty: "int".into(),
            formula: formula.into(),
            nullable: matches!(name, "V" | "V2" | "A" | "A2"),
        })
        .collect();
        let contract = HistoryContract {
            identity: "family".into(),
            key: "id".into(),
            revision: "revision".into(),
            version: "V".into(),
            generation: "G".into(),
            batch_id: "B".into(),
            branches: [
                (0, Default::default()),
                (1, [("A".into(), false), ("A2".into(), true)].into()),
            ]
            .into(),
            branch_formulas: Default::default(),
        };
        let schema = HistorySchema {
            version: 1,
            address: Address {
                database: "raw".into(),
                table: "T".into(),
            },
            layout: Default::default(),
            columns: [
                ("id".into(), "id".into()),
                ("A".into(), "am\"ount".into()),
                ("A2".into(), "AMOUNT".into()),
            ]
            .into(),
        };
        (slots, contract, schema)
    }

    #[test]
    fn keeps_raw_copies_separate_until_planner_checks_them() {
        let (slots, h, mut schema) = fixture();
        assert_eq!(
            projection(&slots, &h, &schema, "G").unwrap(),
            r#""id", "id", "revision", 1, 1, 'G', "_batch_id", "am""ount", "AMOUNT""#
        );
        schema.columns.remove("A2");
        assert!(projection(&slots, &h, &schema, "G").is_err());
    }

    #[test]
    fn deleted_keeps_key_revision_and_delivering_batch() {
        let (slots, h, mut schema) = fixture();
        schema.version = 0;
        schema.columns.retain(|name, _| name == "id");
        let sql = projection(&slots, &h, &schema, "G").unwrap();
        let db = rusqlite::Connection::open_in_memory().unwrap();
        let observed = db
            .query_row(
                &format!("SELECT {sql} FROM (SELECT 4 id,8 revision,3 _batch_id)"),
                [],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, Option<i64>>(3)?,
                        r.get::<_, i64>(6)?,
                        r.get::<_, Option<i64>>(8)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(observed, (4, 8, None, 3, None));
        schema.columns.clear();
        assert!(projection(&slots, &h, &schema, "G").is_err());
    }
}
