use super::super::fixture::{Reply, Server, PROJECT};
use super::*;
use std::rc::Rc;

fn slot(n: u8) -> Generation {
    Generation {
        generation: format!("r{n}"),
        writer_schema: format!("DATA_{n}"),
        reader_schema: format!("READ_{n}"),
        runs_schema: (n != 1).then(|| format!("RUNS_{n}")),
    }
}

fn setup() -> (Rc<Server>, Db) {
    let server = Rc::new(Server::default());
    let db = server.db(AccessScope {
        connection: "fixture".into(),
        role: "WRITER".into(),
        policy: "sales".into(),
    });
    (server, db)
}

#[test]
fn a_named_slot_is_exclusive_even_after_a_crash_or_abandonment() {
    let (_, mut db) = setup();
    db.registry.database = "A.RAW".into();
    let slot = |i: u64| Generation {
        generation: format!("{i:032x}"),
        writer_schema: "B.MODELS".into(),
        reader_schema: db.schema.clone(),
        runs_schema: Some(format!("B.MODELS.{i:032x}")),
    };
    let (a, b, c) = (slot(1), slot(2), slot(3));
    let mut slots = Slots::default();
    assert!(slots.reserve(&db, &a).is_err());
    db.trusted = true;
    slots.reserve(&db, &a).unwrap();
    let route = slots.promote(&db, &a.generation, &a.generation).unwrap();
    assert!(route.named_tables);
    assert!(slots.promote(&db, &a.generation, &"d".repeat(32)).is_err());
    slots.reserve(&db, &b).unwrap();
    let mut recovered: Slots =
        serde_json::from_str(&serde_json::to_string(&slots).unwrap()).unwrap();
    recovered.abandon(&b).unwrap();
    assert!(recovered.reserve(&db, &b).is_err());
    assert_eq!(recovered.current, Some(a.clone()));
    let mut invalid = c.clone();
    invalid.runs_schema = a.runs_schema.clone();
    assert!(recovered.reserve(&db, &invalid).is_err());
    recovered.reserve(&db, &c).unwrap();
    let next = recovered
        .promote(&db, &c.generation, &c.generation)
        .unwrap();
    assert_eq!(next.predecessors, [a.generation]);
    assert_ne!(route.generation, next.generation);
}

#[test]
fn abandoning_a_candidate_burns_its_names_but_does_not_move_current() {
    let (_server, db) = setup();
    let mut slots = Slots::default();
    let first = slot(1);
    let next = slot(2);
    slots.reserve(&db, &first).unwrap();
    assert_eq!(slots.primary(), Some(&first));
    assert_eq!(slots.current, None);
    assert!(slots.promote(&db, "r1", "other").is_err());
    let route = slots.promote(&db, "r1", "r1").unwrap();
    assert_eq!(slots.promote(&db, "r1", "report").unwrap(), route);
    slots.reserve(&db, &next).unwrap();
    assert_eq!(slots.primary(), Some(&first));
    assert_eq!(slots.find("r2"), Some(&next));
    assert!(slots.reserve(&db, &next).is_err());
    assert!(slots.abandon(&first).is_err());
    slots.abandon(&next).unwrap();
    assert_eq!(slots.find("r2"), None);
    assert!(slots.reserve(&db, &next).is_err());
    let third = slot(3);
    for reused in [
        Generation {
            generation: next.generation.clone(),
            ..third.clone()
        },
        Generation {
            reader_schema: first.writer_schema.clone(),
            ..third.clone()
        },
        Generation {
            writer_schema: next.reader_schema.clone(),
            ..third.clone()
        },
        Generation {
            reader_schema: next.runs_schema.clone().unwrap(),
            ..third.clone()
        },
        Generation {
            runs_schema: None,
            ..third.clone()
        },
        Generation {
            runs_schema: Some("CONTROL".into()),
            ..third.clone()
        },
        Generation {
            runs_schema: Some("DB.R".into()),
            ..third.clone()
        },
        Generation {
            writer_schema: "raw".into(),
            ..third.clone()
        },
    ] {
        assert!(slots.reserve(&db, &reused).is_err(), "{reused:?}");
    }
    slots.reserve(&db, &third).unwrap();
    let route = slots.promote(&db, "r3", "r3").unwrap();
    assert_eq!(route.predecessors, ["r1"]);
    assert_eq!(slots.used, [first, next, third.clone()]);
    assert_eq!(slots.primary(), Some(&third));
    assert!(slots.find("r1").is_none());
    assert!(slots.find("r2").is_none());
    assert!(slots.promote(&db, "r1", "r1").is_err());
    assert!(third.owns(
        &db,
        &Address {
            database: "DB.DATA_3".into(),
            table: "Sales".into()
        }
    ));
    assert!(!third.owns(
        &db,
        &Address {
            database: "OTHER.DATA_3".into(),
            table: "Sales".into()
        }
    ));
}

#[test]
fn losing_a_reservation_response_never_reissues_the_slot() {
    let (server, db) = setup();
    let first = slot(1);
    server.reply.set(Reply::CommitLost);
    assert!(change(&db, PROJECT, 0, "prepared", &first, Some(&[])).is_err());
    let prepared = server.state().unwrap();
    assert_eq!(prepared.slots.primary(), Some(&first));
    assert_eq!(prepared.generation.as_deref(), Some("r1"));
    assert_eq!(prepared.journal, "prepared");
    server.reply.set(Reply::Commit);
    assert!(change(&db, PROJECT, 0, "duplicate", &first, Some(&[])).is_err());
    assert!(change(&db, PROJECT, 1, "duplicate", &first, Some(&[])).is_err());
    assert!(change(&db, PROJECT, 1, "wrong", &slot(2), None).is_err());
    change(&db, PROJECT, 1, "cancelled", &first, None).unwrap();
    assert!(change(&db, PROJECT, 2, "recycle", &first, Some(&[])).is_err());
    let retired = server.state().unwrap();
    assert!(retired.slots.primary().is_none());
    assert!(retired.generation.is_none());
    assert_eq!(retired.slots.used, [first]);
    assert_eq!(server.blocks.borrow().len(), 2);
}
