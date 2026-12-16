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
        states::prepare(db, d, contract, bound)?;
    } else {
        history::prepare(db, plan, bound, settings)?;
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
        .filter(|_| plan.action != Action::Reset && d.fact.is_none() && d.history.is_none())
        .map_or(d, |r| &r.definition);
    let mut results = Vec::new();
    for job in &plan.jobs {
        let start = Instant::now();
        let sql = job.sql.trim().trim_end_matches(';');
        let rows = match &job.role {
            JobRole::Check => {
                check_row(db, &job.id, sql, &d.key, d.history.as_ref())?;
                0
            }
            JobRole::Candidates { slot } => {
                let name = quote(&Stage::Candidates(slot.as_deref()).name());
                materialize(db, &name, sql)?
            }
            JobRole::Patch { batch } => {
                let rows = materialize(db, "_tq_stage", sql)?;
                if let Some(id) = batch.filter(|_| d.history.is_some()) {
                    states::check_patch(db, d, id)?;
                }
                stage(db, d, old, batch.is_some())?;
                rows
            }
        };
        settings.fail_at("during_prepare")?;
        results.push(JobResult {
            id: job.id.clone(),
            rows,
            duration_us: Some(start.elapsed().as_micros().try_into()?),
        });
    }
    if d.input.is_some() && d.history.is_none() {
        // After composing A -> B -> A the key disappears, even when A is
        // absent or has NULL-valued slots. Every intermediate check already ran.
        let changed = d
            .slots
            .iter()
            .map(|slot| {
                let (old, new, mask, _) = names(&slot.name);
                let differs = storage::different(slot, &old, &new);
                format!("{mask}=(was_present<>is_present OR {differs})")
            })
            .collect::<Vec<_>>()
            .join(", ");
        db.execute(&format!("UPDATE temp._tq_delta SET {changed}"), [])?;
        db.execute(
            &format!("DELETE FROM temp._tq_delta WHERE NOT ({})", logical(d)),
            [],
        )?;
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
    layout: Option<&HistoryContract>,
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
            "violation" | "batch" | "seq" | "_batch_id" | "_seq" => 0,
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
        if let Some(h) = layout {
            // HTTP diagnostics may expose the sender's key, never a payload
            // sample or the contents of a related integrity input.
            let field = |name: &str| {
                let key = format!("new_{name}");
                match row.get_ref(key.as_str()).ok()? {
                    ValueRef::Null => Some(serde_json::Value::Null),
                    ValueRef::Integer(n) => Some(n.into()),
                    ValueRef::Real(n) => Some(n.into()),
                    ValueRef::Text(s) if s.len() <= 256 => {
                        Some(std::str::from_utf8(s).ok()?.into())
                    }
                    _ => None,
                }
            };
            let version =
                field(&h.version).and_then(|v| if v.is_null() { Some(0) } else { v.as_u64() });
            let violation = publish::Violation {
                error: if reason.is_empty() {
                    "integrity check failed".into()
                } else {
                    reason.chars().take(256).collect()
                },
                version,
                id: h.key.first().and_then(|k| field(k)),
                revision: field(&h.revision),
                column: reason
                    .split_once(" for ")
                    .map(|(_, column)| column.to_owned())
                    .or_else(|| reason.strip_prefix("missing ").map(str::to_owned)),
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

fn stage(db: &Connection, d: &Definition, old: &Definition, ingest: bool) -> Result<()> {
    let mut columns = vec!["was_present".to_owned(), "is_present".to_owned()];
    let mut select = vec!["s.was_present".to_owned(), "s.is_present".to_owned()];
    let mut update = vec!["is_present=excluded.is_present".to_owned()];
    let mut mismatch = vec![
        "s.was_present IS NOT (o._tq_present IS NOT NULL)".to_owned(),
        "s.is_present IS NOT 1 AND s.is_present IS NOT 0".into(),
        "s.is_present=0 AND s.was_present=0".into(),
    ];
    let mut written = vec![];
    // A snapshot certifies the current frontier. It may add previously
    // unknown states but cannot replace or remove accepted revisions.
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
        update.push(format!("{after}=excluded.{after}"));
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
    // Verify that each batch starts exactly where the preceding one ended.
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

    let conflict = if ingest && d.history.is_none() {
        let key = keys(
            d,
            |k| {
                let (before, after, _, _) = names(k);
                format!("CASE WHEN was_present THEN {before} ELSE {after} END")
            },
            ", ",
        );
        let group = if d.key.is_empty() {
            String::new()
        } else {
            format!(" GROUP BY {key}")
        };
        let duplicate: bool = db.query_row(
            &format!("SELECT EXISTS(SELECT count(*) FROM temp._tq_stage{group} HAVING count(*)>1)"),
            [],
            |r| r.get(0),
        )?;
        if duplicate {
            return Err("refresh: duplicated normalized key".into());
        }
        // Keep the FIRST before and the LAST after. Masks are recomputed
        // after the last batch, independently of physical write timestamps.
        format!(" ON CONFLICT DO UPDATE SET {}", update.join(", "))
    } else {
        String::new()
    };
    db.execute(
        &format!(
            "INSERT INTO temp._tq_delta ({}) SELECT {} FROM temp._tq_stage s WHERE true{conflict}",
            columns.join(", "),
            select.join(", ")
        ),
        [],
    )?;
    db.execute("DROP TABLE temp._tq_stage", [])?;
    if ingest {
        let join = key_match(d, "t", "p");
        let fields = slots(d, |s| format!("t.{}", quote(s)));
        let after = slots(d, |s| format!("p.{}", names(s).1));
        db.execute_batch(&format!(
            "DROP VIEW temp.{baseline};
             CREATE TEMP VIEW {baseline} AS
                 SELECT {fields} FROM {} t WHERE NOT EXISTS (SELECT 1 FROM temp._tq_delta p WHERE {join})
                 UNION ALL SELECT {after} FROM temp._tq_delta p WHERE p.is_present;",table(&d.address)))?;
    }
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
    if c.deleted + c.written > 0 {
        db.execute(
            &format!(
                "DELETE FROM {current} AS t
            WHERE EXISTS (SELECT 1 FROM temp._tq_delta p WHERE p.was_present AND {join})"
            ),
            [],
        )?;
        let timestamp: u64 = now()?.as_micros().try_into()?;
        db.execute(&format!(
            "INSERT INTO {current} ({fields},updated_at) SELECT {after},? FROM temp._tq_delta WHERE is_present"),[timestamp])?;
    }
    c.rows_after = db.query_row(&format!("SELECT count(*) FROM {current}"), [], |r| r.get(0))?;
    Ok(())
}
