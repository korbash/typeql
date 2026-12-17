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
    d.on_schema_change = SchemaPolicy::Stop;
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
        key: "id".into(),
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

fn bind(_revision: u64, input: &Input, status: &Status) -> std::result::Result<Proposal, String> {
    let plan = proposal();
    assert_eq!(input.plan_id, plan.plan_id);
    assert_eq!(status.inputs.get(SOURCE), Some(input));
    Ok(Proposal {
        plan,
        jobs: Box::new(|_, _, registry| {
            let [batch] = registry.batches.as_slice() else {
                panic!("only the new delivery should be compiled")
            };
            let id = batch.batch_id;
            Ok(HistoryDelivery {
                jobs: vec![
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
                ],
            })
        }),
    })
}

fn record() -> Confirmation {
    let plan = proposal();
    let input = Input {
        generation: fingerprint(plan.definition.input.as_ref().unwrap()),
        address: plan.definition.input.unwrap(),
        bootstrap: true,
        contract: "trusted".into(),
        plan_id: plan.plan_id,
        target: plan.request.target,
    };
    let batch = HistoryBatch {
        batch_id: 1,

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
    let record = Confirmation {
        input,
        batch,
        formats,
    };
    record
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

#[test]
fn pair_checks_return_only_the_key_and_both_deliveries() {
    let batch = record().batch;
    let req = request(&batch);
    let sample = serde_json::json!({"pair_conflict":1,"source":SOURCE,"new_id":17,"new_revision":21,"old_batch":3,"old_version":0,"new_batch":batch.batch_id,"new_version":2,"amount":"private"});
    let PublishError::RepeatedPair(v) =
        check_error(&req, &format!("check: changed-label {sample}"))
    else {
        panic!("missing pair conflict")
    };
    assert_eq!(
        (v.id, v.revision, v.version),
        (Some(17.into()), Some(21.into()), Some(2))
    );
    assert!(!v.error.contains("private"));
    let mut aliased = sample.clone();
    let long = "buyer".repeat(300);
    aliased["source"] = "physical.TABLE".into();
    aliased["new_id"] = long.clone().into();
    let PublishError::RepeatedPair(v) = check_error(&req, &format!("check: pair {aliased}")) else {
        panic!("lost long witness")
    };
    assert_eq!(v.id, Some(long.into()));
    assert!(v.error.contains(req.source));
    let mut invalid = sample;
    invalid["new_batch"] = 0.into();
    assert!(matches!(
        check_error(&req, &format!("check: label {invalid}")),
        PublishError::Rejected
    ));
}

fn previous_run(record: &Confirmation) -> Result<Vec<Option<String>>> {
    let (base, mut receipt) = inputs::tests::publication();
    let mut discovery = base.request.discovery.unwrap();
    let mut plan = proposal();
    discovery.plan_id = plan.plan_id.clone();
    discovery.version = plan.version;
    discovery.now = record.batch.published_at;
    receipt.completed_at = discovery.now;
    let registry = HistoryRegistry {
        formats: record.formats.clone(),
        batches: vec![record.batch.clone()],
        ..Default::default()
    };
    let address = record.input.address.clone();
    let to = Position {
        generation: record.input.generation.clone(),
        address: address.clone(),
        version: 1,
    };
    discovery.intervals.push(Interval {
        from: None,
        to: to.clone(),
        history: true,
        lag: None,
        definition: None,
        volume: None,
        ancestors: vec![],
        breaking: false,
        publications: vec![],
        batches: registry.summaries(&address)?,
    });
    discovery.history = Some(registry);
    plan.request.discovery = Some(discovery);
    plan.jobs = vec![
        Job {
            id: "check".into(),
            role: JobRole::Check,
            sql: "SELECT 1 WHERE FALSE".into(),
        },
        Job {
            id: "write".into(),
            role: JobRole::Patch { batch: Some(1) },
            sql: "SELECT 1".into(),
        },
    ];
    plan.seal();
    receipt.plan_id = plan.plan_id.clone();
    receipt.version = plan.version;
    receipt.definition = plan.definition.clone();
    receipt.positions.push(to);
    receipt.history = plan.history_evidence()?;
    receipt.results.insert(
        0,
        JobResult {
            id: "check".into(),
            rows: 0,
            duration_us: None,
        },
    );
    plan.accept(&receipt)?;
    Ok(row(&[
        "1",
        &plan.definition.target,
        "DB.DWH.Sales",
        "gen",
        "1",
        &plan.plan_id,
        &serde_json::to_string(&plan)?,
        &serde_json::to_string(&receipt)?,
        "1",
        EMPTY,
    ]))
}

#[derive(Default)]
struct Fixture {
    revision: Cell<u64>,
    stale_refusal: Cell<bool>,
    offered: Cell<bool>,
    move_offer: Cell<bool>,
    approved: Cell<bool>,
    lookups: RefCell<Vec<String>>,
    committed: Cell<bool>,
    move_on_state: Cell<bool>,
    readbacks: Cell<usize>,
    corrupt_retry: Cell<bool>,
    move_readbacks: Cell<usize>,
    drop_manifest: Cell<bool>,
    stale: Cell<bool>,
    stale_once: Cell<bool>,
    unknown: Cell<bool>,
    lost_claim: Cell<bool>,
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
        let role = db.scope.role.clone();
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
                if sql.starts_with("SELECT l.REV, s.PRESENT") {
                    if s.move_on_state.replace(false) {
                        s.revision.set(s.revision.get() + 1);
                    }
                    let mut observed = row(&[&s.revision.get().to_string(), "1", &owner, &state]);
                    observed.resize(10, None);
                    observed.extend(row(&["DB", "CONTROL", &role]));
                    return Ok(vec![observed]);
                }
                if sql.starts_with("SELECT IFF((") {
                    assert!(sql.contains("_TQ_PUBLISH_REQUESTS"));
                    return Ok(vec![row(&[if s.lost_claim.get() { "0" } else { "1" }])]);
                }
                if sql.starts_with("SELECT OWNER_ID") {
                    if s.move_on_state.replace(false) {
                        s.revision.set(s.revision.get() + 1);
                    }
                    return Ok(vec![row(&[&owner, &state])]);
                }
                if sql.starts_with("SELECT GENERATION,PROTOCOL,DATE_PART") {
                    return Ok(if s.unguarded.get() {
                        vec![]
                    } else {
                        vec![row(&[&record.input.generation, "locked-v1", "20123"])]
                    });
                }
                if sql.starts_with("SELECT SOURCE,BATCH_ID") {
                    s.lookups.borrow_mut().push(sql.into());
                    assert!(
                        sql.contains("MAX(BATCH_ID)") || sql.contains("AND BATCH_ID="),
                        "unbounded delivery read: {sql}"
                    );
                    return Ok(if s.committed.get() && sql.contains("AND BATCH_ID=1") {
                        vec![row(&[
                            SOURCE,
                            &record.batch.batch_id.to_string(),
                            "false",
                            "20123000000",
                            "0",
                            EMPTY,
                        ])]
                    } else {
                        vec![]
                    });
                }
                if sql.starts_with("SELECT b.SOURCE,b.BATCH_ID") {
                    assert!(sql.contains("SCHEMA_VERSION IN (12) GROUP BY SCHEMA_VERSION"));
                    return Ok(vec![]);
                }
                if sql.starts_with("SELECT ID FROM _TQ_APPROVALS") {
                    if s.move_offer.get() {
                        s.revision.set(s.revision.get() + 1);
                    }
                    return Ok(if s.approved.get() {
                        vec![row(&[sql.split('\'').nth(1).unwrap()])]
                    } else {
                        vec![]
                    });
                }
                if sql.starts_with("SELECT STAMP_MS FROM _TQ_OFFERS") {
                    return Ok(if s.offered.get() {
                        vec![row(&["20123"])]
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
                            ("BATCH_ID", INT),
                            ("BREAKING", "BOOLEAN"),
                            ("PUBLISHED_AT", "TIMESTAMP_TZ"),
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
                        "T0" | "T1" | "T12" => layout(&record.formats[&10].layout),
                        "Sales" => layout(&derived::layout(&plan.definition)?),
                        "Sales_CHANGES" => layout(&derived::journal_layout(&plan.definition)?),
                        "Sales__typeql_keys" => {
                            let mut slots = derived::layout(&plan.definition)?;
                            let fields = plan
                                .definition
                                .history
                                .as_ref()
                                .unwrap()
                                .image_fields(plan.current_fields());
                            slots.retain(|name, _| fields.contains(name));
                            layout(&slots)
                        }
                        "Sales__typeql_batches" => columns(&[
                            ("GENERATION", "VARCHAR"),
                            ("BATCH_ID", INT),
                            ("PUBLISHED_AT", "TIMESTAMP_TZ"),
                            ("BREAKING", "BOOLEAN"),
                            ("ROWS", INT),
                            ("CONTENT_HASH", "VARCHAR"),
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
                            sql.contains(&format!("IN ({})", v + 10))
                                || sql.contains("IN (10,11)")
                                || (v == 1 && sql.contains("IN (12)"))
                        })
                        .map(|v| {
                            row(&[
                                &(if sql.contains("IN (12)") { 12 } else { v + 10 }).to_string(),
                                &v.to_string(),
                                &if sql.contains("IN (12)") {
                                    "T12".into()
                                } else {
                                    format!("T{v}")
                                },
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
                if sql.starts_with("SELECT INPUT_TABLE") {
                    return Ok(vec![row(&["T0"]), row(&["T1"]), row(&["unused"])]);
                }
                if sql.starts_with("SELECT 0 AS PART_INDEX") {
                    let mut rows = vec![];
                    for (n, item) in sql.split(" AS PART_INDEX,").skip(1).enumerate() {
                        let (count, digest) = if item.trim_start().starts_with("COUNT(") {
                            (if s.extra_part.get() { "1" } else { "0" }, "")
                        } else {
                            (
                                "0",
                                if s.corrupt.get() || s.corrupt_retry.get() && s.readbacks.get() > 1
                                {
                                    "substitution"
                                } else {
                                    EMPTY
                                },
                            )
                        };
                        rows.push(row(&[&n.to_string(), count, digest]));
                    }
                    return Ok(rows);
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
                if s.committed.get() && sql.starts_with("SELECT") && sql.contains("FROM _TQ_RUNS") {
                    return Ok(vec![previous_run(&record)?]);
                }
                if sql.starts_with("SELECT") && sql.contains("FROM _TQ_RUNS") {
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
                                < sql.rfind("_TQ_PUBLISH_REQUESTS").unwrap()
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

                    if s.unknown.get() {
                        return Err(program::ROLLED_BACK.into());
                    }
                    if s.stale.get() || s.stale_once.replace(false) {
                        s.revision.set(s.revision.get() + 1);
                        return Ok(vec![row(&["stale: Snowflake writer advanced revision"])]);
                    }
                    if sql.contains("INSERT INTO _TQ_OFFERS") {
                        s.offered.set(true);
                        s.revision.set(s.revision.get() + 1);
                        return Ok(vec![row(&["committed"])]);
                    }
                    if s.reject.get() {
                        if s.stale_refusal.get() {
                            s.revision.set(s.revision.get() + 1);
                        }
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
        "UPDATE _TQ_LOCK SET REV=REV+1 WHERE REV=0",
        "_TQ_GUARDS",
        "SELECT COUNT(*)=0",
        "INSERT INTO _TQ_BATCH_LOG",
        "SQLROWCOUNT, 0) <> 1",
        "AS DIGEST",
        "AS checked",
        "AS patched",
        r#"INSERT INTO "raw"."BATCHES""#,
        "SQLROWCOUNT, 0) <> 1",
        "INSERT INTO _TQ_RUNS",
        "COMMIT;",
    ] {
        pos += sql[pos..]
            .find(step)
            .unwrap_or_else(|| panic!("missing step {step}"))
            + step.len();
    }
    for forbidden in ["CREATE TEMPORARY", "UPDATE \"raw\"", "DELETE FROM \"DWH\""] {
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
    // Another scheduled refresh may run. Grant, completion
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
fn refusal_from_an_obsolete_revision_is_not_final() {
    let f = Rc::new(Fixture::default());
    f.reject.set(true);
    f.stale_refusal.set(true);
    let failure = run(&mut f.db(), &request(&record().batch), bind).unwrap_err();
    assert!(failure.is::<db::RevisionChanged>());
    assert_eq!(f.writes.borrow().len(), 1);
    assert!(!f.committed.get());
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
fn repeated_pairs_only_expose_delivery_witnesses() {
    let saved = record();
    let req = request(&saved.batch);
    for data in ["incomplete", "{}", "{\"new_id\":17,\"new_revision\":8}"] {
        assert!(matches!(
            check_error(&req, &format!("check: other {data}")),
            PublishError::Rejected
        ));
    }
}

#[test]
fn protocols_guard_batch_counts_and_bound_model_are_mandatory() {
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
        let mut prepared = bind(r, i, d)?;
        let plan = &mut prepared.plan;
        plan.compiler = "changed".into();
        plan.seal();
        Ok(prepared)
    })
    .is_err());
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
fn the_planner_resolves_the_pinned_build_once_at_the_writer_revision() {
    let f = Rc::new(Fixture::default());
    f.revision.set(107);
    let b = record().batch;
    let mut calls = Vec::new();
    run(&mut f.db(), &request(&b), |revision, input, cut| {
        calls.push(revision);
        bind(revision, input, cut)
    })
    .unwrap();
    assert_eq!(calls, [107]);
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

#[test]
fn branch_approval_is_reused_only_on_the_same_verified_delivery() {
    let f = Rc::new(Fixture::default());
    f.committed.set(true);
    let mut next = record().batch;
    next.batch_id = 2;

    next.parts.remove(0);
    next.parts[0].schema_version = 12;
    let req = request(&next);
    let offered = || {
        let refusal = run(&mut f.db(), &req, bind).unwrap_err();
        let Some(PublishError::ApprovalRequired(ids)) = refusal.downcast_ref::<PublishError>()
        else {
            panic!("expected approval, got {refusal}")
        };
        assert_eq!(ids.len(), 1);
        ids[0].clone()
    };
    let id = offered();
    assert!(f.offered.get());
    assert_eq!(offered(), id);
    assert_eq!(f.writes.borrow().len(), 1);
    assert!(!f.writes.borrow()[0].contains("INSERT INTO _TQ_BATCH_LOG"));
    f.move_offer.set(true);
    assert!(run(&mut f.db(), &req, bind)
        .unwrap_err()
        .is::<db::RevisionChanged>());
    f.move_offer.set(false);
    f.approved.set(true);
    f.reject.set(true);
    // Confirmation passes the policy, but does not bypass the data checks.
    let refusal = run(&mut f.db(), &req, bind).unwrap_err();
    assert_eq!(
        refusal.downcast_ref::<PublishError>(),
        Some(&PublishError::Rejected),
        "{refusal}"
    );
    let writes = f.writes.borrow();
    assert_eq!(writes.len(), 2);
    assert!(writes[1].contains("FROM _TQ_APPROVALS WHERE ID="));
    assert!(writes[1].contains(&id));
}

#[test]
fn queued_writer_rechecks_once_only_after_an_exact_rollback_and_live_claim() {
    let id = "a".repeat(32);
    let b = record().batch;
    let req = request(&b);
    for mode in ["once", "twice", "transient", "second_unknown", "reassigned"] {
        let f = Rc::new(Fixture::default());
        f.stale_once.set(mode != "transient");
        f.stale.set(mode == "twice");
        f.unknown.set(mode == "transient");
        f.lost_claim.set(mode == "reassigned");
        let mut revisions = vec![];
        let result = run_claimed(
            &mut f.db(),
            &req,
            |rev, input, status| {
                revisions.push(rev);
                if mode == "second_unknown" && revisions.len() == 2 {
                    f.unknown.set(true);
                }
                bind(rev, input, status)
            },
            &id,
            "worker",
            false,
        );
        if matches!(mode, "once" | "twice" | "second_unknown") {
            assert_eq!(revisions, [0, 1]);
            assert_eq!(f.writes.borrow().len(), 2);
            assert!(f.writes.borrow()[1].contains("WHERE REV=1"));
        } else {
            // A transport exception with identical text is not proof
            // that a pending server-side statement was rolled back.
            assert_eq!(revisions, [0]);
            assert_eq!(f.writes.borrow().len(), 1);
        }
        assert_eq!(result.is_ok(), mode == "once");
        assert_eq!(
            result
                .as_ref()
                .err()
                .and_then(|e| e.downcast_ref::<PublishError>()),
            (mode == "twice").then_some(&PublishError::DeferredDraft),
            "{mode}"
        );
    }
}

#[test]
fn two_prewrite_revision_changes_defer_the_claim_without_a_recovery_write() {
    let f = Rc::new(Fixture::default());
    let batch = record().batch;
    let req = request(&batch);
    let id = "b".repeat(32);
    let failure = run_claimed(
        &mut f.db(),
        &req,
        |rev, input, status| {
            f.revision.set(rev + 1);
            bind(rev, input, status)
        },
        &id,
        "first",
        false,
    )
    .unwrap_err();
    assert_eq!(
        failure.downcast_ref::<PublishError>(),
        Some(&PublishError::DeferredDraft)
    );
    assert_eq!(f.revision.get(), 2);
    assert!(f.writes.borrow().is_empty());
    run_claimed(&mut f.db(), &req, bind, &id, "second", false).unwrap();
    assert_eq!(f.revision.get(), 3);
    assert_eq!(f.writes.borrow().len(), 1);
    assert!(f.writes.borrow()[0].contains("INSERT INTO _TQ_BATCH_LOG"));
}
