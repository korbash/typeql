//! Hostile cases of the server write right on the offline service schema.
//! Every refusal happens before the standard Execute sends any block.
use super::super::fixture::*;
use super::*;
use std::rc::Rc;

fn slot() -> Generation {
    Generation {
        generation: "g1".into(),
        writer_schema: "DWH".into(),
        reader_schema: "READER".into(),
        runs_schema: None,
    }
}

/// A server with the pinned writer generation `g1` at revision 7.
fn setup() -> (Rc<Server>, Db, RefreshPlan, RefreshReceipt) {
    let (plan, receipt) = inputs::tests::publication();
    let server = Rc::new(Server::default());
    let db = server.db(receipt.scope.clone());
    server.rev.set(7);
    let mut slots = generation::Slots::default();
    slots.reserve(&db, &slot()).unwrap();
    server.set_state(&State {
        slots,
        journal: "main".into(),
        revision: 7,
        generation: Some("g1".into()),
        ..Default::default()
    });
    (server, db, plan, receipt)
}

fn operation(id: &str, plan: &RefreshPlan) -> Operation {
    Operation {
        id: id.into(),
        runs_schema: None,
        plan_id: plan.plan_id.clone(),
        generation: "g1".into(),
    }
}

/// The run log row of a committed refresh of `plan`.
fn archived(plan: &RefreshPlan, receipt: &RefreshReceipt) -> Vec<Option<String>> {
    row(&[
        "1",
        &receipt.definition.target,
        "DB.DWH.Sales",
        &receipt.publication.generation,
        "1",
        &plan.plan_id,
        &serde_json::to_string(plan).unwrap(),
        &serde_json::to_string(receipt).unwrap(),
        "1",
        &"a".repeat(64),
    ])
}

#[test]
fn a_grant_binds_one_attempt_of_one_plan_in_the_pinned_generation() {
    let (server, db, plan, _) = setup();
    let first = operation("attempt-1", &plan);
    let fence = begin(&db, PROJECT, 7, "granted", &first).unwrap();
    assert_eq!(
        fence,
        Fence {
            revision: 8,
            operation: first.clone(),
        }
    );
    let [block] = <[String; 1]>::try_from(server.blocks.take()).unwrap();
    ordered(
        &block,
        &[
            "UPDATE _TQ_LOCK SET REV=REV+1 WHERE REV=7;",
            "UPDATE _TQ_SERVER SET BODY=",
            " AND BODY=",
            "COMMIT;",
        ],
    );
    let stored = server.state().unwrap();
    assert_eq!(stored.journal, "granted");
    assert_eq!(state::view(stored).fence, Some(fence.clone()));

    // At most one pending attempt.
    assert!(begin(&db, PROJECT, 8, "again", &operation("attempt-2", &plan)).is_err());
    end(&db, PROJECT, 8, "settled", &fence, &plan).unwrap();
    // Only the pinned generation, a sealed plan ID and a plain attempt ID.
    let foreign = Operation {
        generation: "g2".into(),
        ..operation("attempt-3", &plan)
    };
    let unsealed = Operation {
        plan_id: "plan".into(),
        ..operation("attempt-4", &plan)
    };
    for refused in [foreign, unsealed, operation(" ", &plan)] {
        assert!(begin(&db, PROJECT, 9, "refused", &refused).is_err());
    }
    // A grant computed from an older state.
    assert!(begin(&db, PROJECT, 8, "stale", &operation("attempt-5", &plan)).is_err());
    assert_eq!(server.blocks.take().len(), 1);
    assert_eq!(server.state().unwrap().operation, None);
}

#[test]
fn the_guard_compares_the_stored_text_and_reports_a_refusal() {
    let (server, db, plan, _) = setup();
    let fence = begin(&db, PROJECT, 7, "granted", &operation("attempt-1", &plan)).unwrap();
    // Equal JSON in another spelling: the guard must not serialize again.
    let stored = format!(" {} ", server.body.borrow().as_deref().unwrap());
    *server.body.borrow_mut() = Some(stored.clone());
    let guard = grant(&db, PROJECT, &fence, &plan).unwrap();
    let (condition, refusal) = guard.parts();
    assert!(condition.contains(&format!("MAX(BODY)={}", lit(&stored))));
    assert!(condition.contains(&lit(&state::owner(&db, PROJECT))));
    assert!(condition.contains("FROM _TQ_SERVER"));
    // Both refusals are reported as such, never as a lost response.
    assert!(refusal.starts_with("stale: "));
    let (_, standalone) = execute::Guard::standalone(&db).parts();
    assert!(standalone.starts_with("refresh: "));
}

#[test]
fn a_revoked_superseded_or_foreign_grant_writes_nothing() {
    let (server, db, plan, receipt) = setup();
    let first = begin(&db, PROJECT, 7, "granted", &operation("attempt-1", &plan)).unwrap();
    let revoked = Err(RefreshError::Failed(REVOKED.into()));

    // Another plan, another scope or another project.
    let mut other = plan.clone();
    other.compiler = "another compiler".into();
    other.seal();
    assert_eq!(run(&db, PROJECT, &first, &other), revoked);
    let mut foreign = plan.clone();
    foreign.request.scope = Some(AccessScope {
        role: "another".into(),
        ..receipt.scope.clone()
    });
    foreign.seal();
    assert!(run(&db, PROJECT, &first, &foreign).is_err());
    assert!(run(&db, "another project", &first, &plan).is_err());

    // An ordinary journal write must never grant the same operation anew.
    assert!(state::save_state(&db, PROJECT, 8, "saved", None).is_err());
    let mut other_fence = first.clone();
    other_fence.revision -= 1;
    assert!(end(&db, PROJECT, 8, "wrong", &other_fence, &plan).is_err());
    assert_eq!(run(&db, PROJECT, &other_fence, &plan), revoked);
    end(&db, PROJECT, 8, "settled", &first, &plan).unwrap();
    assert_eq!(run(&db, PROJECT, &first, &plan), revoked);
    let second = begin(&db, PROJECT, 9, "again", &operation("attempt-2", &plan)).unwrap();
    for late in [&first, &other_fence] {
        assert_eq!(run(&db, PROJECT, late, &plan), revoked);
    }
    let transitions = server.blocks.take();
    assert_eq!(transitions.len(), 3);
    assert!(transitions
        .iter()
        .all(|block| block.contains("UPDATE _TQ_SERVER SET BODY=")));

    // The current grant returns an archived outcome without a new write.
    server.runs.borrow_mut().push(archived(&plan, &receipt));
    assert_eq!(run(&db, PROJECT, &second, &plan), Ok(receipt));
    // Without any server state nothing is granted.
    *server.body.borrow_mut() = None;
    assert_eq!(run(&db, PROJECT, &second, &plan), revoked);
    assert!(server.blocks.borrow().is_empty());
}

#[test]
fn settling_proves_the_outcome_under_the_lock_and_drops_the_grant() {
    let (server, db, plan, receipt) = setup();
    let first = begin(&db, PROJECT, 7, "granted", &operation("attempt-1", &plan)).unwrap();
    server.blocks.take();
    assert_eq!(
        end(&db, PROJECT, 8, "settled", &first, &plan).unwrap(),
        None
    );
    let [block] = <[String; 1]>::try_from(server.blocks.take()).unwrap();
    let absent = format!(
        "SELECT COUNT(*)=0 FROM _TQ_RUNS WHERE PLAN_ID={}",
        lit(&plan.plan_id)
    );
    ordered(
        &block,
        &[
            "WHERE REV=8;",
            &absent,
            "UPDATE _TQ_SERVER SET BODY=",
            "COMMIT;",
        ],
    );
    let state = server.state().unwrap();
    assert_eq!(state.operation, None);
    assert_eq!(state.journal, "settled");
    // Nothing is pending any more.
    assert!(end(&db, PROJECT, 9, "again", &first, &plan).is_err());

    let second = begin(&db, PROJECT, 9, "granted", &operation("attempt-2", &plan)).unwrap();
    let mut other = plan.clone();
    other.compiler = "another compiler".into();
    other.seal();
    assert!(end(&db, PROJECT, 10, "other plan", &second, &other).is_err());
    server.runs.borrow_mut().push(archived(&plan, &receipt));
    server.blocks.take();
    assert_eq!(
        end(&db, PROJECT, 10, "settled", &second, &plan).unwrap(),
        Some(receipt)
    );
    let [block] = <[String; 1]>::try_from(server.blocks.take()).unwrap();
    let present = format!(
        "SELECT COUNT(*)=1 FROM _TQ_RUNS WHERE PLAN_ID={}",
        lit(&plan.plan_id)
    );
    ordered(&block, &[&present, "UPDATE _TQ_SERVER SET BODY="]);
    assert_eq!(server.state().unwrap().operation, None);
}

#[test]
fn the_writer_generation_is_pinned_once() {
    let server = Rc::new(Server::default());
    let (plan, receipt) = inputs::tests::publication();
    let db = server.db(receipt.scope);
    generation::change(&db, PROJECT, 0, "pinned", &slot(), true).unwrap();
    let [block] = <[String; 1]>::try_from(server.blocks.take()).unwrap();
    ordered(
        &block,
        &[
            "WHERE REV=0;",
            "SELECT COUNT(*)=0 FROM _TQ_SERVER",
            "INSERT INTO _TQ_SERVER (OWNER_ID, BODY) VALUES (",
            "COMMIT;",
        ],
    );
    let state = server.state().unwrap();
    assert_eq!(state.generation.as_deref(), Some("g1"));
    assert_eq!(state.revision, 1);
    // A repeat uses readback. A later reservation cannot replace this slot.
    for generation in ["g1", "g2", "", " g1"] {
        let other = Generation {
            generation: generation.into(),
            ..slot()
        };
        assert!(generation::change(&db, PROJECT, 1, "moved", &other, true).is_err());
    }
    begin(&db, PROJECT, 1, "granted", &operation("attempt-1", &plan)).unwrap();
    assert!(generation::change(&db, PROJECT, 2, "gone", &slot(), false).is_err());
    assert_eq!(server.blocks.take().len(), 1);
}

#[test]
fn a_state_written_before_the_server_api_loads_and_keeps_its_fields() {
    let server = Rc::new(Server::default());
    let (plan, receipt) = inputs::tests::publication();
    let db = server.db(receipt.scope);
    server.rev.set(3);
    *server.body.borrow_mut() = Some(r#"{"journal":"main","inputs":{}}"#.into());
    let (_, old) = state::read(&db, PROJECT).unwrap();
    let old = old.unwrap();
    assert_eq!(
        old,
        State {
            journal: "main".into(),
            ..Default::default()
        }
    );
    assert_eq!(state::view(old).fence, None);
    generation::change(&db, PROJECT, 3, "pinned", &slot(), true).unwrap();
    let fence = begin(&db, PROJECT, 4, "granted", &operation("attempt-1", &plan)).unwrap();
    assert!(state::save_state(&db, PROJECT, 5, "saved", None).is_err());
    let saved = server.state().unwrap();
    assert_eq!(saved.generation.as_deref(), Some("g1"));
    assert_eq!(saved.operation, Some(fence.operation));
    assert_eq!(saved.revision, 5);
}

#[test]
fn an_input_keeps_its_generation_under_every_spelling_of_its_address() {
    let server = Rc::new(Server::default());
    let (plan, receipt) = inputs::tests::publication();
    let db = server.db(receipt.scope);
    let input = |database: &str, table: &str, generation: &str| Input {
        address: Address {
            database: database.into(),
            table: table.into(),
        },
        generation: generation.into(),
        contract: "trusted".into(),
        target: plan.request.target.clone(),
        plan_id: plan.plan_id.clone(),
        bootstrap: true,
    };
    let mut state = State::default();
    let valid = |database: &str, table: &str| {
        let mut i = input(database, table, "");
        i.generation = fingerprint(&i.address);
        i
    };
    state::replace_inputs(&db, &mut state, &[valid("raw", "S")]).unwrap();
    for moved in [input("raw", "S", "gen-b"), valid("DB.raw", "S")] {
        assert!(state::replace_inputs(&db, &mut state.clone(), &[moved]).is_err());
    }
    // Another generation needs another address.
    state::replace_inputs(&db, &mut state, &[valid("raw", "S2")]).unwrap();
}

#[test]
fn the_candidate_and_current_keep_separate_archives_during_recovery() {
    let (server, db, plan, receipt) = setup();
    let mut state = server.state().unwrap();
    let mut slots = generation::Slots::default();
    let initial = Generation {
        generation: "old".into(),
        writer_schema: "OLD".into(),
        reader_schema: "OLD_READER".into(),
        runs_schema: None,
    };
    slots.reserve(&db, &initial).unwrap();
    slots.promote(&db, "old", "old").unwrap();
    let second = Generation {
        runs_schema: Some("ARCHIVE".into()),
        ..slot()
    };
    slots.reserve(&db, &second).unwrap();
    state.slots = slots;
    state.generation = Some("old".into());
    state.release = Some("old".into());
    server.set_state(&state);
    let mut op = operation("attempt", &plan);
    assert!(begin(&db, PROJECT, 7, "invalid archive", &op).is_err());
    op.runs_schema = Some("ARCHIVE".into());
    let fence = begin(&db, PROJECT, 7, "granted", &op).unwrap();
    assert_eq!(server.state().unwrap().generation.as_deref(), Some("old"));
    server.blocks.take();
    assert!(grant(&db, PROJECT, &fence, &plan).is_err());
    assert!(end(&db, PROJECT, 8, "wrong", &fence, &plan).is_err());
    assert!(server.lookups.borrow().is_empty());
    assert!(server.blocks.borrow().is_empty());

    let db = db.with_runs_schema(Some("ARCHIVE")).unwrap();
    grant(&db, PROJECT, &fence, &plan).unwrap();
    let mut forged = fence.clone();
    forged.operation.generation = "old".into();
    assert!(end(&db, PROJECT, 8, "wrong", &forged, &plan).is_err());
    assert!(server.lookups.borrow().is_empty());
    server.race_on_lookup.set(true);
    assert!(end(&db, PROJECT, 8, "revoke", &fence, &plan).is_err());
    assert!(server.blocks.borrow().is_empty());
    assert_eq!(server.state().unwrap().operation.as_ref(), Some(&op));
    server.runs.borrow_mut().push(archived(&plan, &receipt));
    assert_eq!(
        end(&db, PROJECT, 9, "settled", &fence, &plan).unwrap(),
        Some(receipt)
    );
    let runs = r#"FROM "DB"."ARCHIVE"."_TQ_RUNS" WHERE PLAN_ID"#;
    let lookups = server.lookups.take();
    assert_eq!(lookups.len(), 2);
    assert!(lookups.iter().all(|sql| sql.contains(runs)));
    let blocks = server.blocks.take();
    assert_eq!(blocks.len(), 1);
    ordered(
        &blocks[0],
        &[
            "UPDATE _TQ_LOCK SET REV=REV+1 WHERE REV=9;",
            "SELECT COUNT(*)=1",
            runs,
            "UPDATE _TQ_SERVER SET BODY=",
            "COMMIT;",
        ],
    );
}

#[test]
fn a_grant_to_another_writer_schema_cannot_write_or_revoke_this_plan() {
    let (server, db, plan, _) = setup();
    let mut state = server.state().unwrap();
    let slot = Generation {
        writer_schema: "FOREIGN".into(),
        ..slot()
    };
    state.slots.candidate = Some(slot.clone());
    state.slots.used = vec![slot];
    server.set_state(&state);
    let fence = begin(&db, PROJECT, 7, "granted", &operation("attempt", &plan)).unwrap();
    server.blocks.take();
    assert!(grant(&db, PROJECT, &fence, &plan).is_err());
    assert!(end(&db, PROJECT, 8, "wrong", &fence, &plan).is_err());
    assert!(server.lookups.borrow().is_empty());
    assert!(server.blocks.borrow().is_empty());
}
