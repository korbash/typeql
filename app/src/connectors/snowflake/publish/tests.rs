//! Local SQL-API contract tests. These check the statements and Rust state
//! machine. Only the opt-in live fixture can verify database isolation.
use super::*;
use db::Rows;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const EMPTY: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
const INT: &str = "NUMBER(38,0)";
const SOURCE: &str = "raw.S";
const PROJECT: &str = "fixture";

fn row(values: &[&str]) -> Vec<Option<String>> {
    values.iter().map(|s| Some(s.to_string())).collect()
}

fn columns(fields: &[(&str, &str)]) -> Rows {
    fields
        .iter()
        .map(|(name, ty)| row(&[name, ty, "COLUMN", "N"]))
        .collect()
}

fn layout(fields: &BTreeMap<String, SchemaColumn>) -> Rows {
    fields
        .iter()
        .map(|(name, c)| row(&[name, &c.ty, "COLUMN", if c.nullable { "Y" } else { "N" }]))
        .collect()
}

fn proposal() -> RefreshPlan {
    let (mut plan, _) = inputs::tests::publication();
    let d = &mut plan.definition;
    d.input = Some(Address {
        database: "raw".into(),
        table: "S".into(),
    });
    d.mode = Mode::Ingest;
    d.key = vec!["id".into(), "revision".into()];
    d.slots = [
        ("id", "int", false),
        ("revision", "int", false),
        ("B", "int", false),
        ("G", "text", false),
        ("V", "int", true),
    ]
    .map(|(name, ty, nullable)| Slot {
        name: name.into(),
        ty: ty.into(),
        nullable,
        formula: name.into(),
    })
    .to_vec();
    let branches = BTreeMap::from([(0, BTreeMap::new()), (1, BTreeMap::new())]);
    d.history = Some(HistoryContract {
        identity: "family".into(),
        key: vec!["id".into()],
        revision: "revision".into(),
        batch_id: "B".into(),
        generation: "G".into(),
        version: "V".into(),
        branches,
        branch_formulas: [(0, BTreeMap::new()), (1, BTreeMap::new())].into(),
    });
    plan.version = HISTORY_VERSION;
    plan.mode = Mode::Ingest;
    plan.action = Action::Ingest;
    plan.request.discovery = None;
    plan.reads = vec![d.input.clone().unwrap()];
    plan.jobs.clear();
    plan.seal();
    plan.validate().unwrap();
    plan
}

fn bind(
    _revision: u64,
    input: &Input,
    discovery: Option<Discovery>,
) -> std::result::Result<RefreshPlan, String> {
    let mut plan = proposal();
    assert_eq!(input.plan_id, plan.plan_id);
    if let Some(state) = discovery {
        for batch in &state.intervals[0].batches {
            let id = batch.batch_id;
            plan.jobs.extend([
                Job {
                    id: format!("check-{id}"),
                    role: JobRole::Check,
                    sql: format!("SELECT {id} AS checked WHERE FALSE"),
                },
                Job {
                    id: format!("patch-{id}"),
                    role: JobRole::Patch { batch: Some(id) },
                    sql: format!("SELECT {id} AS patched"),
                },
            ]);
        }
        plan.request.discovery = Some(state);
        plan.seal();
    }
    Ok(plan)
}

fn record() -> Confirmation {
    let plan = proposal();
    let input = Input {
        generation: fingerprint(plan.definition.input.as_ref().unwrap()),
        address: plan.definition.input.unwrap(),
        bootstrap: true,
        contract: "trusted".into(),
        plan_id: plan.plan_id,
    };
    let batch = HistoryBatch {
        batch_id: 1,
        kind: BatchKind::Snapshot,
        breaking: false,
        published_at: 20,
        published_at_nanos: 123_000_000,
        parts: [0, 1]
            .map(|version| HistoryPart {
                version,
                schema_version: 10 + version,
                rows: 0,
                content_hash: EMPTY.into(),
            })
            .to_vec(),
    };
    let formats = [0, 1]
        .into_iter()
        .map(|version| {
            (
                10 + version,
                HistorySchema {
                    version,
                    address: Address {
                        database: "raw".into(),
                        table: format!("T{version}"),
                    },
                    columns: [("id".into(), "id".into())].into(),
                    layout: ["_batch_id", "id", "revision"]
                        .map(|name| {
                            (
                                name.into(),
                                SchemaColumn {
                                    ty: INT.into(),
                                    nullable: false,
                                },
                            )
                        })
                        .into(),
                },
            )
        })
        .collect();
    Confirmation {
        input,
        batch,
        formats,
    }
}

fn request(batch: &HistoryBatch) -> Request<'_> {
    static GENERATION: std::sync::LazyLock<String> =
        std::sync::LazyLock::new(|| record().input.generation);
    Request {
        project: PROJECT,
        source: SOURCE,
        generation: &GENERATION,
        batch,
    }
}

#[derive(Default)]
struct Fixture {
    revision: Cell<u64>,
    committed: Cell<bool>,
    move_on_state: Cell<bool>,
    readbacks: Cell<usize>,
    corrupt_retry: Cell<bool>,
    move_readbacks: Cell<usize>,
    drop_manifest: Cell<bool>,
    stale: Cell<bool>,
    corrupt: Cell<bool>,
    wrong_receipt_generation: Cell<bool>,
    unguarded: Cell<bool>,
    extra_part: Cell<bool>,
    reject: Cell<bool>,
    fail_barrier: Cell<bool>,
    writes: RefCell<Vec<String>>,
}

impl Fixture {
    fn db(self: &Rc<Self>) -> Db {
        let plan = proposal();
        let db = Db::mock(
            plan.request.scope.clone().unwrap(),
            Box::new(|_| panic!("unused")),
        );
        let owner = state::owner(&db, PROJECT);
        let fixture = self.clone();
        let record = record();
        let mut active = record.input.clone();
        if self.committed.get() {
            active.bootstrap = false;
            active.contract = "new release".into();
        }
        let state = serde_json::to_string(&state::State {
            journal: "main".into(),
            inputs: [(SOURCE.into(), active)].into(),
            ..Default::default()
        })
        .unwrap();
        Db::mock(
            db.scope,
            Box::new(move |sql| {
                let s = fixture.as_ref();
                if sql.starts_with("SELECT REV, DATE_PART") {
                    return Ok(vec![row(&[&s.revision.get().to_string(), "20123"])]);
                }
                if sql.starts_with("SELECT OWNER_ID") {
                    if s.move_on_state.replace(false) {
                        s.revision.set(s.revision.get() + 1);
                    }
                    return Ok(vec![row(&[&owner, &state])]);
                }
                if sql.starts_with("SELECT GENERATION,PROTOCOL FROM _TQ_GUARDS") {
                    return Ok(if s.unguarded.get() {
                        vec![]
                    } else {
                        vec![row(&[&record.input.generation, "locked-v1"])]
                    });
                }
                if sql.starts_with("SELECT SOURCE,BATCH_ID") {
                    return Ok(if s.committed.get() {
                        [0, 1]
                            .into_iter()
                            .map(|v| {
                                row(&[
                                    SOURCE,
                                    "1",
                                    &v.to_string(),
                                    &(v + 10).to_string(),
                                    "snapshot",
                                    "false",
                                    "20123000000",
                                    "[0,1]",
                                    "0",
                                    EMPTY,
                                ])
                            })
                            .collect()
                    } else {
                        vec![]
                    });
                }
                if sql.starts_with("SELECT BODY FROM _TQ_BATCH_LOG") {
                    s.readbacks.set(s.readbacks.get() + 1);
                    // An independent writer commits after reading BATCHES,
                    // while the publisher is checking the original receipt.
                    if s.readbacks.get() <= s.move_readbacks.get() {
                        s.revision.set(s.revision.get() + 1);
                        if s.drop_manifest.get() {
                            s.committed.set(false);
                        }
                    }
                    let mut body = serde_json::to_value(&record)?;
                    if s.wrong_receipt_generation.get() {
                        body["input"]["generation"] = serde_json::json!(fingerprint(&SOURCE));
                    }
                    return Ok(vec![row(&[&body.to_string()])]);
                }
                if sql.starts_with("DESCRIBE TABLE ") {
                    return Ok(match sql.rsplit('.').next().unwrap().trim_matches('"') {
                        "BATCHES" => columns(&[
                            ("SOURCE", "VARCHAR"),
                            ("VERSION", INT),
                            ("SCHEMA_VERSION", INT),
                            ("BATCH_ID", INT),
                            ("KIND", "VARCHAR"),
                            ("BREAKING", "BOOLEAN"),
                            ("PUBLISHED_AT", "TIMESTAMP_TZ"),
                            ("PARTS", "VARCHAR"),
                            ("ROWS", INT),
                            ("CONTENT_HASH", "VARCHAR"),
                        ]),
                        "SCHEMAS" => columns(&[
                            ("SOURCE", "VARCHAR"),
                            ("VERSION", INT),
                            ("SCHEMA_VERSION", INT),
                            ("INPUT_TABLE", "VARCHAR"),
                            ("LAYOUT", "VARCHAR"),
                            ("COLUMNS", "VARCHAR"),
                        ]),
                        "T0" | "T1" => layout(&record.formats[&10].layout),
                        "Sales" => layout(&derived::layout(&plan.definition)?),
                        "Sales_CHANGES" => layout(&derived::journal_layout(&plan.definition)?),
                        "Sales__typeql_batches" => columns(&[
                            ("GENERATION", "VARCHAR"),
                            ("BATCH_ID", INT),
                            ("PUBLISHED_AT", "TIMESTAMP_TZ"),
                            ("BREAKING", "BOOLEAN"),
                            ("KIND", "VARCHAR"),
                        ]),
                        _ => panic!("{sql}"),
                    });
                }
                if sql.starts_with("WITH registered") {
                    let schema = serde_json::json!({
                        "id":{"type":INT,"nullable":false},"revision":{"type":INT,"nullable":false},
                        "_batch_id":{"type":INT,"nullable":false}
                    });
                    return Ok([0, 1]
                        .into_iter()
                        .filter(|&v| {
                            sql.contains(&format!("IN ({})", v + 10)) || sql.contains("IN (10,11)")
                        })
                        .map(|v| {
                            row(&[
                                &(v + 10).to_string(),
                                &v.to_string(),
                                &format!("T{v}"),
                                &schema.to_string(),
                                r#"{"id":"id"}"#,
                                "0",
                            ])
                        })
                        .collect());
                }
                if sql.starts_with("SELECT 1 FROM") {
                    return Ok(if s.extra_part.get() {
                        vec![row(&["1"])]
                    } else {
                        vec![]
                    });
                }
                if sql.starts_with("SELECT DISTINCT INPUT_TABLE") {
                    return Ok(vec![row(&["T0"]), row(&["T1"]), row(&["unused"])]);
                }
                if sql.starts_with("SELECT COALESCE(SUM") {
                    return Ok(vec![row(&[
                        "0",
                        if s.corrupt.get() || s.corrupt_retry.get() && s.readbacks.get() > 1 {
                            "substitution"
                        } else {
                            EMPTY
                        },
                    ])]);
                }
                if sql.starts_with("SELECT b, COALESCE")
                    || sql.contains(" FROM _TQ_RUNS WHERE ")
                    || sql.contains("FROM _TQ_OFFERS")
                {
                    return Ok(vec![]);
                }
                if sql.starts_with("SELECT COUNT(*) FROM ") && sql.ends_with("WHERE TRUE") {
                    return Ok(vec![row(&["0"])]);
                }
                if sql.starts_with("EXECUTE IMMEDIATE") {
                    s.writes.borrow_mut().push(sql.into());
                    if sql.contains("_TQ_PUBLISH_REQUESTS") {
                        assert!(
                            sql.find("UPDATE _TQ_LOCK").unwrap()
                                < sql.find("_TQ_PUBLISH_REQUESTS").unwrap()
                        );
                        assert!(!sql.contains("_TQ_PUBLISH_LOCK"));
                        if sql.contains("former-claim") {
                            return Err("operation was reassigned".into());
                        }
                        if !sql.contains("INSERT INTO _TQ_BATCH_LOG") {
                            if s.fail_barrier.get() {
                                return Err("unknown barrier".into());
                            }
                            s.revision.set(s.revision.get() + 1);
                            return Ok(vec![row(&["committed"])]);
                        }
                    }
                    if s.stale.get() {
                        s.revision.set(s.revision.get() + 1);
                        return Ok(vec![row(&["stale: Snowflake writer advanced revision"])]);
                    }
                    if s.reject.get() {
                        return Ok(vec![row(&["check: invalid state"])]);
                    }
                    s.committed.set(true);
                    s.revision.set(s.revision.get() + 1);
                    return Err("interrupted after commit".into());
                }
                panic!("unexpected SQL {sql}")
            }),
        )
    }
}

#[test]
fn guarded_commit_and_lost_response_recover_exact_result_without_planning() {
    let f = Rc::new(Fixture::default());
    let original = record();
    let mut batch = original.batch.clone();
    batch.published_at = 0;
    batch.published_at_nanos = 0;
    for part in &mut batch.parts {
        part.content_hash.clear();
    }
    let req = request(&batch);
    assert_eq!(run(&mut f.db(), &req, bind).unwrap(), original.batch);
    assert_eq!(
        run(&mut f.db(), &req, |_, _, _| panic!("retry must not replan")).unwrap(),
        original.batch
    );
    let writes = f.writes.borrow();
    assert_eq!(writes.len(), 1);
    let sql = &writes[0];
    let mut pos = 0;
    for step in [
        "CREATE TEMPORARY",
        "BEGIN TRANSACTION;",
        "WHERE REV=0",
        "_TQ_GUARDS",
        "AS DIGEST",
        "AS checked",
        "AS patched",
        "COUNT(DISTINCT BATCH_ID)",
        r#"INSERT INTO "raw"."BATCHES""#,
        "SQLROWCOUNT, 0) <> 2",
        "INSERT INTO _TQ_BATCH_LOG",
        "SQLROWCOUNT, 0) <> 1",
        "COMMIT;",
    ] {
        pos += sql[pos..]
            .find(step)
            .unwrap_or_else(|| panic!("missing step {step}"))
            + step.len();
    }
    for forbidden in [
        "CREATE TEMPORARY",
        r#"INSERT INTO "DWH""#,
        "UPDATE \"raw\"",
        "DELETE FROM",
        "_TQ_RUNS",
    ] {
        assert!(
            !sql[sql.find("BEGIN TRANSACTION;").unwrap()..].contains(forbidden),
            "{forbidden}"
        );
    }
    f.wrong_receipt_generation.set(true);
    assert_eq!(
        run(&mut f.db(), &req, |_, _, _| panic!("retry must not replan"))
            .unwrap_err()
            .downcast_ref::<PublishError>(),
        Some(&PublishError::Conflict)
    );
    f.wrong_receipt_generation.set(false);
    f.corrupt.set(true);
    assert_eq!(
        run(&mut f.db(), &req, bind)
            .unwrap_err()
            .downcast_ref::<PublishError>(),
        Some(&PublishError::Conflict)
    );
}

#[test]
fn an_immediate_replay_rechecks_only_the_original_receipt_after_a_refresh() {
    let f = Rc::new(Fixture::default());
    let saved = record();
    let req = request(&saved.batch);
    assert_eq!(run(&mut f.db(), &req, bind).unwrap(), saved.batch);
    assert_eq!(f.readbacks.get(), 1);
    // The successful publication wakes the scheduler. Grant, completion
    // and the observation can advance REV during this immediate replay.
    f.move_on_state.set(true);
    f.move_readbacks.set(3);
    let result = run(&mut f.db(), &req, |_, _, _| panic!("replay must not plan"));
    assert_eq!(result.unwrap(), saved.batch);
    assert_eq!(f.readbacks.get(), 4);
    assert_eq!(f.writes.borrow().len(), 1);
}

#[test]
fn losing_a_manifest_or_a_stable_read_never_turns_replay_into_a_new_publication() {
    for drop_manifest in [false, true] {
        let f = Rc::new(Fixture::default());
        f.committed.set(true);
        f.move_readbacks.set(usize::MAX);
        f.drop_manifest.set(drop_manifest);
        let batch = record().batch;
        assert!(run(&mut f.db(), &request(&batch), |_, _, _| panic!(
            "replay must not plan"
        ))
        .is_err());
        assert_eq!(
            f.readbacks.get(),
            if drop_manifest { 1 } else { READ_ATTEMPTS }
        );
        assert!(f.writes.borrow().is_empty());
    }
}

#[test]
fn replay_measures_again_instead_of_trusting_the_result_from_a_stale_revision() {
    let f = Rc::new(Fixture::default());
    f.committed.set(true);
    f.move_readbacks.set(1);
    f.corrupt_retry.set(true);
    let batch = record().batch;
    let err = run(&mut f.db(), &request(&batch), |_, _, _| {
        panic!("replay must not plan")
    })
    .unwrap_err();
    assert_eq!(
        err.downcast_ref::<PublishError>(),
        Some(&PublishError::Conflict)
    );
    assert_eq!(f.readbacks.get(), 2);
    assert!(f.writes.borrow().is_empty());
}

#[test]
fn a_racing_initial_read_and_then_a_lost_cas_never_send_the_new_batch_twice() {
    let f = Rc::new(Fixture::default());
    f.move_on_state.set(true);
    f.stale.set(true);
    let batch = record().batch;
    assert!(run(&mut f.db(), &request(&batch), bind).is_err());
    assert_eq!(f.revision.get(), 2);
    assert!(!f.committed.get());
    assert_eq!(f.readbacks.get(), 0);
    assert_eq!(f.writes.borrow().len(), 1);
}

#[test]
fn no_implicit_retry_after_our_own_unknown_commit() {
    let f = Rc::new(Fixture::default());
    let saved = record();
    let req = request(&saved.batch);
    f.move_readbacks.set(1);
    assert!(run(&mut f.db(), &req, bind).is_err());
    assert_eq!(f.readbacks.get(), 1);
    assert_eq!(
        run(&mut f.db(), &req, |_, _, _| panic!(
            "explicit replay must not plan"
        ))
        .unwrap(),
        saved.batch
    );
    assert_eq!(f.writes.borrow().len(), 1);
}

#[test]
fn validation_applies_the_unconsumed_prefix_to_scratch_before_the_draft() {
    let f = Rc::new(Fixture::default());
    f.committed.set(true);
    f.reject.set(true);
    let mut next = record().batch;
    next.batch_id = 2;
    next.kind = BatchKind::Delta;
    next.parts.truncate(1);
    let error = run(&mut f.db(), &request(&next), bind).unwrap_err();
    assert_eq!(
        error.downcast_ref::<PublishError>(),
        Some(&PublishError::Rejected)
    );
    let commands = f.writes.borrow();
    assert_eq!(commands.len(), 1);
    let sql = &commands[0];
    let previous_patch = sql.find("SELECT 1 AS patched").unwrap();
    let next_check = sql.find("SELECT 2 AS checked").unwrap();
    let scratch = quote(&Stage::Old.name());
    assert!(sql[previous_patch..next_check].contains(&format!("INSERT INTO {scratch}")));
    assert!(next_check < sql.find("INSERT INTO _TQ_BATCH_LOG").unwrap());
}

#[test]
fn an_undeclared_physical_part_rejects_a_draft_and_conflicts_on_replay() {
    let f = Rc::new(Fixture::default());
    f.extra_part.set(true);
    let b = record().batch;
    for (published, expected) in [
        (false, PublishError::Rejected),
        (true, PublishError::Conflict),
    ] {
        f.committed.set(published);
        let error = run(&mut f.db(), &request(&b), bind).unwrap_err();
        assert_eq!(error.downcast_ref::<PublishError>(), Some(&expected));
    }
    assert!(f.writes.borrow().is_empty());
}

#[test]
fn a_racing_writer_check_failure_or_unknown_post_commit_state_never_gives_success() {
    let req = record();
    let f = Rc::new(Fixture::default());
    f.stale.set(true);
    assert!(run(&mut f.db(), &request(&req.batch), bind).is_err());
    assert!(!f.committed.get());
    f.stale.set(false);
    f.reject.set(true);
    assert_eq!(
        run(&mut f.db(), &request(&req.batch), bind)
            .unwrap_err()
            .downcast_ref::<PublishError>(),
        Some(&PublishError::Rejected)
    );
    assert!(!f.committed.get());
}

#[test]
fn protocols_guard_snapshot_counts_and_bound_model_are_mandatory() {
    let f = Rc::new(Fixture::default());
    let mut b = record().batch;
    let mut db = f.db();
    db.serialized = false;
    assert!(run(&mut db, &request(&b), bind).is_err());
    db.serialized = true;
    db.coordinated = false;
    assert!(run(&mut db, &request(&b), bind).is_err());
    f.unguarded.set(true);
    assert!(run(&mut f.db(), &request(&b), bind).is_err());
    f.unguarded.set(false);
    assert!(run(&mut f.db(), &request(&b), |r, i, d| {
        let mut plan = bind(r, i, d)?;
        plan.compiler = "changed".into();
        plan.seal();
        Ok(plan)
    })
    .is_err());
    b.kind = BatchKind::Delta;
    assert!(run(&mut f.db(), &request(&b), bind).is_err());
    b.kind = BatchKind::Snapshot;
    b.batch_id = 2;
    assert!(run(&mut f.db(), &request(&b), bind).is_err());
    b.batch_id = 1;
    b.parts[0].rows = 1;
    assert!(run(&mut f.db(), &request(&b), bind).is_err());
    assert!(f.writes.borrow().is_empty());
}

#[test]
fn journal_rejects_foreign_owners_and_stale_predecessors_before_dml() {
    let f = Rc::new(Fixture::default());
    let db = f.db();
    assert_eq!(
        state::read(&db, PROJECT).unwrap().1.unwrap().journal,
        "main"
    );
    assert!(state::read(&db, "another project").is_err());
    assert!(state::save_state(&db, PROJECT, 100, "stale", None).is_err());
    assert!(f.writes.borrow().is_empty());
    assert!(state::save_state(&db, PROJECT, 0, "new", None).is_err());
    let writes = f.writes.borrow();
    assert_eq!(writes.len(), 1);
    let sql = &writes[0];
    assert!(sql.contains("UPDATE _TQ_LOCK SET REV=REV+1 WHERE REV=0"));
    assert!(sql.contains("UPDATE _TQ_SERVER SET BODY="));
    assert!(sql.contains(&record().input.plan_id));
    assert_eq!(sql.matches("COMMIT;").count(), 1);
}

/// Real SQL API. Dedicated, operator-prepared, single-use empty schema only.
/// Never issue DDL, clean up a foreign session, or accept a table argument.
#[test]
#[ignore = "requires an explicitly provisioned disposable Snowflake schema"]
fn live_snowflake_server_writer_race() {
    use std::{env, sync::Barrier, thread};
    let database = env::var("TYPEQL_REFRESH_TEST_DATABASE").expect("test database");
    let schema = env::var("TYPEQL_SERVER_TEST_SCHEMA").expect("test schema");
    assert!(
        !database.is_empty()
            && database
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
    );
    assert!(schema
        .strip_prefix("TQ_SERVER_TEST_")
        .is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())));
    assert_eq!(env::var("SNOWFLAKE_DATABASE").unwrap(), database);
    assert_eq!(env::var("SNOWFLAKE_SCHEMA").unwrap(), schema);
    let scope: AccessScope =
        serde_json::from_str(&env::var("TYPEQL_REFRESH_SCOPE").unwrap()).unwrap();
    let (rev, old) = load(&scope, &schema).unwrap();
    assert_eq!((rev, old.is_none()), (0, true));
    let start = Barrier::new(2);
    let race = |value| {
        start.wait();
        save(&scope, &schema, rev, value).is_ok()
    };
    let (first, second) = thread::scope(|s| {
        let handle = s.spawn(|| race("first"));
        let other = race("second");
        (handle.join().unwrap(), other)
    });
    assert_ne!(first, second);
    let expected = if first { "first" } else { "second" };
    assert_eq!(load(&scope, &schema).unwrap(), (1, Some(expected.into())));
    assert!(save(&scope, &schema, rev, "stale").is_err());
    assert_eq!(load(&scope, &schema).unwrap(), (1, Some(expected.into())));
}

mod live;

#[test]
fn the_planner_uses_the_same_writer_revision_for_both_calls() {
    let f = Rc::new(Fixture::default());
    f.revision.set(107);
    let b = record().batch;
    let mut calls = Vec::new();
    run(&mut f.db(), &request(&b), |revision, input, cut| {
        calls.push((revision, cut.is_some()));
        bind(revision, input, cut)
    })
    .unwrap();
    assert_eq!(calls, [(107, false), (107, true)]);
    assert!(f.writes.borrow()[0].contains("WHERE REV=107"));
}

#[test]
fn a_reassigned_queue_attempt_is_fenced_before_refusal_and_before_data_dml() {
    let f = Rc::new(Fixture::default());
    let id = "c".repeat(32);
    let b = record().batch;
    let req = request(&b);
    // A restart cannot report a refusal on an unconfirmed barrier.
    f.fail_barrier.set(true);
    assert!(run_claimed(
        &mut f.db(),
        &req,
        |_, _, _| panic!("planned before barrier"),
        &id,
        "current",
        true
    )
    .is_err());
    assert_eq!(f.revision.get(), 0);
    f.fail_barrier.set(false);
    f.reject.set(true);
    let rejected = run_claimed(&mut f.db(), &req, bind, &id, "current", true).unwrap_err();
    assert_eq!(
        rejected.downcast_ref::<PublishError>(),
        Some(&PublishError::Rejected)
    );
    assert_eq!(f.revision.get(), 1);
    // A resumed old worker sees a corrected draft. Its operation proof
    // must still fail inside the actual data transaction.
    f.reject.set(false);
    assert!(run_claimed(&mut f.db(), &req, bind, &id, "former-claim", false).is_err());
    assert!(!f.committed.get());
    let new_id = "d".repeat(32);
    let receipt = run_claimed(&mut f.db(), &req, bind, &new_id, "corrected", false).unwrap();
    assert!(f.committed.get());
    let writes = f.writes.borrow().len();
    // An ambiguous result on that same worker also requires the barrier
    // and immutable replay, with no second publication.
    let replay = run_claimed(
        &mut f.db(),
        &req,
        |_, _, _| panic!("replay replanned"),
        &new_id,
        "retry",
        true,
    )
    .unwrap();
    assert_eq!(receipt, replay);
    assert_eq!(f.writes.borrow().len(), writes + 1);
    assert!(!f.writes.borrow().last().unwrap().contains("_TQ_BATCH_LOG"));
}
