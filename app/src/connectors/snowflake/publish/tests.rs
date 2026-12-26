//! Local SQL-API contract tests. These check the statements and Rust state
//! machine. Only the opt-in live fixture can verify database isolation.
use super::*;
use db::Rows;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;

mod trusted;

const INT: &str = "NUMBER(38,0)";
const SOURCE: &str = "raw.S";
const PROJECT: &str = "fixture";

/// The digest of the state in an archived run.
const DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn row(values: &[&str]) -> Vec<Option<String>> {
    values.iter().map(|s| Some(s.to_string())).collect()
}

fn columns(fields: &[(&str, &str)]) -> Rows {
    fields
        .iter()
        .map(|(name, ty)| row(&[name, ty, "COLUMN", "N"]))
        .collect()
}

fn layout(fields: &BTreeMap<String, InputColumn>) -> Rows {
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
    let branches = BTreeMap::from([(DELETED, BTreeMap::new()), (1, BTreeMap::new())]);
    d.history = Some(HistoryContract {
        family: false,
        targets: Vec::new(),
        identity: "family".into(),
        key: vec!["id".into()],
        revision: "revision".into(),
        batch_id: "B".into(),
        generation: "G".into(),
        version: "V".into(),
        branches,
        branch_formulas: [(DELETED, BTreeMap::new()), (1, BTreeMap::new())].into(),
        decoding: "in declaration order".into(),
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

#[test]
fn family_provisioning_uses_a_required_variant_without_a_loader_version() {
    let mut d = proposal().definition;
    let h = d.history.as_mut().unwrap();
    h.family = true;
    h.branches.remove(&DELETED);
    h.branch_formulas.remove(&DELETED);
    d.slots.iter_mut().find(|s| s.name == "V").unwrap().nullable = false;
    d.validate().unwrap();
    let input = super::super::provision::input(&d).unwrap();
    assert!(!input.columns.contains_key("version"));
    assert_eq!(input.columns["params"].ty, "VARIANT");
    assert!(!input.columns["params"].nullable);
    d.validate_input(&input.columns, SchemaProfile::Snowflake).unwrap();
}

fn bind(_revision: u64, input: &Input, status: &Status) -> std::result::Result<Proposal, String> {
    let plan = proposal();
    assert_eq!(input.plan_id, plan.plan_id);
    assert_eq!(status.inputs.get(SOURCE), Some(input));
    Ok(Proposal {
        checks: vec![],
        plan,
        jobs: Box::new(|_, _, batch| {
            let id = batch.batch_id;
            Ok(HistoryDelivery {
                jobs: [
                    decode_job(id),
                    Job {
                        id: format!("check-{id}"),
                        role: JobRole::Check,
                        sql: format!("SELECT {id} AS checked WHERE FALSE"),
                    },
                ]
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

fn decode_job(id: u64) -> Job {
    Job {
        id: format!("decode-{id}"),
        role: JobRole::Decode { batch: id },
        sql: format!(r#"SELECT * FROM "raw"."S" WHERE "_batch_id" = {id}"#),
    }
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
    Confirmation {
        batch: batch(1, 0),
        input,
    }
}

fn batch(id: u64, rows: u64) -> Batch {
    let input = proposal().definition.input.unwrap();
    Batch::registered(&input, id, false, 20, 123_000_000, rows)
}

fn wire(batch: &Batch) -> PublishRequest {
    PublishRequest {
        source: SOURCE.into(),
        generation: record().input.generation,
        batch_id: batch.batch_id,
        breaking: batch.breaking,
        rows: batch.rows,
    }
}

fn request(delivery: &PublishRequest) -> Request<'_> {
    Request {
        project: PROJECT,
        delivery,
    }
}

#[test]
fn pair_checks_return_only_the_key_and_both_deliveries() {
    let batch = record().batch;
    let wire = wire(&batch);
    let req = request(&wire);
    let sample = serde_json::json!({"pair_conflict":1,"source":SOURCE,"new_id":[17],"new_revision":21,"old_batch":3,"old_version":-1,"new_batch":batch.batch_id,"new_version":2,"amount":"private"});
    let PublishError::Row(v) = check_error(&req, &format!("check: pair {sample}"), 1)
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
    let PublishError::Row(v) = check_error(&req, &format!("check: pair {aliased}"), 3)
    else {
        panic!("lost long witness")
    };
    assert_eq!(v.id, Some(vec![long.into(), 12.into(), false.into()]));
    assert!(v.error.contains(SOURCE));
    aliased["new_id"] = serde_json::json!([]);
    let PublishError::Row(v) = check_error(&req, &format!("check: pair {aliased}"), 0)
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

#[test]
fn an_undecoded_row_is_named_without_its_document() {
    let wire = wire(&record().batch);
    let req = request(&wire);
    let row = serde_json::json!({"error": MISFIT, "id": [17], "revision": 21,
        "version": 9, "path": "buyer"});
    let refuse = |row: &serde_json::Value| check_error(&req, &format!("check: row {row}"), 1);
    let PublishError::Row(v) = refuse(&row) else {
        panic!("lost the wrong path")
    };
    assert_eq!(
        (v.id, v.revision, v.version, v.path.as_deref()),
        (Some(vec![17.into()]), Some(21.into()), Some(9), Some("buyer"))
    );
    for (field, value) in [
        ("id", serde_json::json!([])),
        ("id", serde_json::json!([{"amount": "private"}])),
        ("revision", serde_json::json!(null)),
        ("params", serde_json::json!({"amount": "private"})),
    ] {
        let mut wrong = row.clone();
        wrong[field] = value;
        assert_eq!(refuse(&wrong), PublishError::Rejected, "{field}");
    }
}

fn previous_run(record: &Confirmation) -> Result<Vec<Option<String>>> {
    let (base, mut receipt) = inputs::tests::publication();
    let mut discovery = base.request.discovery.unwrap();
    let mut plan = proposal();
    discovery.plan_id = plan.plan_id.clone();
    discovery.version = plan.version;
    discovery.now = record.batch.published_at;
    receipt.completed_at = discovery.now;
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
        batches: vec![record.batch.clone()],
    });
    plan.request.discovery = Some(discovery);
    plan.jobs = vec![
        decode_job(1),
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
    plan.jobs.splice(2..2, pair_jobs(1));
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
    receipt.results.splice(
        0..0,
        [decode_job(1).id, "check".into()].map(|id| JobResult {
            id,
            rows: 0,
            duration_us: None,
        }),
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
        DIGEST,
    ]))
}

#[derive(Default)]
struct Fixture {
    revision: Cell<u64>,
    lookups: RefCell<Vec<String>>,
    committed: Cell<bool>,
    second: Cell<bool>,
    readbacks: Cell<usize>,
    unknown: Cell<bool>,
    wrong_receipt_generation: Cell<bool>,
    unguarded: Cell<bool>,
    /// Rows of the input table beyond the announced ones.
    extra_rows: Cell<bool>,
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
            record.batch = batch(2, 0);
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
                            ])]
                        } else {
                            vec![]
                        },
                    );
                }
                if sql.starts_with("SELECT BODY FROM _TQ_BATCH_LOG") {
                    s.readbacks.set(s.readbacks.get() + 1);
                    let mut saved = record.clone();
                    if s.second.get() {
                        saved.batch = batch(2, 0);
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
                        "BATCHES" => columns(registry::BATCHES),
                        "S" => {
                            let mut input = columns(&[
                                ("_batch_id", INT),
                                ("id", INT),
                                ("revision", INT),
                                ("version", INT),
                            ]);
                            input.push(row(&["params", "VARIANT", "COLUMN", "Y"]));
                            input
                        }
                        "Sales" => layout(&derived::layout(&plan.definition)?),
                        "Sales_CHANGES" => layout(&derived::journal_layout(&plan.definition)?),
                        "Sales__typeql_batches" => columns(&[
                            ("GENERATION", "VARCHAR"),
                            ("BATCH_ID", INT),
                            ("PUBLISHED_AT", "TIMESTAMP_TZ"),
                            ("BREAKING", "BOOLEAN"),
                            ("ROWS", INT),
                        ]),
                        _ => panic!("{sql}"),
                    });
                }
                if sql.starts_with("SELECT 1 FROM") {
                    assert!(sql.contains("BATCHES"));
                    return Ok(if s.committed.get() {
                        vec![row(&["1"])]
                    } else {
                        vec![]
                    });
                }
                if sql.starts_with(r#"SELECT COUNT(*) FROM "raw"."S" WHERE "_batch_id"="#) {
                    return Ok(vec![row(&[if s.extra_rows.get() { "1" } else { "0" }])]);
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
            r#""ROWS"=0"#,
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
fn trusted_discovery_uses_the_confirmed_header_even_of_an_empty_batch() {
    // Pending rows of the input must never extend the published prefix.
    for missing in [false, true] {
        let base = Rc::new(Fixture::default()).db();
        let mut db = Db::mock(
            base.scope.clone(),
            Box::new(move |sql| {
                assert!(!sql.contains("_TQ_DRAFTS") && !sql.contains("_TQ_GUARDS"));
                if sql.starts_with("SELECT COALESCE(MAX(BATCH_ID)") {
                    return Ok(vec![row(&["1"])]);
                }
                if sql.starts_with("SELECT SOURCE,BATCH_ID") {
                    assert!(sql.contains(r#"FROM "DB"."raw"."BATCHES""#));
                    assert!(sql.contains("BATCH_ID<=1"));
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
            let interval = observed.unwrap();
            assert_eq!(interval.to.version, 1);
            assert_eq!(interval.batches, [record().batch]);
        }
    }
}

#[test]
fn trusted_opening_checks_the_last_batch_under_the_same_fence() {
    let source = record();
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
    let source = record();
    let row = previous_run(&source)?;
    let receipt: RefreshReceipt = serde_json::from_str(row[7].as_deref().unwrap())?;
    for unit in [false, true] {
        let mut plan: RefreshPlan = serde_json::from_str(row[6].as_deref().unwrap())?;
        let d = &mut plan.definition;
        d.slots.retain(|s| s.name != "id");
        let h = d.history.as_mut().unwrap();
        h.key.clear();
        if !unit {
            for (name, ty) in [("ZONE", "text"), ("AT", "timestamp"), ("N", "decimal")] {
                h.key.push(name.into());
                d.slots.push(Slot {
                    name: name.into(),
                    ty: ty.into(),
                    nullable: false,
                    formula: name.into(),
                });
            }
        }
        d.key = h.key.clone();
        d.key.push(h.revision.clone());
        let interval = &mut plan.request.discovery.as_mut().unwrap().intervals[0];
        interval.batches.push(batch(2, 0));
        plan.jobs.insert(0, decode_job(2));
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
            // The key column of another history. A rejected row still names
            // its own key as "id".
            assert!(!sql.replace(r#"AS "id""#, "").contains(r#""id""#), "{sql}");
        }
    }
    Ok(())
}

#[test]
fn virtual_delivery_has_no_payload_writes_and_checks_after_visibility() {
    let source = record();
    let row = previous_run(&source).unwrap();
    let mut plan: RefreshPlan = serde_json::from_str(row[6].as_deref().unwrap()).unwrap();
    plan.definition.view = true;
    plan.view_query = Some("SELECT 1".into());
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
    for token in ["SHA2(", "LISTAGG(", "_TQ_GUARDS"] {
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
    let source = record();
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
            "FROM \"raw\".\"S\" WHERE \"_batch_id\" = 1",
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
    let rebuilt = block(false);
    for sql in [&initial, &rebuilt] {
        assert_eq!(
            sql.matches("FROM \"raw\".\"S\" WHERE \"_batch_id\" = 1")
                .count(),
            1
        );
        assert_eq!(sql.matches("UPDATE _TQ_FENCE").count(), 1);
        assert!(
            sql.find("tq_state_hash IS NOT NULL").unwrap() < sql.find("UPDATE _TQ_FENCE").unwrap()
        );
        assert!(!sql.contains("_TQ_GUARDS"));
    }
    let wire = wire(&source.batch);
    assert_eq!(
        replay(&db, &request(&wire), source.clone(), None).unwrap(),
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
    let wire = wire(&original.batch);
    let req = request(&wire);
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
        r#"FROM "raw"."S" WHERE "_batch_id" = 1"#,
        "check: row ",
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
    f.extra_rows.set(true);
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
    let wire = wire(&saved.batch);
    let req = request(&wire);
    assert_eq!(run(&mut f.db(), &req, bind).unwrap(), saved.batch);
    assert_eq!(f.readbacks.get(), 1);
    f.revision.set(2);
    let result = run(&mut f.db(), &req, |_, _, _| panic!("replay must not plan"));
    assert_eq!(result.unwrap(), saved.batch);
    assert_eq!(f.readbacks.get(), 2);
    assert_eq!(f.writes.borrow().len(), 1);
}

#[test]
fn an_unannounced_row_rejects_a_draft_and_conflicts_on_replay() {
    let f = Rc::new(Fixture::default());
    f.extra_rows.set(true);
    let b = wire(&record().batch);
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
    let wire = wire(&record().batch);
    let f = Rc::new(Fixture::default());
    f.reject.set(true);
    assert_eq!(
        run(&mut f.db(), &request(&wire), bind)
            .unwrap_err()
            .downcast_ref::<PublishError>(),
        Some(&PublishError::Rejected)
    );
    assert!(!f.committed.get());
}

#[test]
fn repeated_pairs_only_expose_delivery_witnesses() {
    let saved = record();
    let wire = wire(&saved.batch);
    let req = request(&wire);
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
    let mut b = wire(&record().batch);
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
    b.rows = 1;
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
    let b = wire(&record().batch);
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
    let b = wire(&record().batch);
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
fn uncertain_statement_closes_only_its_family_until_the_server_deadline() {
    use crate::server::batches::Families;
    use typeql_protocol::refresh::publish::PublishReply;
    for committed in [false, true] {
        let f = Rc::new(Fixture::default());
        let wire = wire(&record().batch);
        let req = request(&wire);
        let families = Families::default();
        let send = || {
            families.run(&wire, || {
                let result = run(&mut f.db(), &req, bind)
                    .map_err(|e| *e.downcast::<PublishError>().unwrap());
                crate::server::batches::snowflake::reply(&wire, result)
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
    let [first, next] = [1, 2].map(|id| batch(id, 0));
    let wires = [wire(&first), wire(&next)];
    let [early, late] = wires.each_ref().map(request);
    let gap = || {
        let e = run(&mut f.db(), &late, |_, _, _| {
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
    assert!(run(&mut f.db(), &early, bind).is_err());
    gap();
    assert_eq!(f.writes.borrow().len(), 1);
    f.reject.set(false);
    assert_eq!(run(&mut f.db(), &early, bind).unwrap(), first);
    assert_eq!(run(&mut f.db(), &late, bind).unwrap(), next);
    assert!(f.second.get());
}
