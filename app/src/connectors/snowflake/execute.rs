//! Validate an exact cut, then publish the same cut with compare-and-swap.
use super::*;
use std::collections::BTreeSet;

#[derive(Debug)]
pub(super) struct Interrupted(pub(super) Option<String>);
impl std::fmt::Display for Interrupted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Snowflake publication response lost")?;
        if let Some(detail) = &self.0 {
            write!(f, " ({detail})")?;
        }
        Ok(())
    }
}
impl std::error::Error for Interrupted {}

pub(super) const MANAGED: &str =
    "refresh: server-managed Snowflake scope, writes require TypeQL Server";

/// The administrative grant checked before the first DML.
/// A refusal rolls back and is reported.
pub(super) struct Guard {
    condition: String,
    refusal: &'static str,
}

impl Guard {
    pub(super) fn new(condition: String, refusal: &'static str) -> Self {
        Self { condition, refusal }
    }

    /// A standalone CLI or worker writes only a scope without TypeQL Server
    /// state. An unmanaged scope needs none of the server tables. Every role
    /// that can write managed tables must be able to see `_TQ_SERVER`.
    pub(super) fn standalone(db: &Db) -> Self {
        Self::new(
            format!(
                "SELECT COUNT(*)=0 FROM {}.INFORMATION_SCHEMA.TABLES
                 WHERE TABLE_SCHEMA={} AND TABLE_NAME='_TQ_SERVER'",
                quote(&db.database),
                lit(&db.schema)
            ),
            MANAGED,
        )
    }

    #[cfg(test)]
    pub(super) fn parts(&self) -> (&str, &'static str) {
        (&self.condition, self.refusal)
    }
}

pub(super) fn replay(db: &Db, plan: &RefreshPlan) -> Result<Option<RefreshReceipt>> {
    let lookup = RecoveryRequest {
        version: plan.version,
        plan_id: plan.plan_id.clone(),
        target: plan.request.target.clone(),
        scope: db.scope.clone(),
        dialect: plan.request.dialect.clone(),
    };
    let Some((saved, receipt)) = inputs::replay(db, &lookup)? else {
        return Ok(None);
    };
    if saved != *plan {
        return Err("refresh: archived Snowflake plan mismatch".into());
    }
    lookup.accept(plan, &receipt)?;
    Ok(Some(receipt))
}

pub(super) fn publish(db: &Db, plan: &RefreshPlan, guard: &Guard) -> Result<RefreshReceipt> {
    // Committed retries do not need the registry, approvals, or current head.
    if let Some(receipt) = replay(db, plan)? {
        return Ok(receipt);
    }
    let sql = match prepare(db, plan, guard) {
        Ok(sql) => sql,
        Err(error) => return replay(db, plan)?.ok_or(error),
    };
    // A racing process might have published this exact plan while we waited.
    // Always use the immutable archive, never infer success from affected rows.
    commit_and_read(db, plan, &sql)
}

fn commit_and_read(db: &Db, plan: &RefreshPlan, sql: &str) -> Result<RefreshReceipt> {
    let response = db.query_with_id(sql);
    let readback = replay(db, plan);
    if let Ok(Some(receipt)) = readback {
        return Ok(receipt);
    }
    // A failed readback cannot erase an original refusal, nor prove
    // rollback after a transport failure. Keep the outcome uncertain.
    let safe = |error: &(dyn std::error::Error + 'static)| {
        error
            .downcast_ref::<crate::web::snowflake::RefreshFailure>()
            .map(ToString::to_string)
    };
    let detail = match response {
        Ok((rows, id)) => {
            check_failure_with_id(&rows, id.as_deref())?;
            readback
                .err()
                .and_then(|error| safe(error.as_ref()))
                .map(|detail| format!("readback {detail}"))
                .or_else(|| id.map(|id| format!("stage=readback query_id={id}")))
        }
        Err(error) => safe(error.as_ref()),
    };
    Err(Interrupted(detail).into())
}

#[cfg(test)]
fn check_failure(rows: &db::Rows) -> Result<()> {
    check_failure_with_id(rows, None)
}

fn check_failure_with_id(rows: &db::Rows, query_id: Option<&str>) -> Result<()> {
    if let [row] = rows.as_slice() {
        if let [Some(example)] = row.as_slice() {
            if ["check: ", "stale: ", "refresh: "]
                .iter()
                .any(|prefix| example.starts_with(prefix))
            {
                // Fixed grant refusal strings are also machine-readable.
                let suffix = query_id
                    .filter(|_| example.starts_with("check: ") || example.contains("stage="))
                    .map(|id| format!(" query_id={id}"))
                    .unwrap_or_default();
                let mut sample = String::new();
                for c in example.chars().filter(|c| !c.is_control()) {
                    if sample.len() + c.len_utf8() + suffix.len() > 1024 {
                        break;
                    }
                    sample.push(c);
                }
                sample.push_str(&suffix);
                return Err(sample.into());
            }
        }
    }
    Ok(())
}

fn prepare(db: &Db, plan: &RefreshPlan, guard: &Guard) -> Result<String> {
    let d = &plan.definition;
    if let Some((_, id)) = db.named_slot() {
        if !d.view
            && db.physical(&d.address)?.table
                != typeql_protocol::read_manifest::generation_table(id, &d.address.table)?
            && (plan.action != Action::Verify || !plan.jobs.is_empty())
        {
            return Err(
                "refresh: retained result is read-only, provision an independent writer slot"
                    .into(),
            );
        }
    }
    let bound = plan
        .request
        .discovery
        .as_ref()
        .ok_or("refresh: missing input cut")?;
    check_plan(db, plan, Some(bound))?;
    let started = db.now_ms()?;
    let current = inputs::discover(db, plan, bound.now)?;
    if current != *bound
        || d.schema_changes(&current, &plan.request.dialect)? != plan.schema_changes
    {
        return Err("stale: Snowflake inputs, approvals or predecessor changed".into());
    }
    plan.check_freshness(started / 1000)?;
    let publication = next_position(plan, bound)?;
    let mut p = Program::default();
    if db.trusted {
        p.serialize();
    }
    p.guard(&guard.condition, guard.refusal);
    if plan.action != Action::Verify && !d.view {
        p.check_views(&db.view_checks);
    }
    let address = lit(&SchemaProfile::Snowflake.resolved_key(&d.address, &db.database));
    let target = lit(&d.target);
    let runs = db.runs_table()?;
    let at_target = format!("FROM {runs} WHERE (TARGET={target} OR ADDRESS={address})");
    p.require(match &bound.previous {
        Some(head) => format!(
            "SELECT COUNT(*)=1 AND MAX(PLAN_ID)={} {at_target}
             AND RUN_SEQ=(SELECT MAX(RUN_SEQ) {at_target})",
            lit(&head.plan_id)
        ),
        None => format!("SELECT COUNT(*)=0 {at_target}"),
    });
    if let Some(history) = &bound.history {
        for id in &history.confirmations {
            p.require(format!(
                "SELECT COUNT(*)=1 FROM _TQ_APPROVALS WHERE ID={}",
                lit(id)
            ));
        }
    }
    if d.history.is_some() {
        return history_transaction(db, plan, started, p, Some(&registry::drafts(db)));
    }
    if db.trusted {
        p.defer_admission()?;
    }
    if plan.action == Action::Verify && plan.jobs.is_empty() {
        let n = bound.previous.as_ref().map_or(0, |r| r.counters.rows_after);
        p.unchanged(n);
    } else {
        derived::build(db, &mut p, plan, &publication)?;
    }
    render_commit(db, plan, started, p, publication, None)
}
pub(super) fn history_transaction(
    db: &Db,
    plan: &RefreshPlan,
    started: u64,
    mut p: Program,
    drafts: Option<&Address>,
) -> Result<String> {
    let bound = plan
        .request
        .discovery
        .as_ref()
        .ok_or("missing history cut")?;
    if bound
        .history
        .as_ref()
        .is_none_or(|r| r.trusted != db.trusted)
    {
        return Err("history evidence does not match the Snowflake loader mode".into());
    }
    let publication = next_position(plan, bound)?;
    let registry = table(&db.registry);
    let source = lit(&bound.intervals[0].to.address.scan());
    let predecessor = bound.intervals[0].from.as_ref().map_or(0, |p| p.version);
    let through = if db.trusted && drafts.is_some() {
        bound.intervals[0].to.version
    } else {
        predecessor
    };
    p.require(format!(
        "SELECT COALESCE(MAX(BATCH_ID),0)={through} FROM {registry} WHERE SOURCE={source}"
    ));
    if db.trusted {
        p.defer_admission()?;
    }
    ingest::build(&mut p, plan, &publication, db.trusted)?;
    let mut values = Vec::new();
    let mut total = 0u64;
    for job in &plan.jobs {
        match job.role {
            JobRole::Check | JobRole::PairCandidates | JobRole::PairCheck(_) => values.push(0),
            JobRole::Patch { batch: Some(id) } => {
                let b = bound.intervals[0]
                    .batches
                    .iter()
                    .find(|b| b.batch_id == id)
                    .ok_or("invalid batch patch")?;
                values.push(b.rows);
                total = total.checked_add(b.rows).ok_or("delivery overflow")?;
            }
            _ => return Err("unexpected history job".into()),
        }
    }
    let after = total
        .checked_add(bound.previous.as_ref().map_or(0, |r| r.counters.rows_after))
        .ok_or("history overflow")?;
    values.extend([total, 0, 0, total, after]);
    let history = HistoryCommit { values, drafts };
    render_commit(db, plan, started, p, publication, Some(history))
}

struct HistoryCommit<'a> {
    values: Vec<u64>,
    drafts: Option<&'a Address>,
}

fn register_batches(
    p: &mut Program,
    db: &Db,
    bound: &Discovery,
    drafts: Option<&Address>,
) -> Result<()> {
    let history = bound.history.as_ref().ok_or("missing history input")?;
    let registry = table(&db.registry);
    let source = lit(&bound.intervals[0].to.address.scan());
    for batch in &history.batches {
        let id = batch.batch_id;
        let instant =
            u128::from(batch.published_at) * 1_000_000_000 + u128::from(batch.published_at_nanos);
        let rows = batch.parts.iter().map(|p| p.rows).sum::<u64>();
        let breaking = batch.breaking;
        if db.trusted {
            p.dml(format!(r#"INSERT INTO {registry} (SOURCE,BATCH_ID,BREAKING,PUBLISHED_AT,"ROWS") SELECT {source},{id},{breaking},TO_TIMESTAMP_TZ({instant},9),{rows}"#));
            p.affected(1);
            continue;
        }
        let hash = lit(&batch.content_hash()?);
        // Hold the shared draft registry only for the final publication.
        // Consume exactly the header whose immutable input we just checked.
        // A changed, missing or duplicated draft rolls back the whole block.
        if let Some(drafts) = drafts {
            let drafts = table(drafts);
            let key = format!("SOURCE={source} AND BATCH_ID={id}");
            p.dml(format!(
                r#"DELETE FROM {drafts} WHERE {key}
                AND BREAKING={breaking} AND DATE_PART(EPOCH_NANOSECOND, PUBLISHED_AT)={instant}
                AND "ROWS"={rows} AND CONTENT_HASH={hash}
                AND (SELECT COUNT(*) FROM {drafts} WHERE {key})=1"#
            ));
            p.dml("IF (COALESCE(SQLROWCOUNT, 0) <> 1) THEN ROLLBACK; RETURN 'stale: stage=registry reason=draft_changed'; END IF");
        }
        p.dml(format!(r#"INSERT INTO {registry} (SOURCE,BATCH_ID,BREAKING,PUBLISHED_AT,"ROWS",CONTENT_HASH) SELECT {source},{id},{breaking},TO_TIMESTAMP_TZ({instant},9),{rows},{hash}"#));
        p.affected(1);
    }
    Ok(())
}

fn render_commit(
    db: &Db,
    plan: &RefreshPlan,
    started: u64,
    mut p: Program,
    publication: Position,
    history: Option<HistoryCommit<'_>>,
) -> Result<String> {
    let bound = plan.request.discovery.as_ref().ok_or("missing cut")?;
    let d = &plan.definition;
    let runs = db.runs_table()?;
    let address = lit(&SchemaProfile::Snowflake.resolved_key(&d.address, &db.database));
    let target = lit(&d.target);
    let state = if plan.action == Action::Verify {
        format!(
            "SELECT STATE_HASH FROM {runs} WHERE PLAN_ID={}",
            lit(&bound
                .previous
                .as_ref()
                .ok_or("verification without a predecessor")?
                .plan_id)
        )
    } else {
        let digest = inputs::state_hash(d, &publication)?;
        if history.is_some() || db.trusted {
            // The journal now contains the complete delta. Finish its sorted
            // digest before taking a write lock on either shared registry.
            // Only a local scalar crosses this boundary, in the same block.
            p.dml(format!("tq_state_hash := {digest}"));
            p.require("tq_state_hash IS NOT NULL");
            ":tq_state_hash".to_owned()
        } else {
            digest
        }
    };
    // Until here independent families only mutate their own uncommitted
    // targets. Check the exact writer and predecessor under the shared
    // fence. A pause, switch or competing commit rolls all work back.
    p.admit();
    // Formula views read live slot-local inputs. Never acknowledge a cut
    // if any of their managed dependencies advanced during evaluation.
    for i in &bound.intervals {
        if i.definition
            .as_ref()
            .is_some_and(|v| v.view && v.input.is_none())
            || (d.view && d.input.is_none())
        {
            for proof in &i.publications {
                let pos = &proof.publication;
                let key = lit(&SchemaProfile::Snowflake.resolved_key(&pos.address, &db.database));
                p.require(format!("SELECT COUNT(*)=1 FROM {runs} WHERE ADDRESS={key} AND GENERATION={} AND VERSION={} AND WRITTEN AND RUN_SEQ=(SELECT MAX(RUN_SEQ) FROM {runs} WHERE ADDRESS={key} AND WRITTEN)",lit(&pos.generation),pos.version));
            }
        }
    }
    if let Some(history) = &history {
        // A private rebuild consumes the immutable registry. Only an
        // admission may publish a new source header.
        if !db.trusted || history.drafts.is_none() {
            register_batches(&mut p, db, bound, history.drafts)?;
        }
    }
    let values = history
        .map(|h| h.values)
        .unwrap_or_else(|| vec![0; plan.jobs.len() + 5]);
    if d.view && d.history.is_some() && plan.action != Action::Verify {
        if let Some(routes) = &db.inline {
            routes.confirm(&mut p, d, bound)?;
        }
    }
    let receipt = receipt(plan, bound, publication, &values, started, started)?;
    let counters = if d.history.is_some() {
        plan.accept(&receipt)?;
        program::Accounting::History(&values[..plan.jobs.len()])
    } else {
        plan.validate_receipt_binding(&receipt)?;
        program::Accounting::Derived(plan, receipt.counters.rows_before)
    };
    // Preserve all opaque protocol strings and full-width integers as JSON
    // text. Insert numeric counters and timestamps inside the transaction.
    let payload = receipt_expression(&receipt, started)?;
    let archive = format!(
        "INSERT INTO {runs}
(RUN_SEQ,TARGET,ADDRESS,GENERATION,VERSION,PLAN_ID,PLAN,RECEIPT,WRITTEN,STATE_HASH)
SELECT (SELECT COALESCE(MAX(RUN_SEQ),0)+1 FROM {runs} WHERE TARGET={target} OR ADDRESS={address}),{target},{address},{},{},{},{},{payload},{},({state})
WHERE :tq_ms >= {started}",
        lit(&receipt.publication.generation),
        receipt.publication.version,
        lit(&plan.plan_id),
        lit(&serde_json::to_string(plan)?),
        plan.action != Action::Verify
    );
    p.bind_tables(db)?;
    let archive = db.routed(&archive)?;
    let commit = program::Commit {
        counters,
        archive: &archive,
        deadline: deadline(plan, bound)?,
    };
    db.limit_start(&mut p)?;
    Ok(p.render_for_runs(&runs, &plan.plan_id, plan.jobs.len(), commit)?)
}

fn deadline(plan: &RefreshPlan, bound: &Discovery) -> Result<Option<u64>> {
    if plan.definition.input.is_some() || bound.intervals.is_empty() {
        return Ok(None);
    }
    let Some(limit) = plan.definition.max_lag else {
        return Ok(None);
    };
    let age = bound
        .intervals
        .iter()
        .try_fold(0_u64, |age, i| Some(age.max(i.lag?)))
        .ok_or("stale: unknown input age")?;
    let remaining = limit.checked_sub(age).ok_or("stale: excessive input lag")?;
    Ok(Some(bound.now.saturating_add(remaining)))
}

fn next_position(plan: &RefreshPlan, bound: &Discovery) -> Result<Position> {
    let mut p = match &bound.previous {
        Some(head) if plan.action != Action::Reset => head.publication.clone(),
        _ => Position {
            address: plan.definition.address.clone(),
            generation: uuid::Uuid::new_v4().to_string(),
            version: 0,
        },
    };
    if plan.action != Action::Verify {
        p.version = p
            .version
            .checked_add(1)
            .ok_or("refresh: publication overflow")?;
    }
    Ok(p)
}

fn receipt(
    plan: &RefreshPlan,
    bound: &Discovery,
    publication: Position,
    values: &[u64],
    start: u64,
    end: u64,
) -> Result<RefreshReceipt> {
    if values.len() != plan.jobs.len() + 5 {
        return Err("refresh: unexpected Snowflake counter count".into());
    }
    let prior = bound.previous.as_ref();
    let positions: Vec<_> = bound.intervals.iter().map(|i| i.to.clone()).collect();
    let ancestors = bound
        .intervals
        .iter()
        .flat_map(|i| &i.ancestors)
        .filter(|a| !positions.iter().any(|p| p.address == a.address))
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let results = plan
        .jobs
        .iter()
        .zip(values)
        .map(|(job, &rows)| JobResult {
            id: job.id.clone(),
            rows,
            duration_us: None,
        })
        .collect();
    let v = &values[plan.jobs.len()..];
    let counters = Counters {
        inserted: v[0],
        updated: v[1],
        deleted: v[2],
        written: v[3],
        rows_after: v[4],
        duration_ms: end
            .checked_sub(start)
            .ok_or("refresh: database clock regressed")?,
        rows_before: if plan.action == Action::Reset && plan.definition.history.is_none() {
            0
        } else {
            prior.map_or(0, |r| r.counters.rows_after)
        },
        operations: bound
            .intervals
            .iter()
            .flat_map(|i| &i.batches)
            .try_fold(0_u64, |sum, b| sum.checked_add(b.rows))
            .ok_or("refresh: operation count overflow")?,
    };
    Ok(RefreshReceipt {
        version: plan.version,
        plan_id: plan.plan_id.clone(),
        scope: bound.scope.clone(),
        definition: plan.definition.clone(),
        read_equations: plan.read_equations.clone(),
        order_independent: plan.order_independent,
        predecessor: prior.map(|r| r.publication.clone()),
        publication,
        positions,
        ancestors,
        breaking: bound.intervals.iter().any(|i| i.breaking),
        completed_at: end / 1000,
        counters,
        results,
        history: plan.history_evidence()?,
    })
}

fn receipt_expression(receipt: &RefreshReceipt, started: u64) -> Result<String> {
    let mut data = serde_json::to_value(receipt)?;
    let token = uuid::Uuid::new_v4().to_string();
    let mut expressions = Vec::new();
    let mut bind = |expr: String| {
        let marker = format!("{token}{}", expressions.len());
        expressions.push(expr);
        serde_json::Value::String(marker)
    };
    data["completed_at"] = bind("FLOOR(:tq_ms/1000)".into());
    data["counters"]["duration_ms"] = bind(format!(":tq_ms-{started}"));
    if receipt.definition.history.is_none() {
        let n = receipt.results.len();
        for i in 0..n {
            data["results"][i]["rows"] = bind(format!(":tq_rows{i}"));
        }
        for (i, key) in ["inserted", "updated", "deleted", "written", "rows_after"]
            .iter()
            .enumerate()
        {
            data["counters"][*key] = bind(format!(":tq_rows{}", n + i));
        }
    }
    // Split the serialized template once, regardless of the number of slots.
    // Quote every opaque fragment, including strings that look like SQL.
    let template = serde_json::to_string(&data)?;
    let prefix = format!("\"{token}");
    let mut parts = template.split(&prefix);
    let mut sql = lit(parts.next().unwrap());
    let mut seen = vec![false; expressions.len()];
    for part in parts {
        let (index, tail) = part.split_once('"').ok_or("invalid receipt marker")?;
        let i = index.parse::<usize>()?;
        if i >= seen.len() || std::mem::replace(&mut seen[i], true) {
            return Err("refresh: invalid receipt template".into());
        }
        sql.push_str(&format!(
            " || TO_VARCHAR({}) || {}",
            expressions[i],
            lit(tail)
        ));
    }
    if seen.contains(&false) {
        return Err("refresh: missing receipt marker".into());
    }
    Ok(sql)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, rc::Rc};

    #[test]
    fn reset_of_nonempty_derived_table_starts_with_no_rows() {
        let (mut plan, mut prior) = inputs::tests::publication();
        prior.counters.rows_after = 5;
        plan.action = Action::Reset;
        let mut bound = plan.request.discovery.clone().unwrap();
        bound.previous = Some(prior);
        let publication = next_position(&plan, &bound).unwrap();
        let receipt = receipt(
            &plan,
            &bound,
            publication,
            &[1, 1, 0, 0, 1, 1],
            51_000,
            52_000,
        )
        .unwrap();
        assert_eq!(receipt.counters.rows_before, 0);
        assert_eq!(receipt.counters.rows_after, 1);
        assert_eq!(receipt.publication.version, 1);
        assert_ne!(
            receipt.publication.generation,
            receipt.predecessor.unwrap().generation
        );
    }

    #[test]
    fn read_failure_after_successful_commit_allows_only_recovery() {
        let (plan, r) = inputs::tests::publication();
        let calls = Rc::new(Cell::new(0));
        let observed = calls.clone();
        let row = vec![
            Some("1".into()),
            Some(r.definition.target.clone()),
            Some("DB.DWH.Sales".into()),
            Some(r.publication.generation.clone()),
            Some("1".into()),
            Some(plan.plan_id.clone()),
            Some(serde_json::to_string(&plan).unwrap()),
            Some(serde_json::to_string(&r).unwrap()),
            Some("1".into()),
            Some("a".repeat(64)),
        ];
        let db = Db::mock(
            r.scope.clone(),
            Box::new(move |sql| {
                let i = observed.get();
                observed.set(i + 1);
                if i == 0 {
                    assert_eq!(sql, "commit block");
                    return Ok(vec![vec![Some("committed".into())]]);
                }
                assert!(sql.contains("FROM _TQ_RUNS WHERE PLAN_ID"));
                if i == 1 {
                    return Err("interrupted read".into());
                }
                Ok(vec![row.clone()])
            }),
        );
        assert!(commit_and_read(&db, &plan, "commit block")
            .unwrap_err()
            .is::<Interrupted>());
        assert_eq!(replay(&db, &plan).unwrap().unwrap(), r);
        assert_eq!(calls.get(), 3);
    }

    #[test]
    fn a_refused_write_right_is_reported_and_never_taken_for_a_lost_response() {
        let (plan, receipt) = inputs::tests::publication();
        let db = Db::mock(
            receipt.scope,
            Box::new(|sql| {
                if sql.contains("FROM _TQ_RUNS WHERE PLAN_ID") {
                    return Ok(vec![]);
                }
                assert_eq!(sql, "commit block");
                Ok(vec![vec![Some(MANAGED.into())]])
            }),
        );
        let error = commit_and_read(&db, &plan, "commit block").unwrap_err();
        assert!(!error.is::<Interrupted>());
        assert_eq!(error.to_string(), MANAGED);
    }

    #[test]
    fn the_standalone_guard_looks_for_server_state_in_the_session_schema() {
        let (_, receipt) = inputs::tests::publication();
        let db = Db::mock(receipt.scope, Box::new(|_| panic!("unexpected SQL")));
        let guard = Guard::standalone(&db);
        assert!(guard
            .condition
            .starts_with("SELECT COUNT(*)=0 FROM \"DB\".INFORMATION_SCHEMA.TABLES"));
        assert!(guard
            .condition
            .ends_with("WHERE TABLE_SCHEMA='CONTROL' AND TABLE_NAME='_TQ_SERVER'"));
        assert_eq!(guard.refusal, MANAGED);
    }

    #[test]
    fn an_explicit_admission_rejection_is_distinct_from_an_uncertain_reply() {
        let id = "77777777-1111-2222-3333-444444444444";
        let reason = "refresh: stage=admission reason=start_window_expired";
        let rows = vec![vec![Some(reason.to_owned())]];
        let error = check_failure_with_id(&rows, Some(id)).unwrap_err();
        assert!(!error.is::<Interrupted>());
        assert_eq!(error.to_string(), format!("{reason} query_id={id}"));
        let error = Interrupted(Some(format!(
            "stage=poll reason=cancelled code=604 query_id={id}"
        )));
        let reply = super::super::response(Err(error.into())).unwrap();
        let AdapterResponse::Error(message) = reply else {
            panic!("no interruption detail")
        };
        assert!(message.starts_with(super::super::UNCERTAIN));
        assert!(message.contains(id));
    }

    #[test]
    fn diagnostic_limit_is_measured_in_utf8_bytes() {
        let message = format!("check: conflict\n{}", "я".repeat(900));
        let e = check_failure(&vec![vec![Some(message)]])
            .unwrap_err()
            .to_string();
        assert!(e.starts_with("check: conflict"));
        assert!(!e.contains('\n'));
        assert!(e.len() <= 1024);
    }
}
