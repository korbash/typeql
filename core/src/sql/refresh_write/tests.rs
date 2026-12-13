use super::*;
use rusqlite::Connection;
use std::cell::RefCell;

fn columns(names: &[&str]) -> Vec<Column> {
    names
        .iter()
        .map(|name| (name.to_string(), CellId::fixture(name), PhysicalType::Int))
        .collect()
}

#[test]
fn stage_names_follow_the_sql_dialect_without_rewriting_identifiers() {
    let address = Address {
        database: "a_b".into(),
        table: "C".into(),
    };
    for stage in [
        Stage::Old,
        Stage::Before(&address),
        Stage::Changed(&address),
        Stage::Candidates(None),
        Stage::Candidates(Some("My.Slot")),
    ] {
        let name = stage.name();
        assert_eq!(Dialect::Snowflake.stage(stage), name);
        assert_eq!(Dialect::Sqlite.stage(stage), format!("temp.{name}"));
    }
}

/// Exercise the write stage independently of formula lowering. The test
/// supplies the current projection in a database view and restricts it by
/// the exact evaluation keys requested by the write stage.
fn run(db: &Connection, target: &Target<'_>, full: bool) -> Vec<Vec<String>> {
    let mut scopes = vec![Scope {
        keys: candidate_table(Dialect::Sqlite, None),
        columns: target.keys.clone(),
    }];
    for slot in target.slots() {
        let mut columns = target.keys.clone();
        columns.push(slot.clone());
        scopes.push(Scope {
            keys: candidate_table(Dialect::Sqlite, Some(&slot.0)),
            columns,
        });
    }
    run_scoped(db, target, full, &scopes)
}

fn run_scoped(
    db: &Connection,
    target: &Target<'_>,
    full: bool,
    scopes: &[Scope],
) -> Vec<Vec<String>> {
    relation::with_interning(|| {
        let requests = RefCell::new(Vec::new());
        let project = |slots: &[Column], candidates: Option<&Candidates>, ctes: &mut Ctes| {
            requests
                .borrow_mut()
                .push(slots.iter().map(|c| c.0.clone()).collect::<Vec<_>>());
            let mut rows = Select::new(
                slots
                    .iter()
                    .map(|(name, _, ty)| Sql::column("s", name, *ty, true).aliased(name))
                    .collect(),
            );
            rows.from = Some(From::aliased(
                RelationRef::Table("current_rows".into()),
                "s",
            ));
            if let Some(keys) = candidates {
                assert_eq!(keys.keys.len(), target.keys.len());
                rows.joins.push(JoinClause::Equal {
                    target: From::aliased(keys.relation.clone(), "eval"),
                    keys: target
                        .keys
                        .iter()
                        .map(|(name, _, ty)| JoinKey {
                            probe: Sql::column("s", name, *ty, true),
                            column: name.clone(),
                            null_safe: true,
                        })
                        .collect(),
                    inner: true,
                });
            }
            Ok(stage(ctes, rows.query()))
        };
        let mut ctes = Vec::new();
        let snow_scopes = scopes
            .iter()
            .enumerate()
            .map(|(index, scope)| {
                let slot = (index != 0).then(|| scope.columns[target.keys.len()].0.as_str());
                Scope {
                    keys: candidate_table(Dialect::Snowflake, slot),
                    columns: scope.columns.clone(),
                }
            })
            .collect::<Vec<_>>();
        let patch = target
            .patch(&mut ctes, Dialect::Snowflake, full, &snow_scopes, &project)
            .unwrap();
        let sql = relation::print_for(&ctes, &patch, Dialect::Snowflake).unwrap();
        assert!(
            sql.contains(r#""_tq_old""#) && !sql.contains(r#""temp"."#),
            "{sql}"
        );
        requests.borrow_mut().clear();
        let mut ctes = Vec::new();
        let patch = target
            .patch(&mut ctes, Dialect::Sqlite, full, scopes, project)
            .unwrap();
        let mut tables = BTreeSet::new();
        for query in ctes.iter().map(|(_, q)| q).chain([&patch]) {
            query.visit_tables(&mut |name| {
                tables.insert(name.to_owned());
            });
        }
        assert!(tables.contains("temp._tq_old"));
        assert!(tables.contains("current_rows"));
        assert_eq!(
            tables.contains("temp._tq_candidates"),
            !full && !target.keys.is_empty()
        );
        let sql = relation::print_for(&ctes, &patch, Dialect::Sqlite).unwrap();
        db.execute_batch(&format!("CREATE TEMP TABLE patch AS {sql}"))
            .unwrap_or_else(|e| panic!("{e}\n{sql}"));
        requests.into_inner()
    })
}

#[test]
fn shared_candidates_reuse_the_first_stage_and_project_each_scope_once() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "
        CREATE TEMP TABLE _tq_old(id,n,total,minimum);
        INSERT INTO _tq_old VALUES (1,1,7,7),(2,2,6,2);
        CREATE TABLE current_rows(id,n,total,minimum);
        INSERT INTO current_rows VALUES (1,2,9,2),(2,2,8,2),(3,1,NULL,NULL);
        CREATE TABLE membership(id);
        INSERT INTO membership VALUES (1),(3);
        CREATE TABLE amounts(id);
        INSERT INTO amounts VALUES (1),(2);
    ",
    )
    .unwrap();
    let cols = columns(&["id", "n", "total", "minimum"]);
    let target = Target::new(&cols, &["id".into()], BTreeSet::new()).unwrap();
    let mut jobs = Jobs::default();
    let scopes = relation::with_interning(|| {
        let domain = RelationRef::Table("membership".into());
        let amounts = RelationRef::Table("amounts".into());
        let slots = vec![
            (&cols[1], domain.clone()),
            (&cols[2], amounts.clone()),
            (&cols[3], amounts),
        ];
        jobs.candidates(&target, &[], Dialect::Sqlite, domain, slots)
            .unwrap()
    });
    assert_eq!(jobs.jobs.len(), 4);
    for job in &jobs.jobs {
        let JobRole::Candidates { slot } = &job.role else {
            panic!("expected candidate job")
        };
        let RelationRef::Table(output) = candidate_table(Dialect::Sqlite, slot.as_deref()) else {
            unreachable!()
        };
        db.execute_batch(&format!("CREATE TEMP TABLE {output} AS {}", job.sql))
            .unwrap();
        // A later consumer of the same keys cannot repeat the original scan.
        match slot.as_deref() {
            None => db.execute_batch("DROP TABLE membership").unwrap(),
            Some("total") => db.execute_batch("DROP TABLE amounts").unwrap(),
            _ => {}
        }
    }
    assert_eq!(
        run_scoped(&db, &target, false, &scopes),
        [vec!["id", "n"], vec!["id", "total", "minimum"]]
    );
    check(&db, "SELECT count(*) FROM patch", 3);
    check(
        &db,
        "SELECT count(*) FROM patch WHERE new_id=2 AND changed_total AND NOT changed_minimum
               AND NOT changed_n AND new_n=2 AND new_minimum=2 AND new_total=8",
        1,
    );
    check(
        &db,
        "SELECT count(*) FROM patch WHERE new_id=3 AND NOT was_present AND write_total
               AND write_minimum AND new_n=1 AND new_minimum IS NULL",
        1,
    );
}

fn check(db: &Connection, query: &str, expected: i64) {
    let value = db.query_row(query, [], |row| row.get::<_, i64>(0)).unwrap();
    assert_eq!(value, expected, "{query}");
}

#[test]
fn buyer_example_preserves_other_measures_and_elides_cancelled_changes() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "
        CREATE TEMP TABLE _tq_old(BUYER_ID,TOTAL,DEALS);
        INSERT INTO _tq_old VALUES (7,40,1),(8,50,1),(9,60,1),(11,60,2);
        CREATE TEMP TABLE _tq_candidates(BUYER_ID);
        INSERT INTO _tq_candidates VALUES (7),(8),(12);
        CREATE TEMP TABLE _tq_candidates_TOTAL(BUYER_ID);
        INSERT INTO _tq_candidates_TOTAL VALUES (7),(8),(9),(11),(12);
        CREATE TEMP TABLE _tq_candidates_DEALS(BUYER_ID);
        INSERT INTO _tq_candidates_DEALS VALUES (7),(8);
        CREATE TABLE paid(id,buyer_id,amount);
        INSERT INTO paid VALUES (17,7,100),(18,7,40),(20,9,70),(22,11,30),
                                (23,11,30),(24,12,NULL);
        CREATE VIEW current_rows AS SELECT buyer_id AS BUYER_ID, sum(amount) AS TOTAL,
             count(*) AS DEALS FROM paid GROUP BY buyer_id;
    ",
    )
    .unwrap();
    let cols = columns(&["BUYER_ID", "TOTAL", "DEALS"]);
    let target = Target::new(&cols, &["BUYER_ID".into()], BTreeSet::new()).unwrap();
    // Insert 12 must evaluate DEALS even when its data-only slot candidates
    // are empty for that key. Buyer 9 needs no count.
    assert_eq!(
        run(&db, &target, false),
        [
            vec!["BUYER_ID"],
            vec!["BUYER_ID", "TOTAL"],
            vec!["BUYER_ID", "DEALS"]
        ]
    );
    check(&db, "SELECT count(*) FROM patch", 4);
    check(
        &db,
        "SELECT count(*) FROM patch WHERE new_BUYER_ID=7 AND old_TOTAL=40
               AND new_TOTAL=140 AND old_DEALS=1 AND new_DEALS=2 AND changed_DEALS",
        1,
    );
    check(
        &db,
        "SELECT count(*) FROM patch WHERE old_BUYER_ID=8 AND was_present AND NOT is_present
               AND new_TOTAL IS NULL AND new_DEALS IS NULL AND changed_TOTAL AND NOT write_TOTAL",
        1,
    );
    check(
        &db,
        "SELECT count(*) FROM patch WHERE new_BUYER_ID=9 AND old_TOTAL=60 AND new_TOTAL=70
               AND new_DEALS=1 AND NOT changed_DEALS AND NOT write_DEALS AND changed_TOTAL",
        1,
    );
    check(
        &db,
        "SELECT count(*) FROM patch WHERE new_BUYER_ID=12 AND NOT was_present AND is_present
               AND new_TOTAL IS NULL AND new_DEALS=1 AND changed_TOTAL AND write_TOTAL",
        1,
    );
}

#[test]
fn a_numeric_key_is_matched_by_value_and_written_from_the_current_projection() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TEMP TABLE _tq_old(id, v);
         INSERT INTO _tq_old VALUES (1,5),(2.0,5);
         CREATE TEMP TABLE _tq_candidates(id);
         INSERT INTO _tq_candidates VALUES (1);
         CREATE TEMP TABLE _tq_candidates_v(id);
         INSERT INTO _tq_candidates_v VALUES (2);
         CREATE TABLE current_rows(id, v);
         INSERT INTO current_rows VALUES (1.0,5),(2.0,6);",
    )
    .unwrap();
    let mut cols = columns(&["id", "v"]);
    cols[0].2 = PhysicalType::Decimal;
    let target = Target::new(&cols, &["id".into()], BTreeSet::new()).unwrap();
    run(&db, &target, false);
    check(
        &db,
        "SELECT count(*) FROM patch WHERE was_present AND is_present",
        2,
    );
    check(
        &db,
        "SELECT count(*) FROM patch WHERE new_id=1 AND typeof(new_id)='real'
          AND changed_id AND NOT changed_v",
        1,
    );
    check(
        &db,
        "SELECT count(*) FROM patch WHERE new_id=2 AND typeof(new_id)='real'
          AND NOT changed_id AND changed_v",
        1,
    );
}

#[test]
fn missing_tuple_components_are_keys_and_fresh_null_overwrites_old_value() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "
        CREATE TEMP TABLE _tq_old(a,b,v);
        INSERT INTO _tq_old VALUES (NULL,NULL,3),(1,NULL,0),(2,NULL,NULL);
        CREATE TEMP TABLE _tq_candidates(a,b);
        INSERT INTO _tq_candidates VALUES (2,NULL);
        CREATE TEMP TABLE _tq_candidates_v(a,b);
        INSERT INTO _tq_candidates_v VALUES (NULL,NULL),(1,NULL);
        CREATE TABLE current_rows(a,b,v);
        INSERT INTO current_rows VALUES (NULL,NULL,NULL),(1,NULL,0);
    ",
    )
    .unwrap();
    let cols = columns(&["a", "b", "v"]);
    let target = Target::new(&cols, &["a".into(), "b".into()], BTreeSet::new()).unwrap();
    run(&db, &target, false);
    check(&db, "SELECT count(*) FROM patch", 2);
    check(
        &db,
        "SELECT count(*) FROM patch WHERE was_present AND is_present AND old_v=3
                    AND new_v IS NULL AND changed_v AND write_v AND NOT changed_a",
        1,
    );
    check(
        &db,
        "SELECT count(*) FROM patch WHERE old_a=2 AND was_present AND NOT is_present",
        1,
    );
}

#[test]
fn null_backfill_and_full_rewrite_are_physical_only() {
    for full in [false, true] {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "
            CREATE TEMP TABLE _tq_old(id,existing);
            INSERT INTO _tq_old VALUES (1,5),(2,NULL);
            CREATE TEMP TABLE _tq_candidates(id);
            CREATE TEMP TABLE _tq_candidates_existing(id);
            CREATE TEMP TABLE _tq_candidates_extra(id);
            INSERT INTO _tq_candidates_extra VALUES (1),(2);
            CREATE TABLE current_rows(id,existing,extra);
            INSERT INTO current_rows VALUES (1,5,5),(2,NULL,NULL);
        ",
        )
        .unwrap();
        let cols = columns(&["id", "existing", "extra"]);
        let target = Target::new(&cols, &["id".into()], BTreeSet::from(["extra".into()])).unwrap();
        run(&db, &target, full);
        check(
            &db,
            "SELECT count(*) FROM patch WHERE write_extra AND NOT changed_extra
                       AND NOT changed_existing AND NOT changed_id",
            2,
        );
        check(
            &db,
            "SELECT count(*) FROM patch WHERE write_existing",
            if full { 2 } else { 0 },
        );
        check(
            &db,
            "SELECT count(*) FROM patch WHERE new_extra IS NULL AND new_id=2",
            1,
        );
    }
}

#[test]
fn singleton_has_presence_even_when_all_values_are_null() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "
        CREATE TEMP TABLE _tq_old(v);
        CREATE TABLE current_rows(v);
        INSERT INTO current_rows VALUES (NULL);
    ",
    )
    .unwrap();
    let cols = columns(&["v"]);
    let target = Target::new(&cols, &[], BTreeSet::new()).unwrap();
    run(&db, &target, false);
    check(
        &db,
        "SELECT count(*) FROM patch WHERE NOT was_present AND is_present AND write_v",
        1,
    );
    db.execute_batch("DROP TABLE patch; INSERT INTO _tq_old VALUES (NULL);")
        .unwrap();
    run(&db, &target, false);
    check(&db, "SELECT count(*) FROM patch", 0);
    db.execute_batch("DROP TABLE patch;").unwrap();
    run(&db, &target, true);
    check(
        &db,
        "SELECT count(*) FROM patch WHERE write_v AND NOT changed_v",
        1,
    );
}
