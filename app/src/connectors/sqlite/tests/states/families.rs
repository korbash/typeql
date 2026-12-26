//! Adapter-level tests using the ordinary history fixture. The CLI suite
//! builds both the decoder and reference checks from a real Lua model.
use super::*;

fn member(f: &Fixture, mut plan: RefreshPlan, name: &str, other: &str) -> Result<RefreshPlan> {
    let source = address("raw", name);
    let d = &mut plan.definition;
    d.target = format!("shop.{name}");
    plan.request.target = d.target.clone();
    d.input = Some(source.clone());
    plan.reads = vec![source];
    d.address = address("dwh", name);
    d.slots
        .iter_mut()
        .find(|s| s.name == "VER")
        .unwrap()
        .nullable = false;
    let h = d.history.as_mut().unwrap();
    h.identity = name.into();
    h.family = true;
    h.branches.remove(&DELETED);
    h.branch_formulas.remove(&DELETED);
    let target = address("dwh", other);
    h.targets = vec![HistoryTarget {
        address: target.clone(),
        key: vec!["id".into()],
        identity: other.into(),
    }];
    let mut plan = bound(f, plan)?;
    let id = plan.request.discovery.as_ref().unwrap().intervals[0]
        .to
        .version;
    plan.jobs[0].sql = plan.jobs[0]
        .sql
        .replace("raw.EVENTS", &format!("raw.{name}"))
        .replace("nullif(version,-1)", "1")
        .replace("version AS _tq_label", "1 AS _tq_label");
    let at = quote(&Stage::At(&target).name());
    plan.jobs.push(Job {
        id: format!("batch_{id}_{}", family_reference_id(&target)),
        role: JobRole::Check,
        sql: format!(
            "SELECT 'missing reference' AS violation, x.id AS new_id FROM dwh.{name} x
            WHERE x.V IS NOT NULL AND NOT EXISTS (SELECT 1 FROM temp.{at} y WHERE y.id=x.V)"
        ),
    });
    plan.seal();
    Ok(plan)
}

fn joint() -> Result<(Fixture, Vec<RefreshPlan>)> {
    let (mut f, template) = fixture()?;
    f.0.coordinated = true;
    f.source()?.execute_batch(r#"
        DELETE FROM _TQ_DRAFTS;
        CREATE TABLE A(_batch_id INTEGER NOT NULL, id INTEGER NOT NULL, revision INTEGER NOT NULL, params JSON NOT NULL);
        CREATE TABLE B(_batch_id INTEGER NOT NULL, id INTEGER NOT NULL, revision INTEGER NOT NULL, params JSON NOT NULL);
        INSERT INTO A VALUES(1,10,1,'{"v":20}');
        INSERT INTO B VALUES(1,20,1,'{"v":10}');
        INSERT INTO _TQ_DRAFTS VALUES ('raw.A',1,0,1,1),('raw.B',1,0,1,1);
    "#)?;
    let plans = vec![
        member(&f, template.clone(), "A", "B")?,
        member(&f, template, "B", "A")?,
    ];
    Ok((f, plans))
}

fn untouched(f: &Fixture) -> Result<()> {
    for (db, query, expected) in [
        (f.current()?, "SELECT COUNT(*) FROM sqlite_schema", 0),
        (f.source()?, "SELECT COUNT(*) FROM BATCHES", 0),
        (f.source()?, "SELECT COUNT(*) FROM _TQ_DRAFTS", 2),
    ] {
        assert_eq!(db.query_row(query, [], |r| r.get::<_, usize>(0))?, expected);
    }
    Ok(())
}

#[test]
fn cycles_are_atomic_in_either_order_and_replay_only_as_the_same_group() -> Result<()> {
    for reverse in [false, true] {
        let (f, mut plans) = joint()?;
        if reverse {
            plans.reverse();
        }
        let rejected = f.execute(plans[0].clone()).unwrap_err().to_string();
        assert!(rejected.contains("missing reference"), "{rejected}");
        untouched(&f)?;
        crate::refresh::bind_delivery(&mut plans)?;
        assert!(f.execute(plans[0].clone()).is_err());
        let request = AdapterRequest::ExecuteFamilies(plans.clone());
        let response = f.0.run(request.clone())?;
        let AdapterResponse::FamiliesPublished(ref receipts) = response else {
            panic!()
        };
        assert_eq!(receipts.len(), 2);
        for (plan, receipt) in plans.iter().zip(receipts) {
            plan.accept(receipt)?;
            assert_eq!(receipt.counters.inserted, 1);
        }
        assert_eq!(f.0.run(request)?, response);
        let mut foreign = plans.clone();
        crate::refresh::bind_delivery(&mut foreign)?;
        foreign[0] = plans[0].clone();
        assert!(f.0.run(AdapterRequest::ExecuteFamilies(foreign)).is_err());
        for (db, query, count) in [
            (
                f.current()?,
                "SELECT COUNT(*) FROM A JOIN B ON A.V=B.id AND B.V=A.id",
                1,
            ),
            (f.current()?, "SELECT COUNT(*) FROM _tq_runs", 2),
            (f.source()?, "SELECT COUNT(*) FROM BATCHES", 2),
            (f.source()?, "SELECT COUNT(*) FROM _TQ_DRAFTS", 0),
        ] {
            assert_eq!(db.query_row(query, [], |r| r.get::<_, usize>(0))?, count);
        }
    }
    Ok(())
}

#[test]
fn a_later_family_draft_is_not_an_empty_queue_or_part_of_this_delivery() -> Result<()> {
    let (f, mut plans) = joint()?;
    let mut preview = plans[0].clone();
    preview.request.discovery = None;
    preview.jobs.clear();
    crate::refresh::bind_delivery(&mut plans)?;
    f.0.run(AdapterRequest::ExecuteFamilies(plans))?;
    let db = f.source()?;
    db.execute("INSERT INTO _TQ_DRAFTS VALUES ('raw.A',3,0,3,0)", [])?;
    assert!(f
        .discover(preview.clone())
        .unwrap_err()
        .to_string()
        .contains("gap"));
    db.execute("INSERT INTO _TQ_DRAFTS VALUES ('raw.A',2,0,2,0)", [])?;
    let d = f.discover(preview)?;
    assert_eq!(d.intervals[0].batches.len(), 1);
    assert_eq!(d.intervals[0].to.version, 2);
    Ok(())
}

#[test]
fn a_late_registry_collision_cannot_skip_or_replace_one_manifest() -> Result<()> {
    for policy in ["IGNORE", "REPLACE"] {
        let (f, mut plans) = joint()?;
        f.source()?.execute_batch(&format!(
            "DROP TABLE BATCHES;
             CREATE TABLE BATCHES(source,batch_id,breaking,published_at,rows,
                 PRIMARY KEY(source,batch_id), UNIQUE(batch_id) ON CONFLICT {policy})"
        ))?;
        crate::refresh::bind_delivery(&mut plans)?;
        let error = f.0.run(AdapterRequest::ExecuteFamilies(plans)).unwrap_err();
        assert!(
            error.to_string().contains("UNIQUE constraint failed"),
            "{error}"
        );
        untouched(&f)?;
    }
    Ok(())
}

#[test]
fn omitting_a_required_reference_check_invalidates_even_a_resealed_plan() -> Result<()> {
    let (_f, mut plans) = joint()?;
    let mut wrong = plans[0].clone();
    wrong.jobs.last_mut().unwrap().id =
        format!("batch_2_{}", family_reference_id(&address("dwh", "B")));
    wrong.seal();
    assert!(wrong.validate().unwrap_err().contains("reference checks"));
    plans[0].jobs.retain(|job| !job.family_reference_check());
    plans[0].seal();
    assert!(plans[0]
        .validate()
        .unwrap_err()
        .contains("reference checks"));
    Ok(())
}

#[test]
fn any_failure_rolls_back_both_files_and_preserves_every_draft() -> Result<()> {
    for failure in [
        "missing",
        "decode",
        "interrupted",
        "stale",
        "uncoordinated",
        "future",
    ] {
        let (mut f, mut plans) = joint()?;
        match failure {
            "missing" => f
                .source()?
                .execute_batch(r#"UPDATE B SET params='{"v":11}'"#)?,
            "decode" => {
                plans[1].jobs[1].sql = "SELECT 'invalid document' AS violation".into();
                plans[1].seal();
            }
            "interrupted" => {
                f.0.progress = |p| {
                    if p == Checkpoint::BeforeCommit {
                        Err("stop".into())
                    } else {
                        Ok(())
                    }
                }
            }
            "stale" => f
                .source()?
                .execute_batch("UPDATE _TQ_DRAFTS SET rows=7 WHERE source='raw.B'")?,
            "uncoordinated" => f.0.coordinated = false,
            "future" => f.source()?.execute_batch(
                r#"UPDATE B SET params='{"v":11}';
                INSERT INTO A VALUES(2,11,1,'{"v":20}');
                INSERT INTO _TQ_DRAFTS VALUES ('raw.A',2,0,2,1)"#,
            )?,
            _ => unreachable!(),
        }
        crate::refresh::bind_delivery(&mut plans)?;
        let error = f.0.run(AdapterRequest::ExecuteFamilies(plans)).unwrap_err();
        if matches!(failure, "missing" | "future") {
            assert!(error.to_string().contains("missing reference"), "{error}");
        }
        if failure == "future" {
            assert_eq!(
                f.source()?
                    .execute("DELETE FROM _TQ_DRAFTS WHERE batch_id=2", [])?,
                1
            );
        }
        untouched(&f)?;
    }
    Ok(())
}
