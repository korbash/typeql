use super::*;
use std::fs;

fn typed_input() -> Result<Fixture> {
    let f = Fixture::new()?;
    f.source()?.execute_batch(
        "DROP TABLE EVENTS;
         CREATE TABLE EVENTS(_batch_id INTEGER, _seq INTEGER, _op TEXT, ID INTEGER, V INTEGER);
         INSERT INTO EVENTS VALUES(1,1,'update',1,7);",
    )?;
    Ok(f)
}

fn register(f: &Fixture) -> Result<()> {
    f.source()?.execute_batch(
        r#"ALTER TABLE BATCHES ADD COLUMN schema_version INTEGER DEFAULT 1;
           CREATE TABLE SCHEMAS(source TEXT, schema_version INTEGER, input_table TEXT,
             columns TEXT, layout TEXT, PRIMARY KEY(source,schema_version));
           INSERT INTO SCHEMAS VALUES('raw.EVENTS',1,'EVENTS','{"ID":"ID","V":"V"}','{
             "_batch_id":{"type":"INTEGER","nullable":true},
             "_seq":{"type":"INTEGER","nullable":true},
             "_op":{"type":"TEXT","nullable":true},
             "ID":{"type":"INTEGER","nullable":true},
             "V":{"type":"INTEGER","nullable":true}}');"#,
    )?;
    Ok(())
}

#[test]
fn withdrawing_approval_stops_a_bound_run_but_replay_needs_no_file() -> Result<()> {
    let mut f = typed_input()?;
    register(&f)?;
    let path = f.0.path.with_extension("json");
    f.0.approvals = Some(path.clone());
    let mut plan = f.plan();
    plan.definition.on_schema_change = SchemaPolicy::Stop;
    let initial = f.bound_for(plan.clone())?;
    assert!(!path.exists() && !f.0.path.exists());
    let first = f.execute(initial)?;
    f.source()?.execute_batch(
        r#"CREATE TABLE NEXT(_batch_id INTEGER, _seq INTEGER, _op TEXT, ID INTEGER, V INTEGER, COMMENT TEXT);
           INSERT INTO SCHEMAS SELECT source,2,'NEXT',columns,
             json_set(layout,'$.COMMENT',json('{"type":"TEXT","nullable":true}')) FROM SCHEMAS;
           INSERT INTO NEXT VALUES(2,1,'update',1,8,'extra');
           INSERT INTO BATCHES VALUES('raw.EVENTS',2,'delta',0,1,2,2);"#,
    )?;
    let pending = f.discover(plan.clone())?;
    let changes = plan
        .definition
        .schema_changes(&pending, &plan.request.dialect)?;
    let id = &changes
        .iter()
        .find(|c| c.decision == SchemaDecision::Stop)
        .unwrap()
        .id;
    fs::write(&path, "invalid JSON")?;
    let error = f.discover(plan.clone()).unwrap_err();
    assert!(error.to_string().contains("JSON array"), "{error}");
    fs::write(&path, serde_json::to_vec(&[id])?)?;
    let approved = f.bound_for(plan.clone())?;
    assert!(approved
        .schema_changes
        .iter()
        .any(|c| c.decision == SchemaDecision::Confirmed));
    fs::remove_file(&path)?;
    let bound = approved.request.discovery.as_ref().unwrap();
    assert!(schema_approvals::recheck(&f.0, bound).is_err());
    let error = f.execute(approved.clone()).unwrap_err();
    assert!(error.to_string().contains("approvals"), "{error}");
    assert_eq!(f.discover(plan.clone())?.previous, Some(first));
    fs::write(&path, serde_json::to_vec(&[id.as_str(), "unrelated"])?)?;
    let receipt = f.execute(approved.clone())?;
    assert_eq!(receipt.positions[0].version, 2);
    fs::write(&path, "invalid JSON")?;
    // Neither replay nor a new verification needs an active permission.
    assert_eq!(f.execute(approved)?, receipt);
    assert_eq!(f.bound_for(plan)?.action, Action::Verify);
    fs::remove_file(path)?;
    Ok(())
}

fn other(f: &Fixture) -> RefreshPlan {
    let mut other = f.plan();
    other.request.target = "shop.Other".into();
    other.definition.target = other.request.target.clone();
    other.definition.address.table = "Other".into();
    other
}

fn unregister(f: &Fixture) -> Result<()> {
    f.source()?
        .execute_batch("ALTER TABLE BATCHES DROP COLUMN schema_version; DROP TABLE SCHEMAS;")?;
    Ok(())
}

#[test]
fn an_empty_verification_still_pins_the_registered_format() -> Result<()> {
    let mut f = typed_input()?;
    f.execute(f.bound()?)?;
    register(&f)?;
    let verify = f.bound()?;
    assert_eq!(verify.action, Action::Verify);
    let mut interrupted = f.0.clone();
    interrupted.fail = Some("before_commit".into());
    let error = interrupted
        .run(AdapterRequest::Execute(verify))
        .unwrap_err();
    assert!(error.to_string().contains("before_commit"), "{error}");
    unregister(&f)?;
    f.discover(other(&f))?;

    register(&f)?;
    f.execute(f.bound()?)?;
    unregister(&f)?;
    for reader in [f.plan(), other(&f)] {
        let error = f.discover(reader).unwrap_err();
        assert!(error.to_string().contains("schema"), "{error}");
    }
    // The same scope may read a different stream. A different scope does
    // not inherit this consumer's proof, even for the same raw address.
    f.source()?.execute_batch(
        "CREATE TABLE OTHER_EVENTS AS SELECT * FROM EVENTS;
         INSERT INTO BATCHES VALUES('raw.OTHER_EVENTS',1,'snapshot',0,1,1);",
    )?;
    let mut independent = other(&f);
    independent.reads[0].table = "OTHER_EVENTS".into();
    independent.definition.input = Some(independent.reads[0].clone());
    f.discover(independent)?;
    f.0.scope.role = "another".into();
    f.discover(other(&f))?;
    Ok(())
}

fn tighten_input(f: &Fixture) -> Result<()> {
    f.source()?.execute_batch(
        "ALTER TABLE EVENTS RENAME TO OLD_EVENTS;
         CREATE TABLE EVENTS(_batch_id INTEGER, _seq INTEGER, _op TEXT, ID INTEGER, V INTEGER NOT NULL);
         INSERT INTO EVENTS SELECT * FROM OLD_EVENTS;",
    )?;
    Ok(())
}

#[test]
fn direct_layout_pins_nullability_before_execution_and_across_registration() -> Result<()> {
    let fresh = typed_input()?;
    let bound = fresh.bound()?;
    tighten_input(&fresh)?;
    let error = fresh.execute(bound).unwrap_err();
    assert!(error.to_string().contains("stale"), "{error}");

    let f = typed_input()?;
    f.execute(f.bound()?)?;
    tighten_input(&f)?;
    for registered in [false, true] {
        if registered {
            register(&f)?;
            f.source()?.execute(
                "UPDATE SCHEMAS SET layout=json_set(layout,'$.V.nullable',json('false'))",
                [],
            )?;
        }
        for reader in [f.plan(), other(&f)] {
            let error = f.discover(reader).unwrap_err();
            assert!(error.to_string().contains("schema"), "{error}");
        }
    }
    Ok(())
}

#[test]
fn legacy_direct_needs_a_full_layout_before_the_registry_can_take_over() -> Result<()> {
    let f = typed_input()?;
    f.execute(f.bound()?)?;
    f.current()?
        .execute("ALTER TABLE _tq_batches DROP COLUMN first_schema", [])?;
    register(&f)?;
    let error = f.discover(other(&f)).unwrap_err();
    assert!(error.to_string().contains("Verify"), "{error}");
    unregister(&f)?;
    let verify = f.bound()?;
    assert_eq!(verify.action, Action::Verify);
    f.execute(verify)?;
    register(&f)?;
    f.discover(other(&f))?;
    Ok(())
}

#[test]
fn another_consumers_ledger_cannot_replace_the_accepted_position() -> Result<()> {
    let f = typed_input()?;
    f.execute(f.bound()?)?;
    register(&f)?;
    f.execute(f.bound_for(other(&f))?)?;
    assert_eq!(f.bound()?.action, Action::Verify);
    f.current()?
        .execute("DELETE FROM _tq_batches WHERE target='shop.T'", [])?;
    let error = f.bound().unwrap_err();
    assert!(
        error.to_string().contains("accepted batch history"),
        "{error}"
    );
    Ok(())
}
