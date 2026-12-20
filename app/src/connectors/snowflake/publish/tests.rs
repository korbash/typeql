//! Local SQL-API contract tests. These check the statements and Rust state
//! machine. Only the opt-in live fixture can verify database isolation.
use super::*;
use db::Rows;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

mod trusted;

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

fn bind(_revision: u64, input: &Input, status: &Status) -> std::result::Result<Proposal, String> {
    let plan = proposal();
    assert_eq!(input.plan_id, plan.plan_id);
    assert_eq!(status.inputs.get(SOURCE), Some(input));
    Ok(Proposal {
        checks: vec![],
        plan,
        jobs: Box::new(|_, _, registry| {
            let [batch] = registry.batches.as_slice() else {
                panic!("only the new delivery should be compiled")
            };
            let id = batch.batch_id;
            Ok(HistoryDelivery {
                jobs: [Job {
                    id: format!("check-{id}"),
                    role: JobRole::Check,
                    sql: format!("SELECT {id} AS checked WHERE FALSE"),
                }]
                .into_iter()
                .chain(pair_jobs(id))
                .chain([Job {
                    id: format!("patch-{id}"),
                    role: JobRole::Patch { batch: Some(id) },
                    sql: format!("SELECT {id} AS patched"),
                }])
                .collect(),
            })
        }),
    })
}

fn pair_jobs(id: u64) -> impl Iterator<Item = Job> {
    JobRole::PAIR_CHECKS.into_iter().map(move |role| Job {
        id: format!("pair-{id}-{role:?}"),
        role,
        sql: "SELECT 1 WHERE FALSE".into(),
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
                content_hash: Some(EMPTY.into()),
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
    let sample = serde_json::json!({"pair_conflict":1,"source":SOURCE,"new_id":[17],"new_revision":21,"old_batch":3,"old_version":0,"new_batch":batch.batch_id,"new_version":2,"amount":"private"});
    let PublishError::RepeatedPair(v) = check_error(&req, &format!("check: pair {sample}"), 1)
    else {
        panic!("missing pair conflict")
    };
    assert_eq!(
        (v.id, v.revision, v.version),
        (Some(vec![17.into()]), Some(21.into()), Some(2))
    );
    assert!(!v.error.contains("private"));
    let mut aliased = sample.clone();
    let long = "buyer".repeat(300);
    aliased["source"] = "physical.TABLE".into();
    aliased["new_id"] = serde_json::json!([long, 12, false]);
    let PublishError::RepeatedPair(v) = check_error(&req, &format!("check: pair {aliased}"), 3)
    else {
        panic!("lost long witness")
    };
    assert_eq!(v.id, Some(vec![long.into(), 12.into(), false.into()]));
    assert!(v.error.contains(req.source));
    aliased["new_id"] = serde_json::json!([]);
    let PublishError::RepeatedPair(v) = check_error(&req, &format!("check: pair {aliased}"), 0)
    else {
        panic!("lost Unit witness")
    };
    assert_eq!(v.id, Some(vec![]));
    for bad in [
        serde_json::json!(17),
        serde_json::json!([]),
        serde_json::json!([null]),
        serde_json::json!([{"amount":"private"}]),
    ] {
        aliased["new_id"] = bad;
        assert_eq!(
            check_error(&req, &format!("check: pair {aliased}"), 1),
            PublishError::Rejected
        );
    }
    assert_eq!(
        check_error(&req, &format!("check: other {sample}"), 1),
        PublishError::Rejected
    );
    let mut invalid = sample;
    invalid["new_batch"] = 0.into();
    assert!(matches!(
        check_error(&req, &format!("check: pair {invalid}"), 1),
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
        trusted: record.batch.parts.iter().all(|p| p.content_hash.is_none()),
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
    plan.jobs.splice(1..1, pair_jobs(1));
    receipt.results.splice(
        0..0,
        pair_jobs(1).map(|job| JobResult {
            id: job.id,
            rows: 0,
            duration_us: None,
        }),
    );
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
    offered: Cell<bool>,
    approved: Cell<bool>,
    lookups: RefCell<Vec<String>>,
    committed: Cell<bool>,
    second: Cell<bool>,
    readbacks: Cell<usize>,
    unknown: Cell<bool>,
    corrupt: Cell<bool>,
    wrong_receipt_generation: Cell<bool>,
    unguarded: Cell<bool>,
    extra_part: Cell<bool>,
    reject: Cell<bool>,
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
        let mut record = record();
        let role = db.scope.role.clone();
        let mut active = record.input.clone();
        if self.committed.get() {
            active.bootstrap = false;
            active.contract = "new release".into();
        }
        if self.second.get() {
            record.batch.batch_id = 2;
            record.input = active.clone();
        }
        let state = serde_json::to_string(&state::State {
            journal: "main".into(),
            revision: self.revision.get(),
            inputs: [(SOURCE.into(), active)].into(),
            ..Default::default()
        })
        .unwrap();
        Db::mock(
            db.scope,
            Box::new(move |sql| {
                let s = fixture.as_ref();
                if sql.starts_with("SELECT DATE_PART") {
                    return Ok(vec![row(&["20123"])]);
                }
                if sql.starts_with("SELECT s.PRESENT") {
                    let mut observed = row(&["1", &owner, &state]);
                    observed.resize(9, None);
                    observed.extend(row(&["DB", "CONTROL", &role]));
                    return Ok(vec![observed]);
                }
                if sql.starts_with("SELECT IFF((") {
                    assert!(sql.contains("_TQ_PUBLISH_REQUESTS"));
                    return Ok(vec![row(&["1"])]);
                }
                if sql.starts_with("SELECT OWNER_ID") {
                    return Ok(vec![row(&[&owner, &state])]);
                }
                if sql.starts_with("SELECT GENERATION,PROTOCOL,DATE_PART") {
                    return Ok(if s.unguarded.get() {
                        vec![]
                    } else {
                        vec![row(&[&record.input.generation, "sequential-v1", "20123"])]
                    });
                }
                if sql.starts_with("SELECT SOURCE,BATCH_ID") {
                    s.lookups.borrow_mut().push(sql.into());
                    assert!(
                        sql.contains("MAX(BATCH_ID)") || sql.contains("AND BATCH_ID="),
                        "unbounded delivery read: {sql}"
                    );
                    return Ok(
                        if s.committed.get()
                            && sql.contains(&format!(
                                "AND BATCH_ID={}",
                                if s.second.get() { 2 } else { 1 }
                            ))
                        {
                            vec![row(&[
                                SOURCE,
                                if s.second.get() { "2" } else { "1" },
                                "false",
                                "20123000000",
                                "0",
                                EMPTY,
                            ])]
                        } else {
                            vec![]
                        },
                    );
                }
                if sql.starts_with("SELECT b.SOURCE,b.BATCH_ID") {
                    assert!(sql.contains("SCHEMA_VERSION IN (12) GROUP BY SCHEMA_VERSION"));
                    return Ok(vec![]);
                }
                if sql.starts_with("SELECT ID FROM _TQ_APPROVALS") {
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
                    let mut saved = record.clone();
                    if s.second.get() {
                        saved.batch.batch_id = 2;
                        saved.input.bootstrap = false;
                        saved.input.contract = "new release".into();
                    }
                    let mut body = serde_json::to_value(&saved)?;
                    if s.wrong_receipt_generation.get() {
                        body["input"]["generation"] = serde_json::json!(fingerprint(&SOURCE));
                    }
                    return Ok(vec![row(&[&body.to_string()])]);
                }
                if sql.starts_with("DESCRIBE TABLE ") {
                    return Ok(match sql.rsplit('.').next().unwrap().trim_matches('"') {
                        "BATCHES" => {
                            let mut header = columns(&[
                                ("SOURCE", "VARCHAR"),
                                ("BATCH_ID", INT),
                                ("BREAKING", "BOOLEAN"),
                                ("PUBLISHED_AT", "TIMESTAMP_TZ"),
                                ("ROWS", INT),
                            ]);
                            header.push(row(&["CONTENT_HASH", "VARCHAR", "COLUMN", "Y"]));
                            header
                        }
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
                            !sql.contains("s.SCHEMA_VERSION IN (")
                                || sql.contains(&format!("IN ({})", v + 10))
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
                    return Ok(if sql.contains("BATCHES") {
                        if s.committed.get() {
                            vec![row(&["1"])]
                        } else {
                            vec![]
                        }
                    } else if s.extra_part.get() {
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
                                if s.corrupt.get() {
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
                        if s.corrupt.get() {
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
                        assert!(!sql.contains("_TQ_PUBLISH_LOCK"));
                        if sql.contains("former-claim") {
                            return Err("operation was reassigned".into());
                        }
                    }
                    if s.unknown.get() {
                        return Err("lost request".into());
                    }
                    if sql.contains("INSERT INTO _TQ_OFFERS") {
                        s.offered.set(true);
                        return Ok(vec![row(&["committed"])]);
                    }
                    if s.reject.get() {
                        return Ok(vec![row(&["check: invalid state"])]);
                    }
                    if s.committed.replace(true) {
                        s.second.set(true);
                    }
                    return Err("interrupted after commit".into());
                }
                panic!("unexpected SQL {sql}")
            }),
        )
    }
}

#[test]
fn standalone_draft_mismatches_survive_response_filtering_without_exposing_digests() {
    // An empty first delivery and a second one spread across two formats.
    let mut batch = record().batch;
    batch.batch_id = 2;
    for (part, (count, digit)) in batch.parts.iter_mut().zip([(2, "a"), (3, "b")]) {
        part.rows = count;
        part.content_hash = Some(digit.repeat(64));
    }
    let correct = batch.content_hash().unwrap();
    for (count, digest, failure) in [
        ("4", correct.clone(), Some("check: batch 2 rows mismatch")),
        (
            "5",
            "f".repeat(64),
            Some("check: batch 2 content_hash mismatch"),
        ),
        ("5", correct.clone(), None),
    ] {
        let f = Rc::new(Fixture::default());
        let base = f.db();
        let db = Db::mock(
            base.scope.clone(),
            Box::new(move |sql| {
                assert!(
                    sql.starts_with("SELECT ")
                        || sql.starts_with("DESCRIBE ")
                        || sql.starts_with("WITH ")
                );
                if sql.starts_with("SELECT COALESCE(MAX(BATCH_ID)") {
                    return Ok(vec![row(&["0"])]);
                }
                if sql.starts_with("SELECT SOURCE,BATCH_ID") {
                    assert!(sql.contains("_TQ_DRAFTS"));
                    return Ok(vec![
                        row(&[SOURCE, "1", "false", "10000000000", "0", EMPTY]),
                        row(&[SOURCE, "2", "false", "20000000000", count, &digest]),
                    ]);
                }
                if sql.starts_with("SELECT b, COALESCE(SUM") {
                    assert!(sql.contains(r#""_batch_id" <= 2"#));
                    let (n, hex) = if sql.contains(r#""T0""#) {
                        ("2", "a")
                    } else {
                        ("3", "b")
                    };
                    return Ok(vec![row(&["2", n, &hex.repeat(64)])]);
                }
                base.query(sql)
            }),
        );
        let reply =
            super::super::response(super::super::run(db, AdapterRequest::Discover(proposal())))
                .unwrap();
        match (failure, reply) {
            (Some(expected), AdapterResponse::Error(message)) => assert_eq!(message, expected),
            (None, AdapterResponse::Discovered(cut)) => {
                let batches = cut.history.unwrap().batches;
                assert_eq!(batches.len(), 2);
                assert_eq!(batches[1].content_hash().unwrap(), correct);
            }
            _ => panic!("unexpected discovery result"),
        }
        assert!(f.writes.borrow().is_empty());
        assert!(!f.committed.get());
    }
}

#[test]
fn standalone_history_seals_the_journal_before_consuming_a_draft() {
    let entry = previous_run(&record()).unwrap();
    let plan: RefreshPlan = serde_json::from_str(entry[6].as_deref().unwrap()).unwrap();
    let db = Rc::new(Fixture::default()).db();
    let sql = fixture::unescape(
        &execute::history_transaction(
            &db,
            &plan,
            20123,
            Program::default(),
            Some(&registry::drafts(&db)),
        )
        .unwrap(),
    );
    fixture::ordered(
        &sql,
        &[
            "BEGIN TRANSACTION;",
            r#"INSERT INTO "DWH"."Sales_CHANGES""#,
            "tq_state_hash := (SELECT DIGEST FROM",
            "LISTAGG(chunk_hash",
            r#"FROM "DWH"."Sales_CHANGES" WHERE GENERATION = "#,
            "AND VERSION = 1",
            "tq_state_hash IS NOT NULL",
            r#"DELETE FROM "raw"."_TQ_DRAFTS" WHERE SOURCE='raw.S' AND BATCH_ID=1"#,
            "BREAKING=false",
            "EPOCH_NANOSECOND",
            r#""ROWS"=0 AND CONTENT_HASH="#,
            r#"SELECT COUNT(*) FROM "raw"."_TQ_DRAFTS""#,
            "SQLROWCOUNT, 0) <> 1",
            "ROLLBACK; RETURN 'stale: stage=registry reason=draft_changed'",
            r#"INSERT INTO "raw"."BATCHES""#,
            "INSERT INTO _TQ_RUNS",
            ":tq_state_hash",
            "stage=commit",
            "COMMIT;",
        ],
    );
    assert_eq!(sql.matches("tq_state_hash :=").count(), 1);
    let tail = &sql[sql.find("DELETE FROM").unwrap()..];
    assert!(!tail.contains("LISTAGG("));
    assert!(!tail.contains("FROM \"DWH\".\"Sales_CHANGES\""));
    assert_eq!(sql.matches("COMMIT;").count(), 1);
}

#[test]
fn trusted_discovery_uses_the_confirmed_header_and_keeps_empty_parts() {
    // Even a completely empty delivery names its branches. A pending
    // batch in a carrier must never extend the published prefix.
    for missing in [false, true] {
        let base = Rc::new(Fixture::default()).db();
        let mut db = Db::mock(
            base.scope.clone(),
            Box::new(move |sql| {
                assert!(!sql.contains("_TQ_DRAFTS") && !sql.contains("_TQ_GUARDS"));
                assert!(!sql.contains(" AS DIGEST") && !sql.contains("PART_INDEX"));
                if sql.starts_with("SELECT COALESCE(MAX(BATCH_ID)") {
                    return Ok(vec![row(&["1"])]);
                }
                if sql.starts_with("SELECT SOURCE,BATCH_ID") {
                    assert!(sql.contains(r#"FROM "DB"."raw"."BATCHES""#));
                    assert!(sql.contains("BATCH_ID<=1"));
                    assert!(!sql.contains("CONTENT_HASH"));
                    return Ok(vec![row(&[SOURCE, "1", "false", "20123000000", "0"])]);
                }
                if sql.starts_with("SELECT BATCH_ID,BODY FROM _TQ_BATCH_LOG") {
                    assert!(sql.contains("BATCH_ID>0 AND BATCH_ID<=1"));
                    return Ok(if missing {
                        vec![]
                    } else {
                        vec![row(&["1", &serde_json::to_string(&record())?])]
                    });
                }
                base.query(sql)
            }),
        );
        db.registry.database = "DB.raw".into();
        db.trusted = true;
        db.set_runs_schema(Some(&format!("DB.DWH.{:032x}", 7)))
            .unwrap();
        let observed = registry::discover(&db, &proposal(), None, 22);
        if missing {
            assert!(observed.is_err());
        } else {
            let (interval, history) = observed.unwrap();
            assert_eq!(interval.to.version, 1);
            let mut expected = record().batch;
            expected.trust_counts();
            assert!(history.trusted);
            assert_eq!(history.batches, [expected]);
        }
    }
}

#[test]
fn trusted_opening_checks_the_last_batch_under_the_same_fence() {
    let mut source = record();
    source.batch.trust_counts();
    let row = previous_run(&source).unwrap();
    let head: RefreshReceipt = serde_json::from_str(row[7].as_deref().unwrap()).unwrap();
    let db = Rc::new(Fixture::default()).db();
    let mut cut = ReleaseSnapshot {
        version: head.version,
        scope: db.scope.clone(),
        request_id: "opening".into(),
        pin: "cut".into(),
        heads: vec![head],
        publications: vec![],
    };
    let mut p = Program::default();
    p.serialize();
    let inputs = [source.input];
    release::guard_cut(&db, &mut p, &inputs, &cut).unwrap();
    let sql = fixture::unescape(&p.server_transaction().unwrap());
    fixture::ordered(
        &sql,
        &[
            "UPDATE _TQ_FENCE",
            "COUNT(DISTINCT BATCH_ID)=1",
            "MAX(BATCH_ID)=1",
            "FROM \"raw\".\"BATCHES\"",
            "COMMIT;",
        ],
    );
    assert!(release::guard_cut(&db, &mut p, &[], &cut).is_err());
    cut.heads[0].positions[0].generation = "wrong".into();
    assert!(release::guard_cut(&db, &mut p, &inputs, &cut).is_err());
}

#[test]
fn multi_batch_and_stored_history_use_all_key_roles_or_only_revision_for_unit() -> Result<()> {
    let mut source = record();
    source.batch.trust_counts();
    let row = previous_run(&source)?;
    let receipt: RefreshReceipt = serde_json::from_str(row[7].as_deref().unwrap())?;
    for unit in [false, true] {
        let mut plan: RefreshPlan = serde_json::from_str(row[6].as_deref().unwrap())?;
        let d = &mut plan.definition;
        d.slots.retain(|s| s.name != "id");
        let h = d.history.as_mut().unwrap();
        h.key.clear();
        let registry = plan
            .request
            .discovery
            .as_mut()
            .unwrap()
            .history
            .as_mut()
            .unwrap();
        let mut next = registry.batches[0].clone();
        next.batch_id += 1;
        registry.batches.push(next);
        for schema in registry.formats.values_mut() {
            schema.columns.clear();
            schema.layout.remove("id");
        }
        if !unit {
            for (name, ty) in [("ZONE", "text"), ("AT", "timestamp"), ("N", "decimal")] {
                h.key.push(name.into());
                d.slots.push(Slot {
                    name: name.into(),
                    ty: ty.into(),
                    nullable: false,
                    formula: name.into(),
                });
                for schema in registry.formats.values_mut() {
                    schema.columns.insert(name.into(), name.into());
                    schema.layout.insert(
                        name.into(),
                        SchemaColumn {
                            ty: SchemaProfile::snowflake_type(ty).unwrap().into(),
                            nullable: false,
                        },
                    );
                }
            }
        }
        d.key = h.key.clone();
        d.key.push(h.revision.clone());
        for schema in registry.formats.values() {
            d.validate_history_schema(schema, SchemaProfile::Snowflake)?;
        }
        let version = d.slots.iter().find(|s| s.name == "V").unwrap().clone();
        plan.check_reads.push((d.address.clone(), vec![version]));
        for view in [false, true] {
            plan.definition.view = view;
            let mut program = Program::default();
            ingest::build(&mut program, &plan, &receipt.publication, true)?;
            let sql = fixture::unescape(&program.server_transaction()?);
            let (over, group, id) = if unit {
                (
                    r#"MAX("revision") OVER ()"#,
                    r#"GROUP BY "revision" HAVING"#,
                    r#"ARRAY_CONSTRUCT() AS "new_id""#,
                )
            } else {
                (
                    r#"OVER (PARTITION BY "ZONE", "AT", "N")"#,
                    r#"GROUP BY "ZONE", "AT", "N", "revision" HAVING"#,
                    r#"ARRAY_CONSTRUCT("key_0", TO_VARCHAR(CONVERT_TIMEZONE('UTC', "key_1"), 'YYYY-MM-DD"T"HH24:MI:SS.FF9"Z"'), TO_VARCHAR("key_2")) AS "new_id""#,
                )
            };
            assert!(sql.contains(over), "{sql}");
            assert!(sql.contains(id), "{sql}");
            assert_eq!(sql.contains(group), view, "{sql}");
            assert!(!sql.contains(r#""id""#), "{sql}");
        }
    }
    Ok(())
}

#[test]
fn virtual_delivery_has_no_payload_writes_and_checks_after_visibility() {
    let mut source = record();
    source.batch.trust_counts();
    let row = previous_run(&source).unwrap();
    let mut plan: RefreshPlan = serde_json::from_str(row[6].as_deref().unwrap()).unwrap();
    plan.definition.view = true;
    plan.seal();
    let mut db = Rc::new(Fixture::default()).db();
    assert!(check_plan(&db, &plan, None).is_err());
    db.trusted = true;
    db.registry.database = "DB.raw".into();
    let id = "f".repeat(32);
    db.set_runs_schema(Some(&format!("DB.DWH.{id}"))).unwrap();
    let mut p = Program::default();
    p.serialize();
    p.check_views(&[Address {
        database: "DB.CONTROL".into(),
        table: "READER_CHECK".into(),
    }]);
    append(&mut p, &source).unwrap();
    let sql = fixture::unescape(&execute::history_transaction(&db, &plan, 20123, p, None).unwrap());
    assert!(!sql.contains("CREATE TEMPORARY TABLE") && !sql.contains("Sales_CHANGES"));
    for token in [
        "SHA2(",
        "LISTAGG(",
        "CONTENT_HASH",
        "content_hash",
        "_TQ_GUARDS",
    ] {
        assert!(!sql.contains(token), "{token}");
    }
    assert!(!sql.contains(&format!("INSERT INTO \"DB\".\"CONTROL\".\"TQ_{id}__Sales")));
    fixture::ordered(
        &sql,
        &[
            "CREATE TEMPORARY VIEW",
            "BEGIN TRANSACTION;",
            "UPDATE _TQ_FENCE",
            "INSERT INTO _TQ_BATCH_LOG",
            "INSERT INTO \"DB\".\"raw\".\"BATCHES\"",
            &format!("INSERT INTO \"DB\".\"CONTROL\".\"TQ_{id}___TQ_RUNS\""),
            "READER_CHECK",
            "check: read_contracts view",
            "COMMIT;",
        ],
    );
}

#[test]
fn trusted_first_delivery_and_rebuild_use_the_confirmed_carrier_directly() {
    let mut source = record();
    source.batch.trust_counts();
    let row = previous_run(&source).unwrap();
    let plan: RefreshPlan = serde_json::from_str(row[6].as_deref().unwrap()).unwrap();
    let mut db = Rc::new(Fixture::default()).db();
    db.trusted = true;
    db.registry.database = "DB.raw".into();
    let id = "f".repeat(32);
    db.set_runs_schema(Some(&format!("DB.DWH.{id}"))).unwrap();
    let block = |admitting: bool| {
        let mut p = Program::default();
        p.serialize();
        p.require("SELECT COUNT(*)=1 FROM _TQ_SERVER");
        if admitting {
            append(&mut p, &source).unwrap();
        }
        let drafts = registry::drafts(&db);
        fixture::unescape(
            &execute::history_transaction(&db, &plan, 20123, p, (!admitting).then_some(&drafts))
                .unwrap(),
        )
    };
    let initial = block(true);
    fixture::ordered(
        &initial,
        &[
            "BEGIN TRANSACTION;",
            "FROM \"raw\".\"T0\" WHERE \"_batch_id\" = 1",
            &format!("INSERT INTO \"DB\".\"CONTROL\".\"TQ_{id}__Sales_CHANGES\""),
            "tq_state_hash IS NOT NULL",
            "UPDATE _TQ_FENCE",
            "SELECT COUNT(*)=1 FROM _TQ_SERVER",
            "INSERT INTO _TQ_BATCH_LOG",
            "COALESCE(MAX(BATCH_ID),0)=0",
            "INSERT INTO \"DB\".\"raw\".\"BATCHES\"",
            &format!("INSERT INTO \"DB\".\"CONTROL\".\"TQ_{id}___TQ_RUNS\""),
            "COMMIT;",
        ],
    );
    assert_eq!(initial.matches("FROM \"raw\".\"T0\" WHERE").count(), 1);
    let rebuilt = block(false);
    for sql in [&initial, &rebuilt] {
        assert_eq!(
            sql.matches("FROM \"raw\".\"T0\" WHERE \"_batch_id\" = 1")
                .count(),
            1
        );
        assert_eq!(sql.matches("UPDATE _TQ_FENCE").count(), 1);
        assert!(
            sql.find("tq_state_hash IS NOT NULL").unwrap() < sql.find("UPDATE _TQ_FENCE").unwrap()
        );
        assert!(!sql.contains("_tq_part_"));
        assert!(!sql.contains("CONTENT_HASH") && !sql.contains("content_hash"));
        assert!(!sql.contains("DIGEST = "));
        assert!(!sql.contains("_TQ_GUARDS"));
    }
    assert_eq!(
        replay(
            &db,
            &Request {
                project: PROJECT,
                source: &source.input.address.scan(),
                generation: &source.input.generation,
                batch: &source.batch
            },
            &source,
            None
        )
        .unwrap(),
        source.batch
    );
    assert!(!rebuilt.contains("INSERT INTO \"DB\".\"raw\".\"BATCHES\""));
    assert!(!rebuilt.contains("_TQ_DRAFTS"));
    assert!(rebuilt.contains("COALESCE(MAX(BATCH_ID),0)=1"));
}

#[test]
fn guarded_commit_and_lost_response_recover_exact_result_without_planning() {
    let f = Rc::new(Fixture::default());
    let original = record();
    let mut batch = original.batch.clone();
    batch.published_at = 0;
    batch.published_at_nanos = 0;
    for part in &mut batch.parts {
        part.content_hash = None;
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
    assert!(!sql.contains("__typeql_keys"));
    assert!(!sql.contains("_tq_pair_candidates"));
    assert!(!sql.contains("_tq_latest_"), "no inverse to check");
    let mut pos = 0;
    for step in [
        "CREATE TEMPORARY",
        "BEGIN TRANSACTION;",
        "_TQ_GUARDS",
        "SELECT COUNT(*)=0",
        "INSERT INTO _TQ_BATCH_LOG",
        "SQLROWCOUNT, 0) <> 1",
        "AS DIGEST",
        "AS checked",
        "AS patched",
        "tq_state_hash := (SELECT DIGEST FROM",
        "tq_state_hash IS NOT NULL",
        r#"INSERT INTO "raw"."BATCHES""#,
        "SQLROWCOUNT, 0) <> 1",
        "INSERT INTO _TQ_RUNS",
        ":tq_state_hash",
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
    f.revision.set(2);
    let result = run(&mut f.db(), &req, |_, _, _| panic!("replay must not plan"));
    assert_eq!(result.unwrap(), saved.batch);
    assert_eq!(f.readbacks.get(), 2);
    assert_eq!(f.writes.borrow().len(), 1);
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
fn a_check_failure_never_commits() {
    let req = record();
    let f = Rc::new(Fixture::default());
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
            check_error(&req, &format!("check: pair {data}"), 1),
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
    assert!(sql.contains("UPDATE _TQ_SERVER SET BODY="));
    assert!(sql.contains(&record().input.plan_id));
    assert_eq!(sql.matches("COMMIT;").count(), 1);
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
}

#[test]
fn a_reassigned_queue_attempt_is_fenced_before_refusal_and_before_data_dml() {
    let f = Rc::new(Fixture::default());
    let id = "c".repeat(32);
    let b = record().batch;
    let req = request(&b);
    f.reject.set(true);
    let rejected = run_claimed(&mut f.db(), &req, bind, &id, "current").unwrap_err();
    assert_eq!(
        rejected.downcast_ref::<PublishError>(),
        Some(&PublishError::Rejected)
    );
    // A resumed old worker sees a corrected draft. Its operation proof
    // must still fail inside the actual data transaction.
    f.reject.set(false);
    assert!(run_claimed(&mut f.db(), &req, bind, &id, "former-claim").is_err());
    assert!(!f.committed.get());
    let new_id = "d".repeat(32);
    let receipt = run_claimed(&mut f.db(), &req, bind, &new_id, "corrected").unwrap();
    assert!(f.committed.get());
    let writes = f.writes.borrow().len();
    let replay = run_claimed(
        &mut f.db(),
        &req,
        |_, _, _| panic!("replay replanned"),
        &new_id,
        "retry",
    )
    .unwrap();
    assert_eq!(receipt, replay);
    assert_eq!(f.writes.borrow().len(), writes);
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
fn uncertain_statement_closes_only_its_family_until_the_server_deadline() {
    use crate::server::batches::Families;
    use typeql_protocol::refresh::publish::{PublishReply, PublishRequest, RequestedPart};
    for committed in [false, true] {
        let f = Rc::new(Fixture::default());
        let batch = record().batch;
        let req = request(&batch);
        let wire = PublishRequest {
            source: SOURCE.into(),
            generation: req.generation.into(),
            batch_id: 1,
            breaking: false,
            parts: batch
                .parts
                .iter()
                .map(|p| RequestedPart {
                    version: p.version,
                    schema_version: p.schema_version,
                    expected_rows: p.rows,
                })
                .collect(),
        };
        let families = Families::default();
        let send = || {
            families.run(&wire, || {
                let result = run(&mut f.db(), &req, bind)
                    .map_err(|e| *e.downcast::<PublishError>().unwrap());
                crate::server::batches::snowflake::reply(&wire, false, result)
            })
        };
        // The SQL API has lost the response before the manifest is visible.
        f.unknown.set(true);
        assert!(matches!(
            send(),
            PublishReply::PreviousAttemptUnresolved { .. }
        ));
        let reads = f.lookups.borrow().len();
        let retry = send();
        assert!(matches!(
            retry,
            PublishReply::PreviousAttemptUnresolved {
                examined: false,
                retry_after_seconds: 1..,
                ..
            }
        ));
        assert_eq!(f.lookups.borrow().len(), reads);
        assert_eq!(f.writes.borrow().len(), 1);
        let other = PublishRequest {
            source: "raw.OTHER".into(),
            ..wire.clone()
        };
        assert_eq!(
            families.run(&other, || PublishReply::Conflict),
            PublishReply::Conflict
        );
        f.unknown.set(false);
        f.committed.set(committed);
        families.elapse_timeout(SOURCE);
        let result = send();
        assert!(matches!(result, PublishReply::Published { .. }));
        assert_eq!(send(), result);
        assert_eq!(f.writes.borrow().len(), if committed { 1 } else { 2 });
    }
}
#[test]
fn an_unaccepted_predecessor_skips_compilation_and_draft_checks() {
    let f = Rc::new(Fixture::default());
    let first = record().batch;
    let mut next = first.clone();
    next.batch_id = 2;
    let gap = || {
        let e = run(&mut f.db(), &request(&next), |_, _, _| {
            panic!("examined a future batch")
        })
        .unwrap_err();
        assert_eq!(
            e.downcast_ref::<PublishError>(),
            Some(&PublishError::PredecessorNotAccepted)
        );
    };
    gap();
    assert!(f.writes.borrow().is_empty());
    f.reject.set(true);
    assert!(run(&mut f.db(), &request(&first), bind).is_err());
    gap();
    assert_eq!(f.writes.borrow().len(), 1);
    f.reject.set(false);
    assert_eq!(run(&mut f.db(), &request(&first), bind).unwrap(), first);
    assert_eq!(run(&mut f.db(), &request(&next), bind).unwrap(), next);
    assert!(f.second.get());
}
