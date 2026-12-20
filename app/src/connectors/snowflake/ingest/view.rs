//! Validate immutable input directly. The history view itself advances only
//! when the transaction publishes its receipt and header. Staging holds no
//! submitted payload, even when revalidating several deliveries at once.
use super::*;

pub(super) fn validate(
    p: &mut Program,
    plan: &RefreshPlan,
    discovery: &Discovery,
    generation: &str,
    h: &HistoryContract,
) -> Result<()> {
    let d = &plan.definition;
    let registry = discovery.history.as_ref().ok_or("missing history input")?;
    if discovery
        .previous
        .as_ref()
        .is_some_and(|r| r.definition != *d)
        || !plan.migration.copies.is_empty()
    {
        return Err("refresh: changed history view requires a new release slot".into());
    }
    if plan.action == Action::Verify {
        if !registry.batches.is_empty() || !plan.jobs.is_empty() {
            return Err("refresh: view verification cannot accept batches".into());
        }
        return Ok(());
    }
    let columns = d
        .slots
        .iter()
        .map(|s| quote(&s.name))
        .collect::<Vec<_>>()
        .join(", ");
    let mut pending = Vec::new();
    for batch in &registry.batches {
        let id = batch.batch_id;
        let name = quote(&Stage::Delivery(id).name());
        let mut branches = vec![];
        for part in &batch.parts {
            let schema = registry
                .formats
                .get(&part.schema_version)
                .ok_or("missing history view schema")?;
            if part.version != schema.version {
                return Err("wrong branch for history view".into());
            }
            let raw = table(&schema.address);
            let fields = projection(&d.slots, h, schema, generation)?;
            branches.push(format!(
                r#"SELECT "_batch_id", {fields} FROM {raw} WHERE "_batch_id"={id}"#
            ));
        }
        let union = branches.join(" UNION ALL ");
        if union.is_empty() {
            return Err("missing history view delivery".into());
        }
        p.ddl(format!(
            r#"CREATE TEMPORARY VIEW {name} ("_batch_id",{columns}) AS {union}"#
        ));
        pending.push(format!("SELECT {columns} FROM {name}"));
    }
    let batch = quote(&h.batch_id);
    let changed = quote(&Stage::Changed(&d.address).name());
    let latest = quote(&Stage::Latest(&d.address).name());
    let mut delivered = pending.join(" UNION ALL ");
    let multiple = pending.len() > 1;
    if multiple {
        // Only a cursor moves between jobs. Enforce uniqueness also across
        // new deliveries, which are not yet visible in the accepted prefix.
        p.ddl("CREATE TEMPORARY TABLE _tq_progress (N NUMBER(38,0))");
        p.dml("INSERT INTO _tq_progress VALUES (0)");
        let state = d
            .key
            .iter()
            .map(|name| quote(name))
            .collect::<Vec<_>>()
            .join(", ");
        let components = h
            .key
            .iter()
            .map(|name| witness(&d.slots, name, name))
            .collect::<Result<Vec<_>>>()?
            .join(", ");
        let revision = witness(&d.slots, &h.revision, &h.revision)?;
        p.pair_guard(&format!(
            r#"SELECT ARRAY_CONSTRUCT({components}) AS "new_id", {revision} AS "new_revision",
                    MIN({batch}) AS "old_batch", MAX({batch}) AS "new_batch"
                FROM ({delivered}) GROUP BY {state} HAVING COUNT(*)>1"#
        ));
        p.ddl(format!("CREATE TEMPORARY VIEW {changed} AS SELECT * FROM ({delivered}) WHERE {batch}=(SELECT N FROM _tq_progress)"));
        delivered =
            format!("SELECT * FROM ({delivered}) WHERE {batch}<=(SELECT N FROM _tq_progress)");
    } else if !pending.is_empty() {
        p.ddl(format!("CREATE TEMPORARY VIEW {changed} AS {delivered}"));
    } else {
        return Err("missing history view batches".into());
    }
    if !plan.current_fields().is_empty() {
        p.ddl(format!("CREATE TEMPORARY VIEW {latest} AS SELECT * FROM (SELECT {columns} FROM {} UNION ALL {delivered}) {}",table(&d.address), latest_revision(h)));
    }
    for job in &plan.jobs {
        match job.role {
            JobRole::PairCheck(PairScope::Delivery | PairScope::Archive) => {
                pair_check(p, d, h, &job.sql)?
            }
            JobRole::Check => p.check(&discovery.intervals[0].to.address.scan(), &job.id, &job.sql),
            JobRole::Patch { batch: Some(id) } => {
                if multiple {
                    p.dml(format!("UPDATE _tq_progress SET N={id}"));
                }
                let mut valid = vec![
                    r#"NOT "was_present""#.to_string(),
                    r#""is_present""#.to_string(),
                ];
                for slot in &d.slots {
                    let field = |role| quote(&format!("{role}_{}", slot.name));
                    valid.extend([
                        format!("{} IS NULL", field("old")),
                        field("write"),
                        field("changed"),
                    ]);
                }
                // The history accounting guard requires the exact number
                // of validated after-images for each submitted batch.
                p.job(format!(
                    "SELECT COUNT(*) FROM ({}) WHERE {}",
                    job.sql,
                    valid.join(" AND ")
                ));
            }
            _ => return Err("unexpected history view job".into()),
        }
    }
    Ok(())
}
