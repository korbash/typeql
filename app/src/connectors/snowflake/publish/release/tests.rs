//! Exercise the transaction builder and the reader's confirmation against
//! one local service schema. The transport applies the writes. We assert
//! the SQL preconditions separately because the fixture is not Snowflake.
use super::super::fixture::{ordered, Reply, Server, PROJECT};
use super::super::generation::{self, Generation, Slots};
use super::*;
use std::rc::Rc;
use typeql_protocol::read_manifest::{ReadBinding, VERSION};

fn setup() -> (Rc<Server>, Db) {
    let server = Rc::new(Server::default());
    let db = server.db(AccessScope {
        connection: "fixture".into(),
        role: "WRITER".into(),
        policy: "all".into(),
    });
    server.rev.set(7);
    let mut slots = Slots::default();
    slots
        .reserve(
            &db,
            &Generation {
                generation: "first".into(),
                writer_schema: "DATA_1".into(),
                reader_schema: "READ_1".into(),
                runs_schema: None,
            },
        )
        .unwrap();
    server.set_state(&State {
        journal: "prepared".into(),
        revision: 7,
        generation: Some("first".into()),
        slots,
        ..Default::default()
    });
    (server, db)
}

fn manifest(id: &str) -> ReadManifest {
    ReadManifest {
        version: VERSION,
        sdk: typeql_core::ENGINE_HASH.into(),
        scope: AccessScope {
            connection: "fixture".into(),
            role: "READER".into(),
            policy: "visible".into(),
        },
        profile: SchemaProfile::Snowflake,
        release: id.into(),
        commit: format!("trusted '{id}'"),
        bindings: vec![ReadBinding {
            name: "dwh.Sales".into(),
            address: Address {
                database: "DATA_1".into(),
                table: "Sales".into(),
            },
            physical: Address {
                database: "READ_1".into(),
                table: "Sales".into(),
            },
            managed: true,
            definition: "daily".into(),
            population: "day".into(),
            equations: [("SUM".into(), "sum".into())].into_iter().collect(),
            max_lag: None,
        }],
    }
}

fn input(contract: &str) -> Input {
    let address = Address {
        database: "raw".into(),
        table: "Events".into(),
    };
    Input {
        generation: fingerprint(&address),
        address,
        contract: contract.into(),
        plan_id: "a".repeat(64),
        target: "dwh.Sales".into(),
        bootstrap: false,
    }
}

fn issue(
    db: &Db,
    rev: u64,
    new: &ReadManifest,
    expected: Option<&ReadManifest>,
) -> std::result::Result<(), String> {
    open(
        db,
        PROJECT,
        rev,
        "opened",
        &[input(&new.release)],
        &Release {
            manifest: new,
            expected,
            generation: "first",
        },
    )
}

#[test]
fn the_manifest_inputs_and_journal_switch_in_one_writer_transaction() {
    let (server, db) = setup();
    let first = manifest("first");
    issue(&db, 7, &first, None).unwrap();
    let state = server.state().unwrap();
    assert_eq!(state.revision, 8);
    assert_eq!(state.release.as_ref(), Some(&first.release));
    assert_eq!(state.journal, "opened");
    assert_eq!(state.inputs.get("raw.Events"), Some(&input("first")));
    let blocks = server.blocks.take();
    assert_eq!(blocks.len(), 1);
    let block = &blocks[0];
    ordered(
        block,
        &[
            "UPDATE _TQ_LOCK SET REV=REV+1 WHERE REV=7;",
            "SELECT COUNT(*)=0 FROM TQ_SERVER_RELEASES WHERE RELEASE='first'",
            "SELECT COUNT(*)=0 FROM TQ_SERVER_ACTIVE",
            "INSERT INTO TQ_SERVER_RELEASES",
            "IF (COALESCE(SQLROWCOUNT, 0) <> 1)",
            "INSERT INTO TQ_SERVER_ACTIVE",
            "IF (COALESCE(SQLROWCOUNT, 0) <> 1)",
            "FROM TQ_SERVER_RELEASES JOIN TQ_SERVER_ACTIVE",
            "UPDATE _TQ_SERVER SET BODY=",
            " AND BODY=",
            "COMMIT;",
        ],
    );
    assert_eq!(block.matches("COMMIT;").count(), 1);
    assert!(!block.contains("_TQ_RUNS"));
    let old = server.releases.borrow()[0].clone();
    assert_eq!(old[1], serde_json::to_string(&first).unwrap());
    assert_eq!(old[2], serde_json::to_string(&first.scope).unwrap());

    let report = manifest("report");
    issue(&db, 8, &report, Some(&first)).unwrap();
    let blocks = server.blocks.take();
    assert_eq!(blocks.len(), 1);
    let block = &blocks[0];
    ordered(
        block,
        &[
            "WHERE REV=8;",
            "MAX(RELEASE)='first' FROM TQ_SERVER_ACTIVE",
            "MAX(MANIFEST)=",
            "MAX(SCOPE)=",
            "MAX(PROFILE)='snowflake'",
            "INSERT INTO TQ_SERVER_RELEASES",
            "UPDATE TQ_SERVER_ACTIVE SET RELEASE='report' WHERE RELEASE='first'",
            "UPDATE _TQ_SERVER SET BODY=",
            "COMMIT;",
        ],
    );
    assert!(!block.contains("UPDATE TQ_SERVER_RELEASES"));
    assert!(!block.contains("DELETE FROM TQ_SERVER_RELEASES"));
    assert_eq!(server.releases.borrow().len(), 2);
    assert_eq!(server.releases.borrow()[0], old);
    assert_eq!(
        server.state().unwrap().inputs["raw.Events"].contract,
        "report"
    );
}

#[test]
fn confirmation_distinguishes_loss_before_and_after_commit() {
    for reply in [Reply::Lost, Reply::Stale, Reply::CommitLost, Reply::Commit] {
        let (server, db) = setup();
        server.reply.set(reply);
        server.hidden.set(reply == Reply::Commit);
        let first = manifest("first");
        let result = issue(&db, 7, &first, None);
        if reply == Reply::CommitLost {
            assert_eq!(result, Ok(()));
        } else {
            assert_eq!(result.unwrap_err(), RELOAD);
        }
        let committed = matches!(reply, Reply::CommitLost | Reply::Commit);
        assert_eq!(server.state().unwrap().release.is_some(), committed);
        assert_eq!(server.releases.borrow().len(), usize::from(committed));
        assert_eq!(server.blocks.borrow().len(), 1);
    }
}

#[test]
fn stale_or_malformed_requests_never_send_a_transaction() {
    let (server, db) = setup();
    let first = manifest("first");
    assert!(issue(&db, 6, &first, None).is_err());
    assert!(issue(&db, 7, &first, Some(&first)).is_err());
    let mut invalid = first.clone();
    invalid.scope.role = db.scope.role.clone();
    assert!(issue(&db, 7, &invalid, None).is_err());
    invalid = first.clone();
    invalid.sdk.push('!');
    assert!(issue(&db, 7, &invalid, None).is_err());
    let release = Release {
        manifest: &first,
        expected: None,
        generation: "first",
    };
    for wrong in [
        input("older"),
        Input {
            generation: "not-the-address".into(),
            ..input("first")
        },
        Input {
            bootstrap: true,
            ..input("first")
        },
    ] {
        assert!(open(&db, PROJECT, 7, "opened", &[wrong], &release).is_err());
    }
    let mut state = server.state().unwrap();
    state.operation = Some(state::Operation {
        generation: "first".into(),
        runs_schema: None,
        id: "attempt".into(),
        plan_id: "a".repeat(64),
    });
    server.set_state(&state);
    assert!(issue(&db, 7, &first, None).is_err());
    assert!(server.blocks.borrow().is_empty());
    assert_eq!(server.rev.get(), 7);
}

#[test]
fn a_racing_switch_and_reinterpretation_of_a_live_table_are_refused() {
    let (server, db) = setup();
    let first = manifest("first");
    issue(&db, 7, &first, None).unwrap();
    let old = server.state().unwrap();
    let _ = server.blocks.take();
    let report = manifest("report");
    let mut stale = first.clone();
    stale.commit.push('!');
    assert!(issue(&db, 8, &report, Some(&stale)).is_err());
    let mut altered = report.clone();
    altered.bindings[0]
        .equations
        .insert("SUM".into(), "count".into());
    assert!(issue(&db, 8, &altered, Some(&first)).is_err());
    let mut alias = report.clone();
    alias.bindings[0].address = first.bindings[0].physical.batches();
    alias.bindings[0].physical = alias.bindings[0].address.clone();
    alias.bindings[0].managed = false;
    assert!(issue(&db, 8, &alias, Some(&first)).is_err());
    *server.active.borrow_mut() = None;
    assert!(issue(&db, 8, &report, Some(&first)).is_err());
    assert!(server.blocks.borrow().is_empty());
    assert_eq!(server.state().unwrap(), old);
}

#[test]
fn promotion_binds_both_schemas_and_preserves_every_previous_address() {
    let (server, db) = setup();
    let first = manifest("first");
    issue(&db, 7, &first, None).unwrap();
    let old = server.releases.borrow()[0].clone();
    let next = Generation {
        generation: "second".into(),
        writer_schema: "DATA_2".into(),
        reader_schema: "READ_2".into(),
        runs_schema: Some("RUNS_2".into()),
    };
    generation::change(&db, PROJECT, 8, "prepared", &next, true).unwrap();
    let _ = server.blocks.take();
    let promote = |m: &ReadManifest| {
        open(
            &db,
            PROJECT,
            9,
            "next",
            &[input("second")],
            &Release {
                manifest: m,
                expected: Some(&first),
                generation: "second",
            },
        )
    };
    let mut second = manifest("second");
    // A previous slot is still valid for existing readers, never as the new slot.
    assert!(promote(&second).is_err());
    second.bindings[0].address.database = "DB.DATA_2".into();
    for (db, table) in [
        ("READ_1", "Sales"),
        ("OTHER.READ_2", "Sales"),
        ("READ_2", "Sales__typeql_batches"),
    ] {
        second.bindings[0].physical = Address {
            database: db.into(),
            table: table.into(),
        };
        assert!(promote(&second).is_err());
    }
    assert!(server.blocks.borrow().is_empty());
    assert_eq!(server.rev.get(), 9);
    second.bindings[0].physical = Address {
        database: "READ_2".into(),
        table: "Sales".into(),
    };
    second.bindings[0].population = "weekly".into();
    promote(&second).unwrap();
    assert_eq!(server.blocks.borrow().len(), 1);
    let state = server.state().unwrap();
    assert_eq!(state.slots.current, Some(next));
    assert!(state.slots.candidate.is_none());
    assert_eq!(state.slots.predecessors, ["first"]);
    assert_eq!(state.generation.as_deref(), Some("second"));
    assert_eq!(state.release.as_deref(), Some("second"));
    assert_eq!(server.releases.borrow()[0], old);
    assert_eq!(server.releases.borrow().len(), 2);
}

#[test]
fn restart_needs_the_actual_reader_scope_generation_and_unambiguous_rows() {
    let (server, db) = setup();
    let first = manifest("first");
    issue(&db, 7, &first, None).unwrap();
    let (rev, stored) = state::snapshot(&db, PROJECT).unwrap();
    let status = stored.unwrap();
    assert_eq!(status.revision, rev);
    assert_eq!(status.active.as_ref(), Some(&first));
    assert_eq!(status.current.as_ref().unwrap().generation, "first");
    let row = server.releases.borrow()[0].clone();
    let mut other = first.clone();
    other.release = "other".into();
    let mut mapping: SnowflakeRoute = serde_json::from_str(&row[3]).unwrap();
    mapping.generation = "other".into();
    for (column, bad) in [
        (2, serde_json::to_string(&db.scope).unwrap()),
        (1, serde_json::to_string(&other).unwrap()),
        (3, serde_json::to_string(&mapping).unwrap()),
    ] {
        server.releases.borrow_mut()[0][column] = bad;
        assert!(state::snapshot(&db, PROJECT).is_err());
        server.releases.borrow_mut()[0] = row.clone();
    }
    server.releases.borrow_mut().push(row);
    assert!(state::snapshot(&db, PROJECT).is_err());
    server.releases.borrow_mut().clear();
    assert!(state::snapshot(&db, PROJECT).is_err());
}
