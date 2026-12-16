//! Exercise the operator transfer with genuine standalone ledger entries,
//! including WAL data. The fixture supplies the pinned static plan.
use super::*;
use crate::server::{self, adopt, Build, Config, Journal};
use serde_json::json;
use std::fs;

fn request(f: &Fixture, plan: &RefreshPlan) -> ReleaseRequest {
    let d = &plan.definition;
    ReleaseRequest {
        version: VERSION,
        dialect: "sqlite".into(),
        compiler: plan.compiler.clone(),
        build: "build".into(),
        scope: f.0.scope.clone(),
        targets: BTreeMap::from([(d.target.clone(), d.address.clone())]),
        ordinary: BTreeSet::new(),
    }
}

#[test]
fn transfer_keeps_the_wal_history_and_refuses_a_second_pin() -> Result<()> {
    let (f, plan) = fixture()?;
    let old = f.current()?;
    old.execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")?;
    let applied = bound(&f, plan.clone())?;
    let receipt = f.execute(applied.clone())?;
    let request = request(&f, &plan);
    let root = env::temp_dir().join(format!("typeql-adopt-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root)?;
    let config: Config = serde_json::from_value(json!({
        "project":"store","profile":"sqlite","scope":f.0.scope,
        "read_scope":{"connection":"fixture","role":"reader","policy":"all"},
        "journal":root.join("typeql-server.sqlite"),
        "repository":root.join("attested.json"),
        "adapter":env::current_exe()?, "listen":"127.0.0.1:0"
    }))?;
    let build = Build {
        commit: "current".into(),
        tree: "tree".into(),
        sdk: "sdk".into(),
        build_id: request.build.clone(),
    };
    fs::write(&config.repository, serde_json::to_vec(&build)?)?;
    Journal::initialize(&config)?;
    let transfer = |settings: &Settings| -> server::Result<()> {
        let journal = adopt::reserve(&config)?;
        adopt::transfer(&journal, &config, settings, &build, &request, |snapshot| {
            assert_eq!(snapshot.heads.as_slice(), std::slice::from_ref(&receipt));
            for conn in [f.source().unwrap(), f.current().unwrap()] {
                conn.busy_timeout(Duration::ZERO).unwrap();
                assert!(conn.execute_batch("BEGIN IMMEDIATE").is_err());
            }
            Ok(vec![plan.clone()])
        })
    };
    let mut wrong = f.0.clone();
    wrong.scope.role = "other".into();
    assert!(transfer(&wrong).is_err());
    old.execute_batch("CREATE TABLE _tq_server_generation(foreign_id TEXT)")?;
    assert!(transfer(&f.0).is_err());
    old.execute_batch("DROP TABLE _tq_server_generation")?;
    f.source()?.execute_batch("UPDATE LIVE SET V=41")?;
    assert!(transfer(&f.0).is_err());
    f.source()?.execute_batch("UPDATE LIVE SET V=42")?;
    let journal = Journal::open(&config)?;
    assert_eq!(server::status(&config)?["adoption_pending"], true);
    assert!(server::start(&config).is_err());
    assert_eq!(journal.transaction(Journal::pinned)?, None);
    assert!(journal.path().is_err());

    old.execute("INSERT INTO _tq_runs VALUES('foreign','{}','{}')", [])?;
    assert!(transfer(&f.0).is_err());
    old.execute("DELETE FROM _tq_runs WHERE plan_id='foreign'", [])?;
    assert!(journal.path().is_err());

    // A changed main after copying cannot expose the staged file. Retrying
    // the same operation must create a new destination and finish atomically.
    let mut changed = build.clone();
    changed.commit = "moved".into();
    fs::write(&config.repository, serde_json::to_vec(&changed)?)?;
    assert!(transfer(&f.0).is_err());
    assert!(journal.path().is_err());
    fs::write(&config.repository, serde_json::to_vec(&build)?)?;
    transfer(&f.0)?;
    assert_eq!(server::status(&config)?["adoption_pending"], false);
    assert_eq!(journal.transaction(Journal::pinned)?, Some(build.clone()));
    assert_eq!(journal.active()?, None);
    assert_eq!(journal.transaction(crate::release::active)?, None);
    assert!(transfer(&f.0).is_err());
    let mut managed = f.0.clone();
    managed.path = journal.path()?;
    assert_ne!(managed.path, f.0.path);
    let lookup = RecoveryRequest {
        version: applied.version,
        plan_id: applied.plan_id.clone(),
        target: applied.request.target.clone(),
        scope: managed.scope.clone(),
        dialect: "sqlite".into(),
    };
    assert_eq!(
        managed.run(AdapterRequest::Recover(lookup))?,
        AdapterResponse::Recovered {
            plan: Box::new(applied),
            receipt: receipt.clone()
        }
    );
    let copy = Connection::open(&managed.path)?;
    let first = |db: &Connection| {
        db.query_row("SELECT id, revision, FIRST_ID, GEN FROM T", [], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
            ))
        })
    };
    assert_eq!(first(&copy)?, first(&old)?);
    assert_eq!(first(&copy)?.2, 1);
    assert_eq!(first(&copy)?.3, receipt.positions[0].generation);
    assert!(first(&old).is_ok());
    assert!(!storage::exists(&old, "main", "_tq_server_generation")?);
    assert!(storage::exists(&copy, "main", "_tq_server_generation")?);
    drop(copy);
    fs::remove_dir_all(root)?;
    Ok(())
}

#[test]
fn previously_retained_generations_require_their_own_input_evidence() -> Result<()> {
    let (f, plan) = fixture()?;
    f.execute(bound(&f, plan.clone())?)?;
    let AdapterResponse::Release(snapshot) =
        f.0.run(AdapterRequest::InspectRelease(request(&f, &plan)))?
    else {
        panic!("missing release");
    };
    assert_eq!(f.0.history_inputs(&snapshot)?.len(), 1);
    let db = f.current()?;
    for update in [
        "UPDATE T__typeql_batches SET GENERATION='previous'",
        "UPDATE T SET GEN='previous'",
    ] {
        let restore = if update.contains("__typeql_batches") {
            "UPDATE T__typeql_batches SET GENERATION=?"
        } else {
            "UPDATE T SET GEN=?"
        };
        db.execute(update, [])?;
        let error = f.0.history_inputs(&snapshot).unwrap_err();
        assert!(error.contains("earlier generation"), "{error}");
        db.execute(restore, [&snapshot.heads[0].positions[0].generation])?;
    }
    Ok(())
}
