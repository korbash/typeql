//! The logical name, physical table and scope are identical in both archives.
//! The transport rejects any fallback to the other archive, including on retry.
use super::*;
use std::{cell::RefCell, rc::Rc};

const CLOSED: &str = r#""DB"."Closed""One"."_TQ_RUNS""#;
const SCHEMA: &str = "Closed\"One";

fn row(values: &[&str]) -> Vec<Option<String>> {
    values.iter().map(|value| Some(value.to_string())).collect()
}

fn session(closed: bool, saved: bool, blocks: Rc<RefCell<Vec<String>>>) -> Db {
    let (plan, receipt) = inputs::tests::publication();
    let runs = if closed { CLOSED } else { "_TQ_RUNS" };
    let record = row(&[
        "42",
        "shop.Sales",
        "DB.DWH.Sales",
        "gen",
        "1",
        &plan.plan_id,
        &serde_json::to_string(&plan).unwrap(),
        &serde_json::to_string(&receipt).unwrap(),
        "1",
        &"a".repeat(64),
    ]);
    Db::mock(
        receipt.scope,
        Box::new(move |sql| {
            if sql.starts_with("SELECT RUN_SEQ, TARGET") {
                assert!(sql.contains(&format!("FROM {runs} WHERE ")), "{sql}");
                return Ok(if saved { vec![record.clone()] } else { vec![] });
            }
            if sql.starts_with("SELECT DATE_PART") {
                return Ok(vec![row(&["50000"])]);
            }
            if sql.starts_with("DESCRIBE TABLE ") {
                let layout = if sql.contains("_CHANGES") {
                    derived::journal_layout(&plan.definition)?
                } else {
                    derived::layout(&plan.definition)?
                };
                return Ok(layout
                    .into_iter()
                    .map(|(name, c)| {
                        row(&[&name, &c.ty, "COLUMN", if c.nullable { "Y" } else { "N" }])
                    })
                    .collect());
            }
            if sql.starts_with("SELECT COUNT(*) FROM ") {
                return Ok(vec![row(&["0"])]);
            }
            if sql.starts_with("SELECT (SELECT DIGEST FROM") {
                return Ok(vec![row(&[&"a".repeat(64)])]);
            }
            if sql.starts_with("SELECT IFF(") {
                return Ok(vec![row(&["1"])]);
            }
            if sql.starts_with("EXECUTE IMMEDIATE ") {
                blocks.borrow_mut().push(sql.to_owned());
                if sql.contains("COMMIT;") {
                    return Err("lost commit response".into());
                }
                return Ok(vec![row(&["[0,0,0,0,0,0,50000]"])]);
            }
            panic!("unexpected statement: {sql}");
        }),
    )
    .with_runs_schema(closed.then_some(SCHEMA))
    .unwrap()
}

#[test]
fn selected_schema_is_one_local_identifier_and_never_part_of_the_wire_request() {
    let mut db = session(false, false, Default::default());
    let contents = vec!["one".to_owned()];
    assert_eq!(db.runs_table().unwrap(), "_TQ_RUNS");
    assert_eq!(
        db.release_pin(&contents),
        fingerprint(&("DB", "CONTROL", &contents))
    );
    db.set_runs_schema(Some(SCHEMA)).unwrap();
    for bad in [
        "",
        " ",
        " padded",
        "CONTROL",
        "DB.OTHER",
        "a\0b",
        "a\nb",
        &"x".repeat(256),
    ] {
        assert!(db.set_runs_schema(Some(bad)).is_err());
        assert_eq!(db.runs_table().unwrap(), CLOSED);
    }
    let (plan, _) = inputs::tests::publication();
    for schema in [None, Some(SCHEMA)] {
        let response =
            respond_for_generation(AdapterRequest::Execute(plan.clone()), schema).unwrap();
        assert!(matches!(response, AdapterResponse::Error(message) if message.contains("fenced")));
    }
    assert_eq!(db.schema, "CONTROL");
    assert_eq!(db.registry.scan(), "raw.BATCHES");
}

#[test]
fn identical_cuts_in_separate_archives_have_distinct_pins() {
    let (mut plan, receipt) = inputs::tests::publication();
    plan.request.discovery = None;
    let request = ReleaseRequest {
        version: VERSION,
        dialect: "snowflake".into(),
        compiler: plan.compiler.clone(),
        build: "build".into(),
        scope: receipt.scope.clone(),
        targets: [(
            plan.definition.target.clone(),
            plan.definition.address.clone(),
        )]
        .into(),
        ordinary: Default::default(),
    };
    let read = |closed| {
        let db = session(closed, true, Default::default());
        let discovery = inputs::discover(&db, &plan, 50).unwrap();
        assert_eq!(discovery.previous.as_ref(), Some(&receipt));
        assert_eq!(
            inputs::prior_input(&db, &receipt.publication).unwrap(),
            plan.definition
        );
        let release = inputs::inspect(&db, &request).unwrap();
        assert_eq!(release.heads, [receipt.clone()]);
        (discovery.pin, release.pin)
    };
    let default = read(false);
    let closed = read(true);
    assert_ne!(default.0, closed.0);
    assert_ne!(default.1, closed.1);
    assert_eq!(closed, read(true));
    assert_eq!(default, read(false));
}

#[test]
fn ordinary_sources_change_the_release_pin_even_at_the_same_row_count() {
    let (plan, receipt) = inputs::tests::publication();
    let digest = Rc::new(std::cell::Cell::new('a'));
    let current = digest.clone();
    let db = Db::mock(
        receipt.scope.clone(),
        Box::new(move |sql| {
            if sql.starts_with("SELECT RUN_SEQ, TARGET") {
                assert!(sql.contains(&format!("FROM {CLOSED} WHERE ADDRESS")));
                return Ok(vec![]);
            }
            if sql.starts_with("DESCRIBE TABLE ") {
                return Ok(vec![row(&["code", "VARCHAR", "COLUMN", "N"])]);
            }
            assert!(sql.contains(" AS DIGEST"));
            let value = if sql.contains("REFERENCE_CODES") {
                current.get()
            } else {
                'a'
            };
            Ok(vec![row(&["7", &value.to_string().repeat(64)])])
        }),
    )
    .with_runs_schema(Some(SCHEMA))
    .unwrap();
    let mut request = ReleaseRequest {
        version: VERSION,
        dialect: "snowflake".into(),
        compiler: plan.compiler,
        build: "build".into(),
        scope: receipt.scope,
        targets: [(plan.definition.target, plan.definition.address)].into(),
        ordinary: Default::default(),
    };
    let contents = vec!["same archive".to_owned()];
    let pin = |r: &ReleaseRequest| inputs::release_pin(&db, r, &contents).unwrap();
    assert_eq!(pin(&request), db.release_pin(&contents));
    let address = |name: &str| Address {
        database: "ext".into(),
        table: name.into(),
    };
    request.ordinary.insert(address("REFERENCE_CODES"));
    let first = pin(&request);
    request.ordinary.insert(address("NAMES"));
    let checked = pin(&request);
    assert_ne!(first, checked);
    digest.set('b');
    assert_ne!(checked, pin(&request));
    digest.set('a');
    assert_eq!(checked, pin(&request));
    request.ordinary.remove(&address("REFERENCE_CODES"));
    assert_ne!(first, pin(&request));
}

#[test]
fn recovery_never_falls_back_to_another_generations_run() {
    let (plan, receipt) = inputs::tests::publication();
    let lookup = RecoveryRequest {
        version: VERSION,
        plan_id: plan.plan_id.clone(),
        target: plan.request.target.clone(),
        scope: receipt.scope.clone(),
        dialect: "snowflake".into(),
    };
    let recover = |closed| {
        run(
            session(closed, closed, Default::default()),
            AdapterRequest::Recover(lookup.clone()),
        )
    };
    assert_eq!(recover(false).unwrap_err().to_string(), NO_COMMITTED_RUN);
    assert_eq!(
        recover(true).unwrap(),
        AdapterResponse::Recovered {
            plan: Box::new(plan),
            receipt
        }
    );
}

#[test]
fn trial_commit_and_post_commit_replay_share_the_selected_archive() {
    let blocks = Rc::new(RefCell::new(Vec::new()));
    let db = session(true, false, blocks.clone());
    let (mut plan, _) = inputs::tests::publication();
    plan.request.discovery = Some(inputs::discover(&db, &plan, 50).unwrap());
    plan.seal();
    let other = session(false, false, blocks.clone());
    let stale = run(other, AdapterRequest::Execute(plan.clone())).unwrap_err();
    assert!(stale.to_string().starts_with("stale:"), "{stale}");
    assert!(blocks.borrow().is_empty());

    let error = run(db, AdapterRequest::Execute(plan)).unwrap_err();
    assert!(error.is::<execute::Interrupted>(), "{error}");
    let blocks = blocks.borrow();
    assert_eq!(blocks.len(), 2);
    for block in blocks.iter() {
        assert!(block.contains(&format!("FROM {CLOSED} WHERE PLAN_ID=")));
        // Trial and commit must guard the same head, including aliases
        // of the physical address, in the selected generation.
        assert!(block.contains(&format!("FROM {CLOSED} WHERE (TARGET=")));
        assert!(block.contains(" OR ADDRESS="));
        assert!(!block.contains("FROM _TQ_RUNS"));
    }
    assert!(!blocks[0].contains(&format!("INSERT INTO {CLOSED}")));
    assert!(blocks[1].contains(&format!("INSERT INTO {CLOSED}")));
}
