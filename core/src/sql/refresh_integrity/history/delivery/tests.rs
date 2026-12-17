use super::*;
use crate::semantic_plan::identity::{BuiltinKind, NominalDeclKey};
use rusqlite::Connection;

fn archive(name: &str, staged: bool) -> Archive {
    let address = Address {
        database: "main".into(),
        table: name.into(),
    };
    let id = CellId::fixture(name);
    let slots =
        ["ID", "R", "V", "LINK", "LINK_R", "A", "B"].map(|column| (column.to_owned(), P::Int));
    Archive {
        domain: Domain {
            cell: id,
            family: NominalDeclKey {
                namespace: "test".into(),
                name: name.into(),
            },
            kind: Kind::History,
            id: Type::builtin(BuiltinKind::Number),
            revision: Type::builtin(BuiltinKind::Number),
            fields: Default::default(),
            branches: Default::default(),
            variants: Default::default(),
            state_key: None,
            declaration: id,
        },
        rows: RelationRef::Table(if staged {
            Dialect::Sqlite.stage(Stage::Before(&address))
        } else {
            physical(&address)
        }),
        address,
        columns: BTreeMap::from([
            (vec!["version".into()], slots[2].clone()),
            (vec!["alt".into(), "a".into()], slots[5].clone()),
            (vec!["alt".into(), "b".into()], slots[6].clone()),
        ]),
        slots: slots.to_vec(),
        projections: Default::default(),
    }
}

fn database() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE OTHER(ID,R,V,LINK,LINK_R,A,B);
         CREATE TEMP TABLE _tq_delivery_50000(ID,R,V,LINK,LINK_R,A,B);
         CREATE TEMP TABLE _tq_changed_main_H(ID,R,V,LINK,LINK_R,A,B);
         CREATE TEMP TABLE _tq_before_main_H(ID,R,V,LINK,LINK_R,A,B);
         CREATE INDEX versions ON OTHER(ID,R);
         CREATE INDEX refs ON OTHER(LINK,LINK_R);
         CREATE INDEX temp.prefix ON _tq_before_main_H(ID,R);
         CREATE INDEX temp.alt ON _tq_before_main_H(A,B,V);",
    )
    .unwrap();
    db
}

fn violations(db: &Connection, sql: &str) -> i64 {
    db.query_row(&format!("SELECT COUNT(*) FROM ({sql})"), [], |r| r.get(0))
        .unwrap_or_else(|e| panic!("{e}\n{sql}"))
}

fn indexed(db: &Connection, sql: &str, index: &str) {
    let rows = db
        .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
        .unwrap()
        .query_map([], |row| row.get::<_, String>(3))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert!(
        rows.iter()
            .any(|row| row.contains("SEARCH") && row.contains(index)),
        "{rows:?}\n{sql}"
    );
}

#[test]
fn only_touched_inverse_values_are_grouped_including_null_tuple_components() {
    let db = database();
    db.execute_batch(
        "INSERT INTO _tq_before_main_H(ID,R,V,A,B) VALUES
            (1,1,1,10,NULL),(2,1,1,10,NULL),(3,1,2,NULL,NULL),(4,1,1,NULL,NULL);
         INSERT INTO _tq_changed_main_H(ID,R,V,A,B) VALUES (4,1,1,NULL,NULL);",
    )
    .unwrap();
    let query = relation::with_interning(|| {
        let archive = archive("H", true);
        let mut lookups = BTreeSet::new();
        let mut probes = BTreeSet::new();
        let job = inverse(
            Dialect::Sqlite,
            &archive,
            1,
            "alt",
            &mut HistoryScope::Delivery {
                batch: 50000,
                lookups: &mut lookups,
                probes: &mut probes,
            },
        )
        .unwrap();
        assert_eq!(
            probes,
            BTreeSet::from([crate::refresh::HistoryProbe {
                address: archive.address.clone(),
                columns: vec!["A".into(), "B".into()],
                local_fields: vec!["A".into(), "B".into()],
                changed: true,
                null_safe: true,
                version: Some(1),
            }])
        );
        assert_eq!(
            lookups,
            BTreeSet::from([(archive.address, vec!["A".into(), "B".into()])])
        );
        job.sql
    });
    // The duplicate under a different key is outside this delivery.
    assert_eq!(violations(&db, &query), 0);
    indexed(&db, &query, "alt");
    db.execute_batch("INSERT INTO _tq_before_main_H(ID,R,V,A,B) VALUES (5,1,1,NULL,NULL);")
        .unwrap();
    assert_eq!(violations(&db, &query), 1);
}

fn references(outgoing: bool, incoming: bool, kind: Kind) -> String {
    relation::with_interning(|| {
        let staged = archive("H", true);
        let other = archive("OTHER", false);
        let (source, target) = (
            if outgoing { &staged } else { &other },
            if incoming { &staged } else { &other },
        );
        let n = if matches!(kind, Kind::History | Kind::Branch(_)) {
            2
        } else {
            1
        };
        let mut ctes = Vec::new();
        let refs = References {
            archive: source,
            target,
            target_key: &target.slots[..n],
            probe: &source.slots[3..3 + n],
            state: &source.slots[..2],
            kind,
        };
        let mut probes = BTreeSet::new();
        refs.probes(&staged.address, &mut probes);
        let mut expected = BTreeSet::new();
        let key = || ["ID", "R"][..n].iter().map(|v| v.to_string()).collect();
        let link = || {
            ["LINK", "LINK_R"][..n]
                .iter()
                .map(|v| v.to_string())
                .collect()
        };
        let mut add = |table: &Archive, columns, local_fields, changed| {
            expected.insert(crate::refresh::HistoryProbe {
                address: table.address.clone(),
                columns,
                local_fields,
                changed,
                null_safe: false,
                version: None,
            });
        };
        if outgoing {
            add(target, key(), link(), false);
        }
        if !outgoing || incoming && kind == Kind::Current {
            add(source, link(), key(), true);
            add(target, key(), key(), true);
        }
        assert_eq!(probes, expected);
        let (source, rows) = refs.restrict(&mut ctes, Dialect::Sqlite, &staged.address, 50000);
        let image = reference_keys(
            &mut ctes,
            rows,
            refs.target_key,
            kind,
            &target.slots[1],
            &target.slots[2],
        );
        ctes.push(("image".into(), image));
        let bad = unresolved(source, refs.state, refs.probe, kind);
        relation::print_for(&ctes, &bad, Dialect::Sqlite).unwrap()
    })
}

#[test]
fn repeats_still_probe_exact_revisions_including_deleted_on_the_pinned_target() {
    let db = database();
    db.execute_batch(
        "INSERT INTO OTHER(ID,R,V) VALUES (7,1,1),(7,4,NULL),(8,2,1);
         INSERT INTO _tq_delivery_50000(ID,R,V,LINK,LINK_R)
            VALUES (5,1,1,7,4),(5,1,1,7,4),(5,2,1,8,2);
         INSERT INTO _tq_before_main_H(ID,R,V,LINK,LINK_R) VALUES (5,3,1,99,1);",
    )
    .unwrap();
    for (kind, expected) in [
        (Kind::History, 0),
        (Kind::Identity, 0),
        (Kind::Branch(None), 1),
        (Kind::Current, 2),
    ] {
        let query = references(true, false, kind);
        assert_eq!(violations(&db, &query), expected);
        indexed(&db, &query, "versions");
    }
    db.execute_batch("UPDATE _tq_delivery_50000 SET LINK_R=3 WHERE LINK=8")
        .unwrap();
    assert_eq!(violations(&db, &references(true, false, Kind::History)), 1);
}

#[test]
fn inbound_and_self_links_recheck_only_touched_ids_with_all_their_revisions() {
    let db = database();
    db.execute_batch(
        "INSERT INTO OTHER(ID,R,V,LINK) VALUES (1,1,1,7),(2,1,1,99);
         INSERT INTO _tq_before_main_H(ID,R,V,LINK) VALUES
            (7,1,NULL,NULL),(7,4,1,NULL),(8,1,1,7),(9,2,1,99);
         INSERT INTO _tq_changed_main_H(ID,R,V) VALUES (7,1,NULL);",
    )
    .unwrap();
    for self_link in [false, true] {
        let query = references(self_link, true, Kind::Current);
        assert_eq!(violations(&db, &query), 0);
        indexed(&db, &query, "prefix");
        if !self_link {
            indexed(&db, &query, "refs");
        }
    }
    db.execute_batch(
        "INSERT INTO _tq_before_main_H(ID,R,V) VALUES (7,6,NULL);
         INSERT INTO _tq_changed_main_H(ID,R,V) VALUES (7,6,NULL);
         INSERT INTO _tq_delivery_50000(ID,R,V,LINK) VALUES (10,1,1,42);",
    )
    .unwrap();
    assert_eq!(violations(&db, &references(false, true, Kind::Current)), 1);
    assert_eq!(violations(&db, &references(true, true, Kind::Current)), 2);
}
