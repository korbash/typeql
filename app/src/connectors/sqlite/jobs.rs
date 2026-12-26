//! Execute only read queries supplied by the compiler. Staging, composition
//! and publication are adapter-owned SQL in a single transaction.
use super::*;

pub(super) fn run(
    db: &Connection,
    plan: &RefreshPlan,
    bound: &Discovery,
    settings: &Settings,
) -> Result<Vec<JobResult>> {
    let d = &plan.definition;
    if let Some(contract) = &d.history {
        states::prepare(db, plan, contract, bound)?;
    }
    execute_jobs(db, plan, bound, settings)
}

pub(super) fn execute_jobs(
    db: &Connection,
    plan: &RefreshPlan,
    bound: &Discovery,
    settings: &Settings,
) -> Result<Vec<JobResult>> {
    let d = &plan.definition;
    let old = bound
        .previous
        .as_ref()
        .filter(|_| plan.action != Action::Reset && d.history.is_none())
        .map_or(d, |r| &r.definition);
    let mut results = Vec::new();
    let mut after_patch = false;
    for job in &plan.jobs {
        let start = Instant::now();
        let sql = job.sql.trim().trim_end_matches(';');
        let rows = match &job.role {
            JobRole::Check | JobRole::PairCheck(_) => {
                if after_patch {
                    let changed = quote(&Stage::Changed(&d.address).name());
                    let projection =
                        slots(d, |name| format!("{} AS {}", names(name).1, quote(name)));
                    db.execute_batch(&format!("CREATE TEMP VIEW {changed} AS SELECT {projection} FROM temp._tq_delta WHERE is_present"))?;
                    after_patch = false;
                }
                check_row(db, &job.id, sql, &d.key, Some(d))?;
                0
            }
            JobRole::Decode { batch } => {
                let name = quote(&Stage::Delivery(*batch).name());
                let rows = materialize(db, &name, sql)?;
                states::delivered(db, d, *batch, &name)?;
                rows
            }
            JobRole::Candidates { slot } => {
                let name = quote(&Stage::Candidates(slot.as_deref()).name());
                materialize(db, &name, sql)?
            }
            JobRole::Patch { batch } => {
                let rows = materialize(db, "_tq_stage", sql)?;
                stage(db, plan, old, *batch)?;
                after_patch = batch.is_none();
                rows
            }
        };
        (settings.progress)(Checkpoint::JobFinished)?;
        results.push(JobResult {
            id: job.id.clone(),
            rows,
            duration_us: Some(start.elapsed().as_micros().try_into()?),
        });
    }
    Ok(results)
}

fn materialize(db: &Connection, name: &str, sql: &str) -> Result<u64> {
    // Untyped staging avoids affinity conversions in CREATE TABLE AS
    // SELECT (notably a large integer passing through a Number expression).
    let select = format!("SELECT * FROM ({sql})");
    let fields = db
        .prepare(&select)?
        .column_names()
        .iter()
        .map(|s| quote(s))
        .collect::<Vec<_>>()
        .join(", ");
    db.execute(&format!("CREATE TEMP TABLE {name} ({fields})"), [])?;
    db.execute(&format!("INSERT INTO temp.{name} {select}"), [])?;
    Ok(
        db.query_row(&format!("SELECT count(*) FROM temp.{name}"), [], |r| {
            r.get(0)
        })?,
    )
}

pub(super) fn check(db: &Connection, id: &str, sql: &str, keys: &[String]) -> Result<()> {
    check_row(db, id, sql, keys, None)
}

#[derive(Debug)]
pub(super) struct FailedCheck {
    diagnostic: String,
    pub violation: publish::Violation,
}

impl std::fmt::Display for FailedCheck {
    fn fmt(&self, out: &mut std::fmt::Formatter) -> std::fmt::Result {
        out.write_str(&self.diagnostic)
    }
}
impl std::error::Error for FailedCheck {}

pub(super) fn check_row(
    db: &Connection,
    id: &str,
    sql: &str,
    keys: &[String],
    definition: Option<&Definition>,
) -> Result<()> {
    use rusqlite::types::ValueRef;
    let mut query = db.prepare(&format!("SELECT * FROM ({sql}) LIMIT 1"))?;
    let mut rows = query.query([])?;
    if let Some(row) = rows.next()? {
        let mut sample = Vec::new();
        // Transition checks return every old/new field. In a wide table a
        // physical column can be far past the limit of our bounded example.
        let reason = row
            .get_ref("violation")
            .ok()
            .and_then(|v| v.as_str().ok())
            .unwrap_or("");
        let mut columns: Vec<_> = row
            .as_ref()
            .column_names()
            .into_iter()
            .enumerate()
            .collect();
        fn physical(column: &str) -> Option<&str> {
            column
                .strip_prefix("old_")
                .or_else(|| column.strip_prefix("new_"))
                .or_else(|| column.strip_prefix("key_"))
        }
        columns.sort_by_key(|(_, column)| match *column {
            "violation" | "source" | "batch" | "label" | "path" => 0,
            c if physical(c).is_some_and(|s| {
                reason
                    .strip_suffix(s)
                    .is_some_and(|prefix| prefix.ends_with(' '))
            }) =>
            {
                1
            }
            c if keys.iter().any(|k| k == physical(c).unwrap_or(c)) => 2,
            _ => 3,
        });
        for (i, column) in columns.into_iter().take(12) {
            let value = match row.get_ref(i)? {
                ValueRef::Null => "NULL".into(),
                ValueRef::Integer(n) => n.to_string(),
                ValueRef::Real(n) => n.to_string(),
                ValueRef::Text(s) => String::from_utf8_lossy(&s[..s.len().min(96)]).into_owned(),
                ValueRef::Blob(_) => "<blob>".into(),
            };
            let label: String = column.chars().take(64).collect();
            sample.push(format!("{label}={value}"));
        }
        let id: String = id.chars().take(128).collect();
        let diagnostic = format!("check: {id} {}", sample.join(", "));
        if let Some((definition, h)) = definition.and_then(|d| d.history.as_ref().map(|h| (d, h))) {
            // HTTP diagnostics may expose the sender's key, never a payload
            // sample or the contents of a related integrity input.
            let value = |alias: &str, name: &str| match row.get_ref(alias).ok()? {
                ValueRef::Null => Some(serde_json::Value::Null),
                ValueRef::Integer(n @ (0 | 1))
                    if definition
                        .slots
                        .iter()
                        .any(|s| s.name == name && s.ty == "bool") =>
                {
                    Some((n == 1).into())
                }
                ValueRef::Integer(n) => Some(n.into()),
                ValueRef::Real(n) if n.is_finite() => Some(n.into()),
                ValueRef::Text(s) => Some(std::str::from_utf8(s).ok()?.into()),
                _ => None,
            };
            let field = |name: &str| value(&format!("new_{name}"), name);
            if row.as_ref().column_index("pair_conflict").is_ok() {
                // Pair diagnostics have positional aliases, so a physical key
                // named "batch" or "version" cannot shadow the delivery fields.
                let new_id = h
                    .key
                    .iter()
                    .enumerate()
                    .map(|(i, name)| value(&format!("key_{i}"), name))
                    .collect::<Option<Vec<_>>>()
                    .ok_or("missing history key in pair diagnostic")?;
                let violation = publish::PairConflict {
                    pair_conflict: row.get("pair_conflict")?,
                    source: row.get("source")?,
                    new_id,
                    new_revision: field(&h.revision)
                        .ok_or("missing revision in pair diagnostic")?,
                    old_batch: row.get("old_batch")?,
                    old_version: row.get("old_version")?,
                    new_batch: row.get("new_batch")?,
                    new_version: row.get("new_version")?,
                }
                .violation();
                return Err(FailedCheck {
                    diagnostic: format!("{diagnostic} ({})", violation.error),
                    violation,
                }
                .into());
            }
            // Before decoding a family row has no version. Only a legacy
            // history uses NULL in the stored version slot for deletion.
            let version = match row.get::<_, Option<i64>>("label") {
                Ok(label) => label,
                Err(_) if h.family => field(&h.version).and_then(|v| v.as_i64()),
                Err(_) => field(&h.version).map(|v| v.as_i64().unwrap_or(DELETED)),
            };
            let path = row.get::<_, Option<String>>("path").ok().flatten();
            let violation = publish::Violation {
                error: if reason.is_empty() {
                    "integrity check failed".into()
                } else {
                    reason.chars().take(256).collect()
                },
                version,
                id: h.key.iter().map(|name| field(name)).collect(),
                revision: field(&h.revision),
                path: path.or_else(|| {
                    reason
                        .split_once(" for ")
                        .map(|(_, column)| column)
                        .or_else(|| reason.strip_prefix("missing "))
                        .map(str::to_owned)
                }),
                ..Default::default()
            };
            return Err(FailedCheck {
                diagnostic,
                violation,
            }
            .into());
        }
        return Err(diagnostic.into());
    }
    Ok(())
}

fn names(s: &str) -> (String, String, String, String) {
    (
        quote(&format!("old_{s}")),
        quote(&format!("new_{s}")),
        quote(&format!("changed_{s}")),
        quote(&format!("write_{s}")),
    )
}

fn logical(d: &Definition) -> String {
    let mut terms = vec!["was_present<>is_present".to_owned()];
    terms.extend(d.slots.iter().map(|s| names(&s.name).2));
    terms.join(" OR ")
}

fn stage(db: &Connection, plan: &RefreshPlan, old: &Definition, batch: Option<u64>) -> Result<()> {
    let d = &plan.definition;
    let mut columns = vec!["was_present".to_owned(), "is_present".to_owned()];
    let mut select = vec!["s.was_present".to_owned(), "s.is_present".to_owned()];
    let mut mismatch = vec![
        "s.was_present IS NOT (o._tq_present IS NOT NULL)".to_owned(),
        "s.is_present IS NOT 1 AND s.is_present IS NOT 0".into(),
        "s.is_present=0 AND s.was_present=0".into(),
    ];
    let mut written = vec![];
    if d.history.is_some() {
        mismatch.push("s.was_present OR NOT s.is_present".into());
    }
    for slot in &d.slots {
        let name = &slot.name;
        let (before, after, mask, write) = names(name);
        columns.extend([before.clone(), after.clone(), mask.clone()]);
        select.extend([
            format!("s.{before}"),
            format!("s.{after}"),
            format!("s.{mask}"),
        ]);
        written.push(format!("s.{write}"));
        if old.slots.iter().any(|s| s.name == *name) {
            let left = format!("s.{before}");
            mismatch.push(storage::different(
                slot,
                &left,
                &format!("o.{}", quote(name)),
            ));
            let differs = storage::different(slot, &left, &format!("s.{after}"));
            mismatch.push(format!(
                "s.{mask} IS NOT (s.was_present<>s.is_present OR {differs})"
            ));
        }
        if !slot.nullable {
            mismatch.push(format!("s.is_present AND s.{after} IS NULL"))
        }
        if d.key.contains(name) {
            columns.push(quote(&format!("key_{name}")));
            select.push(format!(
                "CASE WHEN s.was_present THEN s.{before} ELSE s.{after} END"
            ));
            mismatch.push(format!(
                "s.was_present AND s.is_present AND s.{before} IS NOT s.{after}"
            ));
        }
    }
    mismatch.push(format!("s.is_present AND NOT ({})", written.join(" OR ")));
    if batch.is_none() {
        let join = keys(
            d,
            |k| {
                let (before, after, _, _) = names(k);
                format!(
                    "o.{} IS (CASE WHEN s.was_present THEN s.{before} ELSE s.{after} END)",
                    quote(k)
                )
            },
            " AND ",
        );
        // A derived comparison must agree with the previously stored cut.
        let baseline = quote(&Stage::Old.name());
        let bad: bool = db.query_row(
            &format!(
                "SELECT EXISTS(SELECT 1 FROM temp._tq_stage s
         LEFT JOIN (SELECT *,1 AS _tq_present FROM temp.{baseline}) o ON {join}
         WHERE {})",
                mismatch.join(" OR ")
            ),
            [],
            |r| r.get(0),
        )?;
        if bad {
            return Err("refresh: patch does not match previous state or presence mask".into());
        }
    }
    db.execute(
        &format!(
            "INSERT INTO temp._tq_delta ({}) SELECT {} FROM temp._tq_stage s",
            columns.join(", "),
            select.join(", ")
        ),
        [],
    )?;

    if let Some(id) = batch {
        let fields = slots(d, quote);
        let values = slots(d, |name| quote(&format!("new_{name}")));
        let timestamp: u64 = now()?.as_micros().try_into()?;
        db.execute(
            &format!(
                "INSERT INTO {} ({fields},updated_at) SELECT {values},? FROM temp._tq_stage",
                table(&d.address)
            ),
            [timestamp],
        )?;
        let changed = quote(&Stage::Changed(&d.address).name());
        db.execute_batch(&format!("DROP VIEW IF EXISTS temp.{changed}; CREATE TEMP VIEW {changed} AS SELECT {fields} FROM temp.{};",quote(&Stage::Delivery(id).name())))?;
    }
    db.execute("DROP TABLE temp._tq_stage", [])?;
    Ok(())
}

pub(super) fn publish(
    db: &Connection,
    d: &Definition,
    version: u64,
    c: &mut Counters,
) -> Result<()> {
    let changed = logical(d);
    (c.inserted, c.updated, c.deleted, c.written) = db.query_row(
        &format!(
            "SELECT count(*) FILTER(WHERE NOT was_present AND is_present),
                count(*) FILTER(WHERE was_present AND is_present AND ({changed})),
                count(*) FILTER(WHERE was_present AND NOT is_present),
                count(*) FILTER(WHERE is_present) FROM temp._tq_delta"
        ),
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    let log = journal(d);
    let current = table(&d.address);
    let join = key_match(d, "t", "p");
    let fields = slots(d, quote);
    let after = slots(d, |s| names(s).1);
    // Explicit column lists matter after a compatible ALTER TABLE.
    let mut data = vec!["was_present".to_owned(), "is_present".to_owned()];
    for slot in &d.slots {
        if d.key.contains(&slot.name) {
            data.push(quote(&format!("key_{}", slot.name)))
        }
        let (before, after, mask, _) = names(&slot.name);
        data.extend([before, after, mask]);
    }
    let columns = data.join(", ");
    db.execute(
        &format!(
            "INSERT INTO {log} (version,{columns})
        SELECT ?,{columns} FROM temp._tq_delta WHERE {changed}"
        ),
        [version],
    )?;
    if d.history.is_none() && c.deleted + c.written > 0 {
        db.execute(
            &format!(
                "DELETE FROM {current} WHERE rowid IN (SELECT t.rowid FROM temp._tq_delta p CROSS JOIN {current} t WHERE p.was_present AND {join})"
            ),
            [],
        )?;
        let timestamp: u64 = now()?.as_micros().try_into()?;
        db.execute(&format!(
            "INSERT INTO {current} ({fields},updated_at) SELECT {after},? FROM temp._tq_delta WHERE is_present"),[timestamp])?;
    }
    c.rows_after = c
        .rows_before
        .checked_add(c.inserted)
        .and_then(|n| n.checked_sub(c.deleted))
        .ok_or("refresh: row count overflow")?;
    Ok(())
}
