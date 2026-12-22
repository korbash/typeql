use super::*;
use crate::sql::relation::Dialect;
use rusqlite::Connection;

fn field(name: &str) -> Field {
    (name.into(), PhysicalType::Int)
}

fn table(name: &str, keys: &[Field]) -> Rows {
    Rows {
        source: RelationRef::Table(name.into()),
        keys: keys.to_vec(),
        value: None,
    }
}

fn count(db: &Connection, ctes: &Ctes, query: &Query) -> Result<usize> {
    relation::print_for(ctes, query, Dialect::Snowflake)?;
    let sql = relation::print_for(ctes, query, Dialect::Sqlite)?;
    let mut statement = db.prepare(&sql).unwrap_or_else(|e| panic!("{e}\n{sql}"));
    let n = statement
        .query_map([], |_| Ok(()))
        .unwrap()
        .map(|x| x.unwrap())
        .count();
    Ok(n)
}

#[test]
fn equal_and_conflicting_repeats_are_visible_before_maximum_selection() -> Result<()> {
    relation::with_interning(|| {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE deliveries(id,rev,version,amount,batch);
            INSERT INTO deliveries VALUES (1,9,NULL,NULL,1), (1,4,2,0,2), (1,4,2,0,3);
            CREATE TABLE accepted AS SELECT * FROM deliveries WHERE batch < 3;",
        )
        .unwrap();
        let fields = ["id", "rev", "version", "amount"].map(field);
        let batch = field("batch");
        let mut ctes = vec![];
        let raw = RelationRef::Table("deliveries".into());
        let expected = Rows {
            source: raw,
            keys: fields[..2].to_vec(),
            value: Some(batch.clone()),
        };
        let mut actual = table("accepted", &expected.keys);
        actual.value = Some(batch);
        let conflicts = repeated(&mut ctes, &expected);
        let duplicates = repeated(&mut ctes, &actual);
        let first = crosschecks::values(&mut ctes, &actual, &expected, None)?;
        let coverage = crosschecks::coverage(&mut ctes, &actual, &expected, false)?;
        assert_eq!(count(&db, &ctes, &conflicts)?, 1);
        db.execute_batch("DELETE FROM deliveries WHERE batch=3")
            .unwrap();
        for query in [&conflicts, &duplicates, &first, &coverage] {
            assert_eq!(count(&db, &ctes, query)?, 0);
        }
        db.execute_batch("UPDATE accepted SET batch=3 WHERE rev=4")
            .unwrap();
        assert_eq!(count(&db, &ctes, &first)?, 1);
        db.execute_batch("INSERT INTO accepted SELECT * FROM accepted WHERE rev=4")
            .unwrap();
        assert_eq!(count(&db, &ctes, &duplicates)?, 1);
        db.execute_batch("DELETE FROM accepted WHERE rev=4")
            .unwrap();
        assert_eq!(count(&db, &ctes, &coverage)?, 1);
        db.execute_batch("INSERT INTO deliveries VALUES (1,4,2,NULL,4), (1,9,1,NULL,4)")
            .unwrap();
        assert_eq!(count(&db, &ctes, &conflicts)?, 2);
        Ok(())
    })
}

#[test]
fn typed_keys_include_tombstones_but_latest_joins_before_live_filter() -> Result<()> {
    relation::with_interning(|| {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE accepted(shop,id,rev,version,amount);
            INSERT INTO accepted VALUES (1,2,9,NULL,NULL), (1,2,4,1,7),
                (2,1,8,2,0), (2,1,5,1,10);
            CREATE TABLE known(shop,id);
            INSERT INTO known VALUES (2,1);
            CREATE TABLE current_copy(shop,id,version,amount);
            INSERT INTO current_copy VALUES (2,1,2,NULL), (1,2,1,7);",
        )
        .unwrap();
        let keys = ["shop", "id"].map(field);
        let payload = ["version", "amount"].map(field);
        let mut ctes = vec![];
        let states = table("accepted", &keys);
        for (name, current) in [("known", false), ("current_copy", true)] {
            let mut observed = table(name, &keys);
            let mut expected = table(name, &keys);
            expected.source = image(
                &mut ctes,
                &states,
                &field("rev"),
                current.then_some((&payload[0], &payload)),
            );
            let bad = crosschecks::coverage(&mut ctes, &observed, &expected, false)?;
            assert_eq!(count(&db, &ctes, &bad)?, 1);
            if current {
                observed.value = Some(field("amount"));
                expected.value = Some(field("amount"));
                let bad = crosschecks::values(&mut ctes, &observed, &expected, None)?;
                assert_eq!(count(&db, &ctes, &bad)?, 1);
            }
        }
        Ok(())
    })
}

#[test]
fn empty_identity_image_emits_one_witness_only_for_observed_states() -> Result<()> {
    relation::with_interning(|| {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE states(revision,version,amount);
             CREATE TABLE snapshot(amount);",
        )
        .unwrap();
        let mut ctes = vec![];
        let states = table("states", &[]);
        let revision = field("revision");
        let version = field("version");
        let mut observed = table("snapshot", &[]);
        observed.source = stage(&mut ctes, select(&observed.source, vec![]).query());
        let known = Rows {
            source: image(&mut ctes, &states, &revision, None),
            keys: vec![],
            value: None,
        };
        let current = Rows {
            source: image(&mut ctes, &states, &revision, Some((&version, &[]))),
            keys: vec![],
            value: None,
        };
        let known_bad = crosschecks::coverage(&mut ctes, &observed, &known, false)?;
        let live_bad = crosschecks::coverage(&mut ctes, &observed, &current, false)?;
        // The Unit image itself: no row for an empty history, else exactly one.
        let image_rows = select(&known.source, vec![]).query();
        for (change, expected_known, expected_current, witnesses) in [
            ("", 0, 0, 0),
            ("INSERT INTO states VALUES (2,NULL,NULL),(1,1,7)", 1, 0, 1),
            ("INSERT INTO snapshot VALUES (7)", 0, 1, 1),
            ("INSERT INTO states VALUES (3,1,9)", 0, 0, 1),
            ("INSERT INTO snapshot VALUES (9)", 1, 1, 1),
        ] {
            db.execute_batch(change).unwrap();
            assert_eq!(count(&db, &ctes, &image_rows)?, witnesses, "{change}");
            assert_eq!(count(&db, &ctes, &known_bad)?, expected_known, "{change}");
            assert_eq!(count(&db, &ctes, &live_bad)?, expected_current, "{change}");
        }
        Ok(())
    })
}

#[test]
fn scoped_latest_selection_preserves_missing_and_repeated_current_rows() -> Result<()> {
    relation::with_interning(|| {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE old_states(id, rev, version);
            INSERT INTO old_states VALUES (1,1,1),(2,2,1),(3,2,1);
            CREATE TABLE old_live(id);
            INSERT INTO old_live VALUES (1),(2),(3);
            CREATE TABLE states AS SELECT * FROM old_states;
            INSERT INTO states VALUES (2,1,NULL),(1,3,NULL),(4,1,2);
            CREATE TABLE live AS SELECT * FROM old_live;
            INSERT INTO live VALUES (3);",
        )
        .unwrap();
        let keys = [field("id")];
        let states = table("states", &keys);
        let mut baseline: Option<Vec<(i64, i64, i64)>> = None;
        for previous in [
            BTreeMap::new(),
            BTreeMap::from([
                ("states".into(), "old_states".into()),
                ("live".into(), "old_live".into()),
            ]),
        ] {
            let mut ctes = vec![];
            let mut actual = table("live", &keys);
            actual.source = stage(
                &mut ctes,
                select(&actual.source, project(&keys, "h")).query(),
            );
            let mut expected = table("states", &keys);
            expected.source = image(
                &mut ctes,
                &states,
                &field("rev"),
                Some((&field("version"), &[])),
            );
            let scoped = !previous.is_empty();
            scope::comparison(
                &Arc::new(previous),
                &mut ctes,
                &mut actual,
                &mut expected,
                &[],
                false,
            )?;
            let bad = crosschecks::coverage(&mut ctes, &actual, &expected, false)?;
            let sql = relation::print_for(&ctes, &bad, Dialect::Sqlite)?;
            assert_eq!(sql.contains("old_live"), scoped);
            let mut rows = db
                .prepare(&sql)
                .unwrap()
                .query_map([], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                })
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            rows.sort();
            assert_eq!(rows, [(1, 1, 0), (3, 2, 1), (4, 0, 1)]);
            if let Some(full) = baseline {
                assert_eq!(rows, full);
            }
            baseline = Some(rows);
        }
        Ok(())
    })
}

#[test]
fn catalog_includes_empty_batches_and_exact_publication_instants() -> Result<()> {
    use typeql_protocol::refresh::{HistoryBatch, BATCHES_SUFFIX};
    relation::with_interning(|| {
        let db = Connection::open_in_memory().unwrap();
        let catalog = format!("archive{BATCHES_SUFFIX}");
        db.execute_batch(&format!(
            "CREATE TABLE {catalog}(generation,batch_id,published_at,breaking);
             INSERT INTO {catalog} VALUES ('G',1,'1970-01-01T00:00:01.000000001Z',0),
                ('G',2,'1970-01-01T00:00:02.000000001Z',1);"
        ))
        .unwrap();
        let batches = [1, 2].map(|id| HistoryBatch {
            batch_id: id,
            breaking: id == 2,
            published_at: id,
            published_at_nanos: 1,
            parts: vec![],
        });
        let mut ctes = vec![];
        let bad = catalog_mismatches(
            &mut ctes,
            "archive".into(),
            (&batches).iter().map(|b| ("G", b)),
        )?;
        assert_eq!(count(&db, &ctes, &bad)?, 0);
        let partial = catalog_mismatches(
            &mut ctes,
            "archive".into(),
            (&batches[..1]).iter().map(|b| ("G", b)),
        )?;
        assert_eq!(count(&db, &ctes, &partial)?, 1);
        for update in [
            "generation='Q'",
            "breaking=0",
            "published_at='1970-01-01T00:00:02.000000002Z'",
        ] {
            db.execute_batch(&format!(
                "SAVEPOINT check_entry; UPDATE {catalog} SET {update} WHERE batch_id=2;"
            ))
            .unwrap();
            assert_eq!(count(&db, &ctes, &bad)?, 2);
            db.execute_batch("ROLLBACK TO check_entry; RELEASE check_entry;")
                .unwrap();
        }
        db.execute_batch(&format!("DELETE FROM {catalog} WHERE batch_id=2;"))
            .unwrap();
        assert_eq!(count(&db, &ctes, &bad)?, 1);
        Ok(())
    })
}
