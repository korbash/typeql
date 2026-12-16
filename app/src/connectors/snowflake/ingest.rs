//! Snowflake storage for the history jobs emitted by the planner. Delivery
//! tables retain multiplicity and exact carriers until every row is checked.
use super::*;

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
    let rows = format!("(SELECT COUNT(*) FROM {target})");
    let before = discovery
        .previous
        .as_ref()
        .map_or(0, |prev| prev.counters.rows_after);
    p.require(format!("{rows} = {before}"));
    // A generation boundary preserves earlier pairs and their first delivery.
    // The operator has prepared any new physical columns on the closed target.
    if plan.action == Action::Reset
        && !discovery
            .previous
            .as_ref()
            .is_some_and(|prev| d.preserves_history(&prev.definition))
    {
        return Err("cannot carry forward incompatible history".into());
    }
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
    let columns = d
        .slots
        .iter()
        .map(|s| quote(&s.name))
        .collect::<Vec<_>>()
        .join(", ");
    // A view sees this transaction's writes. Thus a check after a patch
    // sees the new history, including late arrivals and deleted states.
    p.ddl(format!(
        "CREATE TEMPORARY VIEW {} AS SELECT {columns} FROM {target}",
        quote(&Stage::Old.name())
    ));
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
        prepare(p, d, contract, registry, batch, generation)?;
        record(p, d, batch, generation);
    }

    for job in &plan.jobs {
        match job.role {
            JobRole::Check => p.check(&input.to.address.scan(), &job.id, &job.sql),
            JobRole::Patch { batch: Some(id) } if plan.action != Action::Verify => {
                append(p, d, Some(publication), id, &job.sql, &columns)?;
            }
            _ => return Err("unexpected job in a history plan".into()),
        }
    }

    if plan.action == Action::Verify {
        p.counts("0".into(), "0".into(), "0".into(), "0".into(), rows);
        return Ok(());
    }
    let inserted = format!(
        "(SELECT COUNT(*) FROM {} WHERE GENERATION = {} AND VERSION = {})",
        journal(d),
        lit(&publication.generation),
        publication.version
    );
    p.require(format!("{rows} = {before} + {inserted}"));
    p.counts(inserted.clone(), "0".into(), "0".into(), inserted, rows);
    Ok(())
}

fn prepare(
    p: &mut Program,
    d: &Definition,
    h: &HistoryContract,
    registry: &HistoryRegistry,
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
        let schema = registry
            .formats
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
    let kind = match batch.kind {
        BatchKind::Snapshot => "snapshot",
        BatchKind::Delta => "delta",
    };
    // A numeric count of nanoseconds avoids both float conversion and
    // dependence on the session's timestamp input format.
    let at = u128::from(batch.published_at) * 1_000_000_000 + u128::from(batch.published_at_nanos);
    let generation = lit(generation);
    p.require(format!(
        "(SELECT COUNT(*) = 0 FROM {manifest} WHERE GENERATION = {generation} AND BATCH_ID = {id})"
    ));
    p.dml(format!(
        "INSERT INTO {manifest} (GENERATION, BATCH_ID, PUBLISHED_AT, BREAKING, KIND) \
        SELECT {generation}, {id}, TO_TIMESTAMP_TZ({at}, 9), {}, '{kind}'",
        batch.breaking
    ));
}

/// Run the planner's checks against a private copy of the complete history.
/// Each pending patch feeds the next check, including the draft. No writes
/// to the target, its journal or its accepted-batches companion are allowed.
pub(super) fn check_draft(p: &mut Program, plan: &RefreshPlan) -> Result<()> {
    let d = &plan.definition;
    let state = plan
        .request
        .discovery
        .as_ref()
        .ok_or("missing draft discovery")?;
    let history = d.history.as_ref().ok_or("not a history")?;
    let registry = state.history.as_ref().ok_or("missing draft registry")?;
    let [input] = state.intervals.as_slice() else {
        return Err("expected one raw interval".into());
    };
    if plan.action != Action::Ingest || !plan.migration.copies.is_empty() || plan.jobs.is_empty() {
        return Err("draft requires an executable history plan without migration".into());
    }
    let old = quote(&Stage::Old.name());
    let columns = d
        .slots
        .iter()
        .map(|s| quote(&s.name))
        .collect::<Vec<_>>()
        .join(", ");
    let target = table(&d.address);
    p.ddl(format!(
        "CREATE TEMPORARY TABLE {old} AS SELECT {columns} FROM {target} WHERE FALSE"
    ));
    p.dml(format!("INSERT INTO {old} SELECT {columns} FROM {target}"));
    for batch in &registry.batches {
        prepare(p, d, history, registry, batch, &input.to.generation)?;
    }
    for job in &plan.jobs {
        match job.role {
            JobRole::Check => p.check(&input.to.address.scan(), &job.id, &job.sql),
            JobRole::Patch { batch: Some(id) } => append(p, d, None, id, &job.sql, &columns)?,
            _ => return Err("unexpected draft job".into()),
        }
    }
    Ok(())
}

fn projection(
    slots: &[Slot],
    h: &HistoryContract,
    schema: &HistorySchema,
    generation: &str,
) -> Result<String> {
    let branch = h
        .branches
        .get(&schema.version)
        .ok_or("unknown history branch")?;
    let role = |name: &str| {
        slots
            .iter()
            .find(|s| s.name == name)
            .map(|s| &s.formula)
            .ok_or("missing structural history column")
    };
    let version = role(&h.version)?;
    let batch = role(&h.batch_id)?;
    let revision = role(&h.revision)?;
    let series = role(&h.generation)?;
    let mut fields = Vec::with_capacity(slots.len());
    for slot in slots {
        // Copies of a structural role share its formula. Payload copies
        // have separate physical mappings and must reach Check unmasked.
        let value = if &slot.formula == version {
            if schema.version == 0 {
                "NULL".into()
            } else {
                schema.version.to_string()
            }
        } else if &slot.formula == batch {
            quote("_batch_id")
        } else if &slot.formula == revision {
            quote(&h.revision)
        } else if &slot.formula == series {
            lit(generation)
        } else if let Some(raw) = schema.columns.get(&slot.name) {
            quote(raw)
        } else if let Some(key) = h.key.iter().find(|k| {
            slots
                .iter()
                .any(|s| s.name == **k && s.formula == slot.formula)
        }) {
            quote(
                schema
                    .columns
                    .get(key)
                    .ok_or("missing history key mapping")?,
            )
        } else if branch.contains_key(&slot.name) {
            return Err(format!("missing history payload mapping for {}", slot.name).into());
        } else {
            "NULL".into()
        };
        fields.push(value);
    }
    Ok(fields.join(", "))
}

fn append(
    p: &mut Program,
    d: &Definition,
    publication: Option<&Position>,
    id: u64,
    sql: &str,
    columns: &str,
) -> Result<()> {
    let patch = quote(&format!("_tq_history_patch_{id}"));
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
    p.ddl(format!(
        "CREATE TEMPORARY TABLE {patch} ({})",
        layout.join(", ")
    ));
    p.dml(format!(
        "INSERT INTO {patch} SELECT {}, {} FROM ({sql})",
        valid.join(" AND "),
        values.join(", ")
    ));
    p.job("SQLROWCOUNT");
    p.require(format!(
        "(SELECT COUNT(*) = 0 FROM {patch} WHERE NOT COALESCE(VALID, FALSE))"
    ));
    let source = format!("(SELECT {} FROM {patch})", fields.join(", "));
    if let Some(publication) = publication {
        p.dml(derived::insert_log(d, publication, &source));
        p.dml(format!(
            "INSERT INTO {} ({columns}, UPDATED_AT) SELECT {columns}, :tq_written_at FROM {source}",
            table(&d.address)
        ));
    } else {
        p.dml(format!(
            "INSERT INTO {} ({columns}) SELECT {columns} FROM {source}",
            quote(&Stage::Old.name())
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_write_instant_for_all_batches_in_a_publication() {
        let (plan, receipt) = inputs::tests::publication();
        let mut p = Program::default();
        for id in [1, 2] {
            append(
                &mut p,
                &plan.definition,
                Some(&receipt.publication),
                id,
                "SELECT 1",
                "ID",
            )
            .unwrap();
        }
        p.counts("2".into(), "0".into(), "0".into(), "2".into(), "2".into());
        let sql = p.render(8, &plan.plan_id, 2, None).unwrap();
        let stamp = "tq_written_at := CURRENT_TIMESTAMP();";
        assert_eq!(sql.matches(stamp).count(), 1);
        assert!(sql.find(stamp).unwrap() > sql.find("WHERE REV=8").unwrap());
        let writes = sql.split_once(stamp).unwrap().1;
        assert_eq!(
            writes
                .matches("UPDATED_AT) SELECT ID, :tq_written_at")
                .count(),
            2
        );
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
            key: vec!["id".into()],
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
    fn deleted_keeps_key_revision_and_first_delivery() {
        let (slots, h, mut schema) = fixture();
        schema.version = 0;
        schema.columns.retain(|name, _| name == "id");
        assert_eq!(
            projection(&slots, &h, &schema, "G").unwrap(),
            r#""id", "id", "revision", NULL, NULL, 'G', "_batch_id", NULL, NULL"#
        );
        schema.columns.clear();
        assert!(projection(&slots, &h, &schema, "G").is_err());
    }
}
