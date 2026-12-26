//! Snowflake storage for the history jobs emitted by the planner. Delivery
//! tables retain multiplicity and exact carriers until every row is checked.
use super::*;
mod view;

fn latest_revision(h: &HistoryContract) -> String {
    let partition = if h.key.is_empty() {
        String::new()
    } else {
        let fields = h
            .key
            .iter()
            .map(|name| quote(name))
            .collect::<Vec<_>>()
            .join(", ");
        format!("PARTITION BY {fields}")
    };
    let revision = quote(&h.revision);
    format!("QUALIFY {revision} = MAX({revision}) OVER ({partition})")
}

// Keep native comparisons in the compiler's SQL. Only the diagnostic row
// crosses the JSON boundary, where temporal and wide numeric keys would
// otherwise depend on session display settings or lose precision.
fn witness(slots: &[Slot], name: &str, alias: &str) -> Result<String> {
    let slot = slots
        .iter()
        .find(|s| s.name == name)
        .ok_or("missing history key slot")?;
    let c = quote(alias);
    Ok(match slot.ty.as_str() {
        "date" => format!("TO_VARCHAR({c}, 'YYYY-MM-DD')"),
        "time" => format!("TO_VARCHAR({c}, 'HH24:MI:SS.FF9')"),
        "timestamp" => format!(r#"TO_VARCHAR(CONVERT_TIMEZONE('UTC', {c}), 'YYYY-MM-DD"T"HH24:MI:SS.FF9"Z"')"#),
        "decimal" => format!("TO_VARCHAR({c})"),
        "int" => format!("IFF({c} BETWEEN -9223372036854775808 AND 9223372036854775807, TO_VARIANT({c}), TO_VARIANT(TO_VARCHAR({c})))"),
        _ => c,
    })
}

/// Name the first row that fits no branch by its key and by the first wrong
/// path. No part of its document leaves the warehouse.
fn undecoded(p: &mut Program, d: &Definition, h: &HistoryContract, batch: u64) -> Result<()> {
    let id = h
        .key
        .iter()
        .map(|name| witness(&d.slots, name, name))
        .collect::<Result<Vec<_>>>()?
        .join(", ");
    let revision = witness(&d.slots, &h.revision, &h.revision)?;
    let problem = quote(PROBLEM_COLUMN);
    p.row_guard(
        "row",
        &format!(
            r#"SELECT {} AS "error", ARRAY_CONSTRUCT({id}) AS "id", {revision} AS "revision",
                {} AS "version", {problem} AS "path"
               FROM {} WHERE {problem} IS NOT NULL"#,
            lit(MISFIT),
            quote(LABEL_COLUMN),
            quote(&Stage::Delivery(batch).name())
        ),
    );
    Ok(())
}

fn pair_check(p: &mut Program, d: &Definition, h: &HistoryContract, sql: &str) -> Result<()> {
    let id = h
        .key
        .iter()
        .enumerate()
        .map(|(i, name)| witness(&d.slots, name, &format!("key_{i}")))
        .collect::<Result<Vec<_>>>()?
        .join(", ");
    let revision = witness(&d.slots, &h.revision, "new_revision")?;
    p.pair_check(&format!(
        r#"SELECT "pair_conflict", "source", ARRAY_CONSTRUCT({id}) AS "new_id",
            {revision} AS "new_revision", "old_batch", "old_version", "new_batch", "new_version"
           FROM ({sql})"#
    ));
    Ok(())
}

pub(super) fn build(
    p: &mut Program,
    plan: &RefreshPlan,
    publication: &Position,
    trusted: bool,
) -> Result<()> {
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
    if d.view {
        if !trusted {
            return Err("refresh: virtual history requires immutable trusted inputs".into());
        }
        return view::validate(p, plan, discovery, input, contract);
    }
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
    // Only an inverse check needs winners. The view reads the same
    // transaction after each append and retains no rows between deliveries.
    if !plan.current_fields().is_empty() && plan.action != Action::Verify {
        let latest = quote(&Stage::Latest(&d.address).name());
        p.ddl(format!(
            "CREATE TEMPORARY VIEW {latest} AS SELECT * FROM {target} {}",
            latest_revision(contract)
        ));
    }
    let columns = d
        .slots
        .iter()
        .map(|s| quote(&s.name))
        .collect::<Vec<_>>()
        .join(", ");
    if plan.action == Action::Verify
        && (!input.batches.is_empty() || !plan.migration.copies.is_empty())
    {
        return Err("refresh: verification cannot change Snowflake history".into());
    }
    let mut previous_patch = false;
    for job in &plan.jobs {
        match job.role {
            JobRole::Decode { batch: id } => {
                let batch = input
                    .batches
                    .iter()
                    .find(|b| b.batch_id == id)
                    .ok_or("missing batch of a delivery")?;
                decode(p, d, batch, &job.sql)?;
                undecoded(p, d, contract, id)?;
                record(p, d, batch, &input.to.generation);
            }
            JobRole::PairCheck(PairScope::Delivery | PairScope::Archive) => {
                pair_check(p, d, contract, &job.sql)?
            }
            JobRole::Check => p.check(&input.to.address.scan(), &job.id, &job.sql),
            JobRole::Patch { batch: Some(id) } if plan.action != Action::Verify => {
                append(p, d, publication, id, &job.sql, &columns, previous_patch)?;
                previous_patch = true;
            }
            _ => return Err("unexpected job in a history plan".into()),
        }
    }

    Ok(())
}

/// Store the decoded rows of one delivery, including rows that fit no branch.
/// The checks of the compiler read this table and report them.
fn decode(p: &mut Program, d: &Definition, batch: &Batch, sql: &str) -> Result<()> {
    let delivery = quote(&Stage::Delivery(batch.batch_id).name());
    let mut names = Vec::new();
    let mut layout = Vec::new();
    for (name, ty) in [
        (BATCH_COLUMN, "NUMBER(38,0)"),
        (PROBLEM_COLUMN, "VARCHAR"),
        (LABEL_COLUMN, "NUMBER(38,0)"),
    ] {
        names.push(quote(name));
        layout.push(format!("{} {ty}", quote(name)));
    }
    for s in &d.slots {
        names.push(quote(&s.name));
        layout.push(format!("{} {}", quote(&s.name), ty(s)?));
    }
    let names = names.join(", ");
    p.ddl(format!(
        "CREATE TEMPORARY TABLE {delivery} ({})",
        layout.join(", ")
    ));
    p.dml(format!(
        "INSERT INTO {delivery} ({names}) SELECT {names} FROM ({sql})"
    ));
    p.job("SQLROWCOUNT");
    // The input may hold fewer or more rows than its loader has announced.
    p.contract(format!(
        "(SELECT COUNT(*) FROM {delivery}) = {}",
        batch.rows
    ));
    Ok(())
}

fn record(p: &mut Program, d: &Definition, batch: &Batch, generation: &str) {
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
        "INSERT INTO {manifest} (GENERATION, BATCH_ID, PUBLISHED_AT, BREAKING, \"ROWS\") \
        SELECT {generation}, {id}, TO_TIMESTAMP_TZ({at}, 9), {}, {}",
        batch.breaking, batch.rows
    ));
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
    // Checks consume exactly the appended rows of the most recent batch.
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
    p.contract(format!(
        "(SELECT COUNT(*) FROM {patch}) = (SELECT COUNT(*) FROM {})",
        quote(&Stage::Delivery(id).name())
    ));
    p.contract(format!(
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
}
