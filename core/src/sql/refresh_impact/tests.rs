use super::*;
use crate::sql::{
    relation::{print_for, with_interning, Dialect, From, Select},
    Sql,
};
use rusqlite::Connection;

fn field(name: &str) -> Column {
    (
        name.into(),
        CellId::digest(name.as_bytes()),
        PhysicalType::Int,
    )
}

fn sides() -> [RelationRef; 2] {
    ["before", "after"].map(|name| RelationRef::Table(name.into()))
}

fn keys(db: &Connection, ctes: &Ctes, relation: &Candidates) -> Vec<Vec<Option<i64>>> {
    let count = relation.keys.len();
    let mut read = Select::new(
        relation
            .keys
            .iter()
            .map(|name| Sql::column("candidate", name, PhysicalType::Int, true).aliased(name))
            .collect(),
    );
    read.from = Some(From::aliased(relation.relation.clone(), "candidate"));
    let query = read.query();
    let sql = print_for(ctes, &query, Dialect::Sqlite).unwrap();
    print_for(ctes, &query, Dialect::Snowflake).unwrap();
    let mut result = db
        .prepare(&sql)
        .unwrap_or_else(|e| panic!("{e}\n{sql}"))
        .query_map([], |row| {
            (0..count)
                .map(|i| row.get::<_, Option<i64>>(i))
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    result.sort();
    result
}

fn ints(db: &Connection, ctes: &Ctes, relation: &Candidates) -> Vec<i64> {
    keys(db, ctes, relation)
        .iter()
        .map(|row| row[0].unwrap())
        .collect()
}

#[test]
fn revisions_known_ids_and_current_rows_have_independent_key_deltas() {
    with_interning(|| {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE before(id INTEGER, rev INTEGER, version INTEGER, amount INTEGER);
             CREATE TABLE after(id INTEGER, rev INTEGER, version INTEGER, amount INTEGER);
             INSERT INTO before VALUES
                (1,1,1,10),(1,3,1,20),(2,2,NULL,NULL),(3,3,2,40),(4,1,1,10),(5,1,1,55);
             INSERT INTO after SELECT * FROM before;
             INSERT INTO after VALUES
                (1,2,2,99),(2,3,1,30),(3,4,1,40),(4,2,1,10),(5,2,NULL,NULL),(6,1,NULL,NULL);",
        )
        .unwrap();
        for side in ["before", "after"] {
            db.execute_batch(&format!(
                "CREATE VIEW known_{side} AS SELECT id FROM {side} GROUP BY id;
                 CREATE VIEW current_{side} AS SELECT h.id,h.version,h.amount FROM {side} h
                    WHERE h.rev=(SELECT MAX(t.rev) FROM {side} t WHERE t.id=h.id)
                    AND h.version IS NOT NULL;
                 CREATE VIEW window_{side} AS SELECT id,rev,LAG(amount) OVER
                    (PARTITION BY id ORDER BY rev) AS previous FROM {side};"
            ))
            .unwrap();
        }
        let mut ctes = Vec::new();
        let id = Key(vec![field("id")]);
        let state = Key(vec![field("id"), field("rev")]);
        let delta = |ctes: &mut Ctes, prefix: &str, key: &Key, slot: Option<&str>| {
            let sides =
                ["before", "after"].map(|side| RelationRef::Table(format!("{prefix}{side}")));
            let mut columns = key.0.clone();
            let value = slot.map(field);
            columns.extend(value.clone());
            let pair = Pair::marked(ctes, sides, &columns, vec![]);
            pair.delta(ctes, key, key, None, value.as_ref())
        };
        let pairs = delta(&mut ctes, "", &state, None);
        let known = delta(&mut ctes, "known_", &id, None);
        let current = delta(&mut ctes, "current_", &id, None);
        let version = delta(&mut ctes, "current_", &id, Some("version"));
        let amount = delta(&mut ctes, "current_", &id, Some("amount"));
        let lag = delta(&mut ctes, "window_", &state, Some("previous"));
        assert_eq!(
            keys(&db, &ctes, &pairs),
            [[1, 2], [2, 3], [3, 4], [4, 2], [5, 2], [6, 1]].map(|pair| pair.map(Some).to_vec())
        );
        assert_eq!(ints(&db, &ctes, &known), [6]);
        assert_eq!(ints(&db, &ctes, &current), [2, 5]);
        assert_eq!(ints(&db, &ctes, &version), [2, 3, 5]);
        assert_eq!(ints(&db, &ctes, &amount), [2, 5]);
        assert!(keys(&db, &ctes, &lag).contains(&vec![Some(1), Some(3)]));
        // Re-observing identical states adds no facts or write candidates.
        db.execute_batch("DELETE FROM before; INSERT INTO before SELECT * FROM after;")
            .unwrap();
        for set in [&pairs, &known, &current, &version, &amount, &lag] {
            assert!(keys(&db, &ctes, set).is_empty());
        }
    })
}

#[test]
fn unchanged_nullable_values_still_need_visible_or_unavailable_when_inputs() {
    with_interning(|| {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE before(id, buyer, discount, version);
             CREATE TABLE after(id, buyer, discount, version);
             INSERT INTO before VALUES (1,7,NULL,1),(2,8,NULL,2),(3,9,NULL,1),(4,NULL,NULL,1);
             INSERT INTO after VALUES (1,7,NULL,2),(2,8,NULL,3),(3,9,NULL,1),(4,NULL,NULL,2);",
        )
        .unwrap();
        let mut ctes = Vec::new();
        let id = Key(vec![field("id")]);
        let buyer = Key(vec![field("buyer")]);
        let measure = field("discount");
        let version = field("version");
        let group = Some((&buyer, true));
        let fields = [
            field("id"),
            field("buyer"),
            measure.clone(),
            version.clone(),
        ];
        let visible = Pair::marked(&mut ctes, sides(), &fields, vec![version]);
        let hidden = Pair::Complete(sides());
        let unrelated = Pair::marked(&mut ctes, sides(), &fields, Vec::new());
        for (pair, facts, groups) in [
            (visible, vec![1, 2, 4], vec![7, 8]),
            (hidden, vec![1, 2, 3, 4], vec![7, 8, 9]),
            (unrelated, vec![], vec![]),
        ] {
            let rows = pair.delta(&mut ctes, &id, &id, None, Some(&measure));
            let sums = pair.delta(&mut ctes, &id, &buyer, group, Some(&measure));
            assert_eq!(ints(&db, &ctes, &rows), facts);
            assert_eq!(ints(&db, &ctes, &sums), groups);
        }
    })
}

#[test]
fn a_numeric_class_change_affects_the_measure_but_not_the_population() {
    with_interning(|| {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE before(id, buyer, amount);
             CREATE TABLE after(id, buyer, amount);
             INSERT INTO before VALUES (1,7,1),(2,8,2.0);
             INSERT INTO after VALUES (1,7,1.0),(2,8,2.0);",
        )
        .unwrap();
        let mut ctes = Vec::new();
        let mut amount = field("amount");
        amount.2 = PhysicalType::Decimal;
        let pair = Pair::marked(
            &mut ctes,
            sides(),
            &[field("id"), field("buyer"), amount.clone()],
            Vec::new(),
        );
        let id = Key(vec![field("id")]);
        let buyer = Key(vec![field("buyer")]);
        let group = Some((&buyer, true));
        let counts = pair.delta(&mut ctes, &id, &buyer, group, None);
        let sums = pair.delta(&mut ctes, &id, &buyer, group, Some(&amount));
        let amounts = pair.delta(&mut ctes, &id, &id, None, Some(&amount));
        assert!(ints(&db, &ctes, &counts).is_empty());
        assert_eq!(ints(&db, &ctes, &sums), [7]);
        assert_eq!(ints(&db, &ctes, &amounts), [1]);
    })
}

#[test]
fn old_and_new_contributions_are_independent_of_observation_cancellation() {
    with_interning(|| {
        // These are the old and new Paid contributions, after journal
        // restriction and filtering. Deal 18 is intentionally absent.
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "
            CREATE TABLE before(id INTEGER, buyer INTEGER, amount INTEGER);
            CREATE TABLE after(id INTEGER, buyer INTEGER, amount INTEGER);
            INSERT INTO before VALUES (19,8,50),(20,9,60),(22,11,20),(23,11,40);
            INSERT INTO after VALUES (17,7,100),(20,9,70),(22,11,30),(23,11,30),(24,12,NULL);
        ",
        )
        .unwrap();
        let mut ctes = Vec::new();
        let pair = Pair::marked(
            &mut ctes,
            sides(),
            &[field("id"), field("buyer"), field("amount")],
            Vec::new(),
        );
        let id = Key(vec![field("id")]);
        let buyer = Key(vec![field("buyer")]);
        let target = Key(vec![field("buyer_id")]);
        let image = pair.delta(&mut ctes, &id, &target, Some((&buyer, true)), None);
        let sum = pair.delta(
            &mut ctes,
            &id,
            &target,
            Some((&buyer, true)),
            Some(&field("amount")),
        );
        assert_eq!(ints(&db, &ctes, &image), [7, 8, 12]);
        assert_eq!(ints(&db, &ctes, &sum), [7, 8, 9, 11, 12]);
        db.execute_batch(
            "
            DELETE FROM before; INSERT INTO before SELECT * FROM after;
            UPDATE after SET buyer=9 WHERE id=17;
        ",
        )
        .unwrap();
        assert_eq!(ints(&db, &ctes, &image), [7, 9]);
        assert_eq!(ints(&db, &ctes, &sum), [7, 9]);
        db.execute_batch(
            "UPDATE before SET buyer=9 WHERE id=17; UPDATE after SET amount=1 WHERE id=24;",
        )
        .unwrap();
        assert!(ints(&db, &ctes, &image).is_empty());
        assert_eq!(ints(&db, &ctes, &sum), [12]);
    })
}

#[test]
fn tuple_with_a_null_role_is_a_key_but_a_missing_scalar_is_not() {
    with_interning(|| {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "
            CREATE TABLE before(id INTEGER, x INTEGER, y INTEGER);
            CREATE TABLE after(id INTEGER, x INTEGER, y INTEGER);
            INSERT INTO before VALUES (1,NULL,5),(2,NULL,NULL),(3,7,5);
            INSERT INTO after VALUES (1,3,5),(2,NULL,NULL),(4,NULL,NULL);
        ",
        )
        .unwrap();
        let mut ctes = Vec::new();
        let pair = Pair::marked(
            &mut ctes,
            sides(),
            &[field("id"), field("x"), field("y")],
            Vec::new(),
        );
        let id = Key(vec![field("id")]);
        let scalar = Key(vec![field("x")]);
        let tuple = Key(vec![field("x"), field("y")]);
        let key = pair.delta(&mut ctes, &id, &scalar, Some((&scalar, true)), None);
        let roles = pair.delta(&mut ctes, &id, &tuple, Some((&tuple, false)), None);
        assert_eq!(ints(&db, &ctes, &key), [3, 7]);
        assert_eq!(
            keys(&db, &ctes, &roles),
            [
                vec![None, None],
                vec![None, Some(5)],
                vec![Some(3), Some(5)],
                vec![Some(7), Some(5)],
            ]
        );
    })
}

#[test]
fn a_reference_uses_preimages_on_both_pins_and_preserves_no_duplicates() {
    with_interning(|| {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "
            CREATE TABLE before(id INTEGER, buyer INTEGER);
            CREATE TABLE after(id INTEGER, buyer INTEGER);
            CREATE TABLE changed_users(user_id INTEGER);
            INSERT INTO before VALUES (1,7),(2,8),(3,7),(4,NULL);
            INSERT INTO after VALUES (1,8),(2,7),(3,7),(4,NULL);
            INSERT INTO changed_users VALUES (7);
        ",
        )
        .unwrap();
        let mut ctes = Vec::new();
        let id = Key(vec![field("id")]);
        let buyer = Key(vec![field("buyer")]);
        let changed = Candidates {
            relation: RelationRef::Table("changed_users".into()),
            keys: vec!["user_id".to_owned()],
        };
        let preimages = sides().map(|side| id.preimage(&side, &buyer, &changed));
        let result = id.union(&mut ctes, preimages.into());
        assert_eq!(ints(&db, &ctes, &result), [1, 2, 3]);
    })
}

#[test]
fn resolved_paid_image_and_all_six_aggregates_share_the_right_key_sets() -> Result<()> {
    use crate::storage::cell_operation::{Argument, Datum, Method, TableKey};
    use refresh_reads::tests::{model, reads};
    model(|store, domain, fields| {
        let mut local = LocalCells::new();
        let mut evaluator = crate::semantic_plan::evaluation::Evaluator::new(&store.sdk_types())?;
        let mut add = |operation, inputs: &[CellId]| -> Result<CellId> {
            let formula = CellFormula {
                operation,
                inputs: inputs.iter().copied().map(CellInput::Cell).collect(),
            };
            let (id, cell) = store.temporary_cell(&mut evaluator, &mut local, formula)?;
            assert!(
                !matches!(cell.result.value, Value::Error(_)),
                "{:?}",
                cell.result.value
            );
            Ok(id)
        };
        let is_paid = add(
            Operation::Call {
                method: Method::Eq,
                arguments: vec![Argument::Scalar(Datum::String("paid".into()))],
            },
            &[fields["STATUS"]],
        )?;
        let paid = add(
            Operation::Call {
                method: Method::Filter,
                arguments: vec![Argument::Input(1)],
            },
            &[domain, is_paid],
        )?;
        let by = add(
            Operation::Member(Default::default()),
            &[paid, fields["BUYER"]],
        )?;
        let value = add(
            Operation::Member(Default::default()),
            &[paid, fields["AMOUNT"]],
        )?;
        let image = add(Operation::Image, &[by])?;
        let key = add(Operation::PreparedProjection(vec![]), &[image])?;
        let mut columns = vec![("BUYER_ID".into(), key, PhysicalType::Int)];
        for (name, method) in [
            ("DEALS", Method::Count),
            ("TOTAL", Method::Sum),
            ("COUNT", Method::Count),
            ("MIN", Method::Min),
            ("MAX", Method::Max),
            ("AVG", Method::Avg),
            ("UNIQ", Method::Uniq),
        ] {
            let input = if name == "DEALS" { paid } else { value };
            let measure = add(
                Operation::Call {
                    method,
                    arguments: vec![Argument::Table(
                        [(TableKey::Name("by".into()), Argument::Input(1))].into(),
                    )],
                },
                &[input, by],
            )?;
            let published = add(Operation::Formula { unique: false }, &[image, measure])?;
            let selected = add(Operation::Member(Default::default()), &[image, published])?;
            let kind = if matches!(method, Method::Count | Method::Uniq) {
                PhysicalType::Int
            } else {
                PhysicalType::Decimal
            };
            columns.push((name.to_owned(), selected, kind));
        }
        let mut old = reads();
        let mut new = reads();
        old.pin("main.SOURCE", "main.before")?;
        new.pin("main.SOURCE", "main.after")?;
        let changes = BTreeMap::from([(
            "main.SOURCE".to_owned(),
            Candidates {
                relation: RelationRef::Table("main.changed".into()),
                keys: vec!["ID".to_owned()],
            },
        )]);
        let mut ctes = Vec::new();
        let impact = plan(
            store,
            &local,
            &image,
            &columns,
            &["BUYER_ID".into()],
            &old,
            &new,
            &BTreeSet::new(),
            &changes,
            &BTreeSet::new(),
            &mut ctes,
        )?;
        let mut scans = BTreeSet::new();
        for (_, query) in &ctes {
            query.visit_tables(&mut |name| {
                scans.insert(name.to_owned());
            });
            query.visit_selects(&mut |select| {
                assert!(
                    !select.projection.iter().any(Sql::contains_group_aggregate),
                    "A candidate calculation must not already compute the measure: {:?}",
                    impact.reasons
                );
            });
        }
        assert_eq!(
            scans,
            BTreeSet::from([
                "main.before".into(),
                "main.after".into(),
                "main.changed".into()
            ]),
            "{:?}",
            impact.reasons
        );

        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "
            CREATE TABLE before(id INTEGER, buyer INTEGER, amount NUMERIC, status TEXT);
            CREATE TABLE after(id INTEGER, buyer INTEGER, amount NUMERIC, status TEXT);
            CREATE TABLE changed(id INTEGER);
            INSERT INTO changed VALUES (17),(19),(20),(21),(22),(23),(24);
            INSERT INTO before VALUES
                (17,7,100,'pending'),(18,7,40,'paid'),(19,8,50,'paid'),(20,9,60,'paid'),
                (21,10,5,'cancelled'),(22,11,20,'paid'),(23,11,40,'paid');
            INSERT INTO after VALUES
                (17,7,100,'paid'),(18,7,40,'paid'),(19,8,50,'refunded'),(20,9,70,'paid'),
                (21,10,9,'cancelled'),(22,11,30,'paid'),(23,11,30,'paid'),(24,12,5,'paid');
        ",
        )
        .unwrap();
        assert_eq!(ints(&db, &ctes, &impact.domain), [7, 8, 12]);
        assert_eq!(ints(&db, &ctes, &impact.slots["DEALS"]), [7, 8, 12]);
        for name in ["TOTAL", "COUNT", "MIN", "MAX", "AVG", "UNIQ"] {
            assert_eq!(
                ints(&db, &ctes, &impact.slots[name]),
                [7, 8, 9, 11, 12],
                "{name}"
            );
        }
        Ok(())
    })
}

#[test]
fn explicit_key_can_swap_two_persistent_facts_while_the_key_set_stays_the_same() -> Result<()> {
    use refresh_reads::tests::{model, reads};
    model(|store, root, fields| {
        let mut old = reads();
        let mut new = reads();
        old.pin("main.SOURCE", "main.before")?;
        new.pin("main.SOURCE", "main.after")?;
        let changes = BTreeMap::from([(
            "main.SOURCE".to_owned(),
            Candidates {
                relation: RelationRef::Table("main.changed".into()),
                keys: vec!["ID".into()],
            },
        )]);
        // BUYER is unique at each endpoint in this fixture and is the
        // explicit target key CODE, distinct from the persistent source ID.
        let columns = [
            ("CODE".to_string(), fields["BUYER"], PhysicalType::Int),
            ("ID".to_string(), fields["ID"], PhysicalType::Int),
            // This new slot has no formula on the old side. Planning an
            // impact for it instead of leaving it to the writer must fail.
            (
                "ADDED".to_string(),
                CellId::digest(b"new slot"),
                PhysicalType::Int,
            ),
        ];
        let mut ctes = Vec::new();
        let impact = plan(
            store,
            &LocalCells::new(),
            &root,
            &columns,
            &["CODE".into()],
            &old,
            &new,
            &BTreeSet::new(),
            &changes,
            &BTreeSet::from(["ADDED".into()]),
            &mut ctes,
        )?;
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "
            CREATE TABLE before(id INTEGER, buyer INTEGER, amount NUMERIC, status TEXT);
            CREATE TABLE after(id INTEGER, buyer INTEGER, amount NUMERIC, status TEXT);
            CREATE TABLE changed(id INTEGER);
            INSERT INTO changed VALUES (1),(2);
            INSERT INTO before VALUES (1,7,10,'paid'),(2,8,20,'paid');
            INSERT INTO after VALUES (1,8,10,'paid'),(2,7,20,'paid');
        ",
        )
        .unwrap();
        assert!(ints(&db, &ctes, &impact.domain).is_empty());
        assert_eq!(ints(&db, &ctes, &impact.slots["ID"]), [7, 8]);
        assert!(impact.reasons.iter().any(|r| r.contains("common-key slot")));
        assert!(impact.reasons.iter().any(|r| r.contains("ADDED: backfill")));
        Ok(())
    })
}

#[test]
fn shared_address_does_not_hide_an_alias_behind_an_unrelated_journal() -> Result<()> {
    use refresh_reads::tests::model;
    model(|store, root, fields| {
        // main.RESULT has two distinct publications. Even with a separate
        // key journal for SOURCE the actual read may come from either one.
        let mut old = RefreshReads {
            target: "main.CHILD".into(),
            ..Default::default()
        };
        let mut new = old.clone();
        old.pin("main.RESULT", "main.old_alias")?;
        new.pin("main.RESULT", "main.new_alias")?;
        old.pin("main.SOURCE", "main.old_other")?;
        new.pin("main.SOURCE", "main.new_other")?;
        let changes = BTreeMap::from([(
            "main.SOURCE".to_owned(),
            Candidates {
                relation: RelationRef::Table("main.changed".into()),
                keys: vec!["ID".into()],
            },
        )]);
        let columns = [
            ("ID".to_string(), fields["ID"], PhysicalType::Int),
            ("BUYER".to_string(), fields["BUYER"], PhysicalType::Int),
        ];
        let mut ctes = Vec::new();
        let impact = plan(
            store,
            &LocalCells::new(),
            &root,
            &columns,
            &["ID".into()],
            &old,
            &new,
            &BTreeSet::new(),
            &changes,
            &BTreeSet::new(),
            &mut ctes,
        )?;
        assert!(
            impact
                .reasons
                .iter()
                .any(|reason| reason.contains("ambiguous journal mapping")),
            "{:?}",
            impact.reasons
        );
        for (_, query) in &ctes {
            query.visit_tables(&mut |name| assert_ne!(name, "main.changed"));
        }
        Ok(())
    })
}

#[test]
fn identical_relation_names_do_not_certify_an_unchanged_input() -> Result<()> {
    use refresh_reads::tests::{model, reads};
    model(|store, root, fields| {
        let mut old = reads();
        old.pin("main.SOURCE", "main.snapshot")?;
        let new = old.clone();
        let columns = [("ID".to_string(), fields["ID"], PhysicalType::Int)];
        let candidate = |old: &RefreshReads| {
            plan(
                store,
                &LocalCells::new(),
                &root,
                &columns,
                &["ID".into()],
                old,
                &new,
                &BTreeSet::new(),
                &Changes::new(),
                &BTreeSet::new(),
                &mut Vec::new(),
            )
        };
        assert!(
            matches!(candidate(&old),Err(crate::CoreError::UnavailableReference(message))
            if message.contains("unchanged interval"))
        );
        old.unchanged.insert("main.SOURCE".into());
        candidate(&old)?;
        Ok(())
    })
}
