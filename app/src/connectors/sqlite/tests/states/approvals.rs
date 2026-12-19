use super::*;
use std::fs;

#[test]
fn withdrawing_approval_stops_a_bound_run_but_replay_needs_no_file() -> Result<()> {
    let (mut f, mut plan) = fixture()?;
    let path = f.0.path.with_extension("json");
    f.0.approvals = Some(path.clone());

    plan.definition.on_schema_change = SchemaPolicy::Stop;
    plan.seal();
    let initial = bound(&f, plan.clone())?;
    assert!(!path.exists() && !f.0.path.exists());
    let first = f.execute(initial)?;
    let raw = f.source()?;
    raw.execute_batch(r#"CREATE TABLE NEXT(V INTEGER NOT NULL,_batch_id INTEGER NOT NULL,revision INTEGER NOT NULL,id INTEGER NOT NULL,COMMENT INTEGER);
INSERT INTO SCHEMAS SELECT source,9,version,'NEXT',json_set(layout,'$.COMMENT',json('{"type":"INTEGER","nullable":true}')),columns FROM SCHEMAS WHERE schema_version=4;
INSERT INTO NEXT VALUES(8,2,2,10,7);"#)?;
    raw.execute(
        "INSERT INTO _TQ_DRAFTS VALUES('raw.EVENTS',2,0,2,1,?)",
        [combined(&[hash(&[&[7, 8, 2, 10, 2]])])],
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
    assert!(f.discover(plan.clone()).is_err());
    fs::write(&path, serde_json::to_vec(&[id])?)?;
    let approved = bound(&f, plan.clone())?;
    assert!(approved
        .schema_changes
        .iter()
        .any(|c| c.decision == SchemaDecision::Confirmed));
    fs::remove_file(&path)?;
    let cut = approved.request.discovery.as_ref().unwrap();
    assert!(schema_approvals::recheck(&f.0, cut).is_err());
    assert!(f.execute(approved.clone()).is_err());
    assert_eq!(f.discover(plan.clone())?.previous, Some(first));
    fs::write(&path, serde_json::to_vec(&[id.as_str(), "unrelated"])?)?;
    let receipt = f.execute(approved.clone())?;
    assert_eq!(receipt.positions[0].version, 2);
    fs::write(&path, "invalid JSON")?;
    // Neither replay nor a new verification needs an active permission.
    assert_eq!(f.execute(approved)?, receipt);
    assert_eq!(bound(&f, plan)?.action, Action::Verify);
    fs::remove_file(path)?;
    Ok(())
}

#[test]
fn a_bound_run_and_later_verification_pin_nullability() -> Result<()> {
    for accepted in [false, true] {
        let (f, plan) = fixture()?;
        let pinned = bound(&f, plan.clone())?;
        if accepted {
            f.execute(pinned.clone())?;
            assert_eq!(bound(&f, plan.clone())?.action, Action::Verify);
        }
        f.source()?.execute_batch(r#"ALTER TABLE LIVE RENAME TO OLD_LIVE;
CREATE TABLE LIVE(V INTEGER,_batch_id INTEGER NOT NULL,revision INTEGER NOT NULL,id INTEGER NOT NULL);
INSERT INTO LIVE SELECT * FROM OLD_LIVE;
UPDATE SCHEMAS SET layout=json_set(layout,'$.V.nullable', json('true')) WHERE schema_version=4;"#)?;
        if accepted {
            assert!(bound(&f, plan).is_err());
        } else {
            assert!(f.execute(pinned).is_err());
        }
    }
    Ok(())
}
#[test]
fn another_consumer_cannot_claim_the_accepted_position() -> Result<()> {
    let (f, plan) = fixture()?;
    f.execute(bound(&f, plan.clone())?)?;
    let mut other = plan.clone();
    other.request.target = "shop.Other".into();
    other.definition.target = other.request.target.clone();
    other.definition.address.table = "Other".into();
    other.seal();
    assert!(f.discover(other).is_err());
    assert_eq!(bound(&f, plan)?.action, Action::Verify);
    Ok(())
}
