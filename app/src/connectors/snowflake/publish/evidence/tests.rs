use super::super::fixture::{ordered, row, Server, PROJECT};
use super::*;
use crate::connectors::snowflake::{db::Rows, publish::Input, Address};
use std::rc::Rc;

fn scope() -> AccessScope {
    AccessScope {
        connection: "test".into(),
        role: "WRITER".into(),
        policy: "sales".into(),
    }
}

fn db(answers: Rows) -> Db {
    let mut state = state::State::default();
    for table in ["Sales", "Empty"] {
        let address = Address {
            database: "raw".into(),
            table: table.into(),
        };
        state.inputs.insert(
            address.scan(),
            Input {
                generation: fingerprint(&address),
                address,
                contract: "first".into(),
                plan_id: "a".repeat(64),
                target: "dwh.Sales".into(),
                bootstrap: false,
            },
        );
    }
    let owner = state::owner(&Db::mock(scope(), Box::new(|_| unreachable!())), PROJECT);
    state.revision = 7;
    Db::mock(
        scope(),
        Box::new(move |sql| {
            if sql.starts_with("SELECT OWNER_ID, BODY FROM _TQ_SERVER") {
                return Ok(vec![row(&[
                    &owner,
                    &serde_json::to_string(&state).unwrap(),
                ])]);
            }
            assert!(
                sql.contains("FROM \"raw\".\"BATCHES\" WHERE SOURCE IN ('raw.Empty','raw.Sales')")
                    || sql.contains("FROM _TQ_CHECKS WHERE OWNER_ID="),
                "{sql}"
            );
            Ok(answers.clone())
        }),
    )
}

#[test]
fn the_cut_includes_empty_inputs_and_validates_contiguity() {
    let good = vec![row(&["raw.Sales", "1", "7", "7", "0"])];
    assert_eq!(
        bounds(&db(good.clone()), PROJECT, 7).unwrap(),
        BTreeMap::from([("raw.Sales".into(), 7), ("raw.Empty".into(), 0)])
    );
    assert!(bounds(&db(good), PROJECT, 6).is_err());
    for bad in [
        ["raw.Sales", "1", "7", "6", "0"],
        ["raw.Sales", "1", "7", "7", "1"],
        ["unknown", "1", "7", "7", "0"],
        ["raw.Sales", "2", "7", "7", "0"],
    ] {
        assert!(bounds(&db(vec![row(&bad)]), PROJECT, 7).is_err());
    }
}

#[test]
fn a_check_and_its_journal_are_one_guarded_write() {
    let server = Rc::new(Server::default());
    let connection = server.db(scope());
    server.set_state(&state::State::default());
    write(&connection, PROJECT, 0, "next", "run'1", "check's body").unwrap();
    let blocks = server.blocks.take();
    assert_eq!(blocks.len(), 1);
    ordered(
        &blocks[0],
        &[
            "SELECT COUNT(*)=0 FROM _TQ_CHECKS WHERE OWNER_ID=",
            "RUN_ID='run''1'",
            "INSERT INTO _TQ_CHECKS",
            "'check''s body'",
            "SELECT COUNT(*)=1 AND MAX(BODY)=",
            "UPDATE _TQ_SERVER SET BODY=",
            "COMMIT;",
        ],
    );
    assert_eq!(server.state().unwrap().journal, "next");
    assert_eq!(
        record(&db(vec![row(&["ok"])]), PROJECT, "run'1")
            .unwrap()
            .as_deref(),
        Some("ok")
    );
    assert!(record(&db(vec![row(&["ok"]), row(&["ok"])]), PROJECT, "r").is_err());
}
