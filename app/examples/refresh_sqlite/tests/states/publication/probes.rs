//! Exercise the SQL actually bound by the SQLite executor. Filtering after
//! materializing an entire union would return the same tiny result.
use super::super::super::super::publication::{lookups, stage};
use super::*;
use rusqlite::StatementStatus;

fn run(db: &Connection, sql: &str, params: &[&dyn rusqlite::ToSql], key: &str) -> Result<()> {
    let details = db
        .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))?
        .query_map(params, |row| row.get::<_, String>(3))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let indexed = |name: &str, key: &str| {
        assert!(
            details
                .iter()
                .any(|line| line.contains(&format!("SEARCH {name} USING")) && line.contains(key)),
            "{details:?}\n{sql}"
        );
    };
    indexed("r", key);
    if !params.is_empty() {
        indexed("k", "source=? AND id=? AND revision=?");
    }
    let mut statement = db.prepare(sql)?;
    statement.execute(params)?;
    // Scanning a whole source partition of the composite pair index
    // need not increment SQLite's full table scan counter.
    let steps = statement.get_status(StatementStatus::VmStep);
    assert!(steps < 3000, "{steps} steps: {details:?}\n{sql}");
    Ok(())
}

#[test]
fn processed_formats_do_not_need_the_new_inverse_copy() -> Result<()> {
    use super::super::super::super::publication::frontier::Frontier;
    let (f, plan) = fixture()?;
    f.execute(bound(&f, plan.clone())?)?;
    let mut db = connection()?;
    db.execute(
        "ATTACH ? AS raw",
        [f.0.raw.as_ref().unwrap().to_str().unwrap()],
    )?;
    db.execute("ATTACH ? AS dwh", [f.0.path.to_str().unwrap()])?;
    let tx = db.transaction()?;
    let request = publish::PublishRequest {
        source: "raw.EVENTS".into(),
        generation: "initial".into(),
        batch_id: 2,
        kind: BatchKind::Delta,
        breaking: false,
        parts: vec![publish::RequestedPart {
            version: 1,
            schema_version: 5,
            expected_rows: 1,
        }],
    };
    let frontier = Frontier::load(&tx, &f.0, &request, &plan.definition, 1, "installed")?;
    let mut d = plan.definition;
    let previous = d.slots.iter().find(|s| s.name == "V").unwrap().clone();
    d.slots.push(Slot {
        name: "A_COPY".into(),
        ..previous
    });
    let h = d.history.as_mut().unwrap();
    h.branches
        .get_mut(&1)
        .unwrap()
        .insert("A_COPY".into(), false);
    h.branch_formulas
        .get_mut(&1)
        .unwrap()
        .insert("A_COPY".into(), "value".into());
    // The managed copy has already been migrated. The previous supplier
    // format has no such column and cannot be used for a pending row.
    assert!(frontier.check_tail(&d, 0).is_err());
    frontier.check_tail(&d, 1)?;
    tx.execute_batch(&format!(
        "ALTER TABLE dwh.T ADD COLUMN A_COPY INTEGER;
         UPDATE dwh.T SET A_COPY=V;
         CREATE TEMP TABLE _tq_changed_dwh_T({});
         INSERT INTO temp._tq_changed_dwh_T(id,revision,VER,A_COPY) VALUES(11,2,1,42);",
        slots(&d, quote)
    ))?;
    let probes = BTreeSet::from([HistoryProbe {
        address: d.address.clone(),
        columns: vec!["A_COPY".into()],
        local_fields: vec!["A_COPY".into()],
        changed: true,
        null_safe: true,
        version: Some(1),
    }]);
    stage::before(&tx, &d, 2, &probes, &d, &frontier, 1)?;
    let copies = tx.query_row(
        "SELECT COUNT(*) FROM temp._tq_before_dwh_T WHERE A_COPY=42",
        [],
        |row| row.get::<_, usize>(0),
    )?;
    assert_eq!(copies, 2);
    Ok(())
}

#[test]
fn raw_and_managed_probes_follow_whole_local_keys_over_a_long_tail() -> Result<()> {
    let (f, mut plan) = fixture()?;
    let mut db = connection()?;
    db.execute(
        "ATTACH ? AS raw",
        [f.0.raw.as_ref().unwrap().to_str().unwrap()],
    )?;
    db.execute_batch("ATTACH ':memory:' AS dwh")?;
    discovery::states::discover(
        &db,
        &f.0.registry,
        &plan.definition,
        discovery::Window {
            after: 0,
            through: 1,
            recheck: false,
        },
    )?;
    let tx = db.transaction()?;
    plan.definition.slots.extend([
        slot("W"),
        Slot {
            name: "ID_COPY".into(),
            ..plan.definition.slots[0].clone()
        },
    ]);
    let d = &plan.definition;
    let format = HistorySchema {
        version: 1,
        address: address("raw", "SAMPLES"),
        layout: ["_batch_id", "id", "revision", "X", "Y", "UNUSED"]
            .into_iter()
            .map(|name| {
                (
                    name.into(),
                    SchemaColumn {
                        ty: "INTEGER".into(),
                        nullable: matches!(name, "X" | "Y"),
                    },
                )
            })
            .collect(),
        columns: BTreeMap::from([
            ("id".into(), "id".into()),
            ("V".into(), "X".into()),
            ("W".into(), "Y".into()),
        ]),
    };
    let digest = discovery::states::row_digest(&format);
    tx.execute_batch(&format!(
       "CREATE TABLE raw.SAMPLES(_batch_id INTEGER, id INTEGER, revision INTEGER, X INTEGER, Y INTEGER, UNUSED INTEGER);
        CREATE TABLE raw._tq_pairs(source TEXT,id ANY,revision ANY,schema_version INTEGER,
            batch_id INTEGER,digest BLOB,PRIMARY KEY(source,id,revision)) STRICT, WITHOUT ROWID;
        WITH RECURSIVE n(i) AS (SELECT 2 UNION ALL SELECT i+1 FROM n WHERE i<5000)
        INSERT INTO raw.SAMPLES SELECT i,i+42,1,1,i,0 FROM n;
        INSERT INTO raw.SAMPLES VALUES(5001,6001,1,NULL,NULL,0),(5002,6002,1,NULL,1,0),
            (3000,3042,1,1,3000,42);
        INSERT INTO raw._tq_pairs SELECT 'raw.EVENTS',id,revision,4,_batch_id,min({digest})
            FROM raw.SAMPLES r GROUP BY id,revision;
        INSERT INTO raw.SAMPLES VALUES(5003,3042,1,1,3000,0);
        CREATE TABLE dwh._tq_server_generation(singleton,installation);
        INSERT INTO dwh._tq_server_generation VALUES(1,'installed');
        CREATE TABLE dwh.T(id INTEGER,V INTEGER,revision INTEGER,FIRST_ID INTEGER,GEN TEXT,VER INTEGER,W INTEGER,ID_COPY INTEGER);
        INSERT INTO dwh.T SELECT DISTINCT id+10000,X,revision,1,'g',1,Y,id+10000 FROM raw.SAMPLES WHERE _batch_id<5003;
        INSERT INTO dwh.T VALUES(17000,NULL,1,1,'g',2,NULL,17000);
        CREATE TEMP TABLE _tq_delivery_5004(V,W);
        INSERT INTO temp._tq_delivery_5004 VALUES(3042,1),(3042,1),(99,NULL);
        CREATE TEMP TABLE _tq_changed_dwh_T(id,revision,V,W,VER);
        INSERT INTO temp._tq_changed_dwh_T VALUES(1,3000,1,3000,1),(3000,1,NULL,NULL,1),
            (77,1,NULL,1,1),(78,1,1,1999,2);
        CREATE TEMP TABLE _tq_before_dwh_T({},PRIMARY KEY(id,revision)) WITHOUT ROWID;",
        slots(d,quote)
    ))?;
    let key = |a: &str, b: &str| vec![a.to_owned(), b.to_owned()];
    let keys = vec![
        key("V", "W"),
        key("ID_COPY", "revision"),
        vec!["id".into()],
        vec!["W".into()],
    ];
    // An arbitrary number of unpublished future rows may have exactly
    // the same lookup key. They are outside the verified upper bound.
    tx.execute_batch(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<5000)
        INSERT INTO raw.SAMPLES SELECT 5500,3042,i,1,3000,0 FROM n",
    )?;
    stage::indexes(&tx, d, std::iter::once(&format), &keys)?;
    lookups::record(
        &tx,
        &f.0,
        "installed",
        &plan,
        &BTreeMap::from([(d.address.clone(), keys)]),
    )?;
    lookups::prepare(&tx, &f.0, d)?;
    let args: &[&dyn rusqlite::ToSql] = &[&"g", &"raw.EVENTS", &4, &1, &5002];
    let probe = |columns, local_fields, changed, null_safe| HistoryProbe {
        address: d.address.clone(),
        columns,
        local_fields,
        changed,
        null_safe,
        version: null_safe.then_some(1),
    };
    let probes = [
        (
            probe(vec!["W".into()], vec!["id".into()], true, false),
            "Y=?",
            4,
        ),
        (
            probe(vec!["id".into()], vec!["V".into()], false, false),
            "id=?",
            2,
        ),
        (
            probe(key("ID_COPY", "revision"), key("V", "W"), false, false),
            "id=? AND revision=?",
            1,
        ),
        (
            probe(key("V", "W"), key("id", "revision"), true, false),
            "X=? AND Y=?",
            1,
        ),
        (
            probe(key("V", "W"), key("V", "W"), true, true),
            "X=? AND Y=?",
            3,
        ),
    ];
    for (p, index, count) in probes {
        let local = stage::wanted(&p, d, 5004)?;
        let sql = stage::raw_sql(d, &p, &format, &local)?.unwrap();
        run(&tx, &sql, args, index)?;
        let actual = || {
            tx.query_row("SELECT count(*) FROM temp._tq_before_dwh_T", [], |row| {
                row.get::<_, usize>(0)
            })
        };
        assert_eq!(actual()?, count, "{p:?}");
        if p.null_safe {
            let managed = stage::managed_sql(d, &p, &local)?;
            run(&tx, &managed, &[], "V=? AND W=?")?;
            assert_eq!(actual()?, count * 2);
            let mut other = format.clone();
            other.version = 2;
            assert!(stage::raw_sql(d, &p, &other, &local)?.is_none());
            tx.execute_batch(
                "DELETE FROM temp._tq_changed_dwh_T; DELETE FROM temp._tq_before_dwh_T",
            )?;
            run(&tx, &sql, args, index)?;
            assert_eq!(actual()?, 0);
        }
        tx.execute_batch("DELETE FROM temp._tq_before_dwh_T")?;
    }
    // A matched row with a different digest cannot disappear from the check.
    let p = probe(vec!["id".into()], vec!["V".into()], false, false);
    let sql = stage::raw_sql(d, &p, &format, &stage::wanted(&p, d, 5004)?)?.unwrap();
    tx.execute(
        "UPDATE raw.SAMPLES SET X=42 WHERE id=3042 AND _batch_id=3000",
        [],
    )?;
    assert!(matches!(
        tx.execute(&sql, args).unwrap_err().sqlite_error_code(),
        Some(rusqlite::ErrorCode::ConstraintViolation)
    ));
    // A forged selector with duplicate slots cannot supply DDL.
    let identity = fingerprint(&("installed", &f.0.scope, d));
    tx.execute(
        "INSERT INTO raw._tq_lookups VALUES(?)",
        [format!("{identity}:[0,0]")],
    )?;
    assert!(lookups::prepare(&tx, &f.0, d).is_err());
    Ok(())
}
