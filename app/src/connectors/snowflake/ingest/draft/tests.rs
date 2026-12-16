//! Execute the exact relational SELECTs locally. The fixture uses no
//! Snowflake-specific carriers; transport tests cover the scripting block.
use super::*;
use rusqlite::Connection;

const COLUMNS: &str = r#""id","revision","G","B","V","A","B_copy""#;
const N: u64 = 10_000;

fn definition() -> Definition {
    let (plan, _) = inputs::tests::publication();
    let mut d = plan.definition;
    d.input = Some(Address {
        database: "raw".into(),
        table: "S".into(),
    });
    d.key = vec!["id".into(), "revision".into()];
    d.slots = ["id", "revision", "G", "B", "V", "A", "B_copy"]
        .into_iter()
        .map(|name| Slot {
            name: name.into(),
            formula: if name == "B_copy" { "B" } else { name }.into(),
            ty: if name == "G" { "text" } else { "int" }.into(),
            nullable: matches!(name, "V" | "A"),
        })
        .collect();
    d.history = Some(HistoryContract {
        identity: "family".into(),
        key: vec!["id".into()],
        revision: "revision".into(),
        version: "V".into(),
        generation: "G".into(),
        batch_id: "B".into(),
        branches: [(0, Default::default()), (1, [("A".into(), false)].into())].into(),
        branch_formulas: Default::default(),
    });
    d
}

fn schema(version: u64, value: &str) -> HistorySchema {
    let mut columns = BTreeMap::from([("id".to_owned(), "id".to_owned())]);
    if version != 0 {
        columns.insert("A".into(), value.into());
    }
    HistorySchema {
        version,
        address: Address {
            database: "raw".into(),
            table: if version == 0 { "Deleted" } else { "T" }.into(),
        },
        layout: Default::default(),
        columns,
    }
}

fn batch(kind: BatchKind) -> HistoryBatch {
    HistoryBatch {
        batch_id: N,
        kind,
        breaking: false,
        published_at: 100,
        published_at_nanos: 0,
        parts: vec![],
    }
}

fn fixture() -> (Definition, Connection) {
    let d = definition();
    let db = Db::mock(
        inputs::tests::publication().1.scope,
        Box::new(|_| panic!("no remote SQL")),
    );
    let formats = [
        (1, schema(1, "old_A")),
        (2, schema(1, "new_A")),
        (3, schema(0, "")),
    ]
    .into();
    let query = prior_sql(&db, &d, &formats, 1, N, "current", Scope::History).unwrap();
    let tail = prior_sql(&db, &d, &formats, 1, N, "current", Scope::Pending).unwrap();
    // Batch 1 was already consumed. 2 and 3 use the same carrier with two
    // mappings; 4 is a tombstone. 99 and 10000 are not in this prefix.
    let sql = Connection::open_in_memory().unwrap();
    sql.execute_batch(&format!(
        "ATTACH ':memory:' AS DWH;
         ATTACH ':memory:' AS raw;
         CREATE TABLE DWH.Sales({COLUMNS});
         INSERT INTO DWH.Sales VALUES
          (1,2,'current',1,1,10,1),(2,9,'current',1,NULL,NULL,1),(3,4,'earlier',40,1,3,40);
         CREATE TABLE raw.BATCHES(SOURCE,BATCH_ID,VERSION,SCHEMA_VERSION);
         INSERT INTO raw.BATCHES VALUES
          ('raw.S',1,1,1),('raw.S',2,1,1),('raw.S',3,1,2),('raw.S',4,0,3),
          ('raw.Other',99,1,2),('raw.S',10000,1,2);
         CREATE TABLE raw.Deleted(id,revision,_batch_id);
         INSERT INTO raw.Deleted VALUES (1,7,4),(8,12,4),(50,1,3);
         CREATE TABLE raw.T(id,revision,_batch_id,old_A,new_A);
         INSERT INTO raw.T VALUES
          (88,8,1,0,0),(1,2,2,10,-1),(1,6,2,11,-1),(1,6,2,11,-1),
          (1,5,3,-2,9),(1,6,3,-2,11),(3,4,3,-2,3),(2,8,3,-2,8),
          (1,99,99,-2,17),(90,1,10000,-2,0);
         CREATE TEMP VIEW prior AS {query};
         CREATE TEMP VIEW pending AS {tail};
         CREATE TEMP TABLE {}(id,revision);
         INSERT INTO {} VALUES (1,2),(1,5),(1,6),(1,6),(3,4),(1,7),(1,99),(1,500);",
        quote(&Stage::Delivery(N).name()),
        quote(&Stage::Delivery(N).name())
    ))
    .unwrap();
    (d, sql)
}

fn records(sql: &Connection, d: &Definition, relation: &str) -> Vec<String> {
    let select = first_pairs(d, d.history.as_ref().unwrap(), "current", relation, true).unwrap();
    let mut statement = sql.prepare(&format!("SELECT printf('%d/%d %s:%d %d=%d %d',id,revision,G,B,V,A,B_copy) FROM ({select}) ORDER BY id,revision")).unwrap();
    statement
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[test]
fn accepted_rows_retain_migrated_copies_when_the_raw_mapping_has_changed() {
    let (mut d, sql) = fixture();
    d.slots.push(Slot {
        name: "A_copy".into(),
        formula: "A".into(),
        ty: "int".into(),
        nullable: true,
    });
    let h = d.history.as_mut().unwrap();
    h.branches
        .get_mut(&1)
        .unwrap()
        .insert("A_copy".into(), false);
    // The closed target completed its copy migration. The old format
    // supplied only A, whereas a second observation in batch 5 has both.
    sql.execute_batch(
        "ALTER TABLE DWH.Sales ADD COLUMN A_copy;
         UPDATE DWH.Sales SET A_copy=A;
         INSERT INTO raw.BATCHES VALUES ('raw.S',5,1,4);
         INSERT INTO raw.T VALUES (1,2,5,10,10);",
    )
    .unwrap();
    let mut format = schema(1, "old_A");
    format.columns.insert("A_copy".into(), "new_A".into());
    let db = Db::mock(
        inputs::tests::publication().1.scope,
        Box::new(|_| panic!("no remote SQL")),
    );
    let formats = [(4, format)].into();
    let prior = prior_sql(&db, &d, &formats, 4, N, "current", Scope::History).unwrap();
    sql.execute_batch(&format!("CREATE TEMP VIEW migrated AS {prior}"))
        .unwrap();
    let matched = old_rows(&batch(BatchKind::Delta), "migrated");
    let rows = first_pairs(&d, d.history.as_ref().unwrap(), "current", &matched, true).unwrap();
    let actual: (i64, i64, i64, i64) = sql
        .query_row(
            &format!(
                "SELECT COUNT(*),MIN(A),MIN(A_copy),MIN(B) FROM ({rows}) WHERE id=1 AND revision=2"
            ),
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(actual, (1, 10, 10, 1));
    let tail = prior_sql(&db, &d, &formats, 4, N, "current", Scope::Pending).unwrap();
    let probes = [probe(&d, &["id"], &["id"], false)].into();
    let hits = pending_rows(&d, d.input.as_ref().unwrap(), N, &tail, &probes).unwrap();
    sql.execute_batch(&format!("CREATE TEMP VIEW hits AS {hits}"))
        .unwrap();
    assert!(records(&sql, &d, "hits").is_empty());
}

#[test]
fn delta_looks_up_exact_pairs_even_behind_a_tombstone_and_preserves_the_first_evidence() {
    let (d, sql) = fixture();
    let rows = old_rows(&batch(BatchKind::Delta), "prior");
    assert_eq!(
        records(&sql, &d, &rows),
        [
            "1/2 current:1 1=10 1",
            "1/5 current:3 1=9 3",
            "1/6 current:2 1=11 2",
            "1/7 current:4 0=0 4",
            "3/4 earlier:40 1=3 40",
        ]
    );
    // Do not collapse different values of the same historical pair into
    // arbitrary first values that would hide a conflict from the planner.
    sql.execute("INSERT INTO raw.T VALUES (1,6,3,0,777)", [])
        .unwrap();
    assert!(records(&sql, &d, &rows).contains(&"1/6 current:3 1=777 3".to_owned()));
}

#[test]
fn snapshot_includes_maximum_revision_for_every_known_id_including_omitted_and_deleted() {
    let (d, sql) = fixture();
    let rows = old_rows(&batch(BatchKind::Snapshot), "prior");
    assert_eq!(
        records(&sql, &d, &rows),
        [
            "1/7 current:4 0=0 4",
            "2/9 current:1 0=0 1",
            "3/4 earlier:40 1=3 40",
            "8/12 current:4 0=0 4",
        ]
    );
    // The full history contains no second fact for an identical redelivery.
    assert_eq!(records(&sql, &d, "prior").len(), 8);
}

fn probe(d: &Definition, columns: &[&str], local: &[&str], changed: bool) -> HistoryProbe {
    HistoryProbe {
        address: d.address.clone(),
        columns: columns.iter().map(|s| s.to_string()).collect(),
        local_fields: local.iter().map(|s| s.to_string()).collect(),
        changed,
        null_safe: false,
        version: None,
    }
}

#[test]
fn references_limit_the_fold_to_matching_pairs_referrers_and_every_target_revision() {
    let (d, sql) = fixture();
    let delivery = quote(&Stage::Delivery(N).name());
    let changed = quote(&Stage::Changed(&d.address).name());
    sql.execute_batch(&format!(
        "WITH RECURSIVE seq(n) AS (SELECT 10 UNION ALL SELECT n+1 FROM seq WHERE n<1000)
         INSERT INTO raw.BATCHES SELECT 'raw.S',n,1,1 FROM seq;
         INSERT INTO raw.T SELECT 1000+BATCH_ID,7,BATCH_ID,77,0 FROM raw.BATCHES
                          WHERE SOURCE='raw.S' AND BATCH_ID BETWEEN 10 AND 1000;
         ALTER TABLE {delivery} ADD COLUMN X;
         ALTER TABLE {delivery} ADD COLUMN Y;
         UPDATE {delivery} SET X=1,Y=revision WHERE revision IN (5,6);
         UPDATE {delivery} SET X=999,Y=2 WHERE revision=2;
         CREATE TEMP TABLE {changed}(id);
         INSERT INTO {changed} VALUES(2),(3),(11);"
    ))
    .unwrap();
    let mut external = probe(&d, &["id"], &["X"], false);
    external.address.table = "Other".into();
    let mut probes = BTreeSet::from([external]);
    let rows = probe_rows(&d, &d.address, N, "prior", &probes).unwrap();
    assert!(records(&sql, &d, &rows).is_empty());
    probes.extend([
        probe(&d, &["id", "revision"], &["X", "Y"], false),
        probe(&d, &["A"], &["id"], true),
        probe(&d, &["id"], &["id"], true),
    ]);
    let rows = probe_rows(&d, &d.address, N, "prior", &probes).unwrap();
    assert_eq!(
        records(&sql, &d, &rows),
        [
            "1/5 current:3 1=9 3",
            "1/6 current:2 1=11 2",
            "2/8 current:3 1=8 3",
            "2/9 current:1 0=0 1",
            "3/4 earlier:40 1=3 40",
        ]
    );
}

#[test]
fn inverse_probe_matches_null_roles_on_the_same_branch_and_rejects_partial_tuples() {
    let (d, sql) = fixture();
    let changed = quote(&Stage::Changed(&d.address).name());
    sql.execute_batch(&format!(
        "INSERT INTO DWH.Sales VALUES (4,6,'current',1,1,NULL,1),(5,8,'current',1,1,NULL,1);
         CREATE TEMP TABLE {changed}(revision,V,A);
         INSERT INTO {changed} VALUES(6,1,11),(8,1,NULL),(9,1,NULL),(2,2,10);"
    ))
    .unwrap();
    let fields = ["A", "revision"];
    let mut inverse = probe(&d, &fields, &fields, true);
    inverse.null_safe = true;
    inverse.version = Some(1);
    let rows = probe_rows(&d, &d.address, N, "prior", &[inverse.clone()].into()).unwrap();
    assert_eq!(
        records(&sql, &d, &rows),
        ["1/6 current:2 1=11 2", "5/8 current:1 1=0 1"]
    );
    inverse.local_fields.pop();
    assert!(probe_rows(&d, &d.address, N, "prior", &[inverse].into()).is_err());
}

#[test]
fn current_reference_sees_intermediate_tombstone_but_never_managed_or_unpublished_rows() {
    let (d, sql) = fixture();
    sql.execute_batch(
        "INSERT INTO raw.BATCHES VALUES ('raw.S',5,1,2);
                      INSERT INTO raw.T VALUES (1,9,5,0,50);",
    )
    .unwrap();
    let local = Address {
        database: "DWH".into(),
        table: "Other".into(),
    };
    let changed = quote(&Stage::Changed(&local).name());
    sql.execute_batch(&format!(
        "CREATE TEMP TABLE {changed}(id); INSERT INTO {changed} VALUES(8);"
    ))
    .unwrap();
    let probes = [
        probe(&d, &["id"], &["id"], false),
        probe(&d, &["A"], &["id"], true),
    ]
    .into();
    let hits = pending_rows(&d, &local, N, "SELECT * FROM pending", &probes).unwrap();
    sql.execute_batch(&format!("CREATE TEMP VIEW hits AS {hits}"))
        .unwrap();
    // Both 1/2 and 3/4 are exact repeats, the latter from an older
    // generation. Include the late referring 2/8, behind a managed 2/9.
    assert_eq!(
        records(&sql, &d, "hits"),
        [
            "1/5 current:3 1=9 3",
            "1/6 current:2 1=11 2",
            "1/7 current:4 0=0 4",
            "1/9 current:5 1=50 5",
            "2/8 current:3 1=8 3",
        ]
    );
    sql.execute("INSERT INTO raw.T VALUES(3,4,3,0,44)", [])
        .unwrap();
    assert!(records(&sql, &d, "hits").contains(&"3/4 current:3 1=44 3".to_owned()));
}
