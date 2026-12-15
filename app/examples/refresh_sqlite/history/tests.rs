use super::*;

fn batch(batch_id: u64, published_at: u64, nanos: u32) -> Batch {
    Batch {
        batch_id,
        kind: BatchKind::Delta,
        breaking: false,
        rows: 1,
        published_at,
        published_at_nanos: nanos,
        fingerprint: "rows".into(),
        schema_version: Some(1),
        format: Some("format".into()),
    }
}

fn definition(identity: &str) -> Definition {
    let slots = [
        ("NUM", "double", false),
        ("PART", "text", true),
        ("VER", "int", false),
        ("FIRST", "timestamp", false),
    ]
    .into_iter()
    .map(|(name, ty, nullable)| Slot {
        name: name.into(),
        formula: name.into(),
        ty: ty.into(),
        nullable,
    })
    .collect::<Vec<_>>();
    Definition {
        target: format!("shop.{identity}"),
        on_schema_change: SchemaPolicy::Compatible,
        refresh_semantics: Some(RefreshSemantics::V2),
        address: Address {
            database: "dwh".into(),
            table: identity.into(),
        },
        key: vec!["NUM".into(), "PART".into()],
        fixed_key_role: None,
        key_proof: None,
        single_row: None,
        domain: identity.into(),
        history: None,
        fact: Some(FactContract {
            key: vec!["NUM".into(), "PART".into()],
            fixed: None,
            version: "VER".into(),
            ingested_at: "FIRST".into(),
            identity: identity.into(),
            properties: slots
                .iter()
                .map(|s| (s.name.clone(), s.formula.clone()))
                .collect(),
            declarations: Default::default(),
        }),
        slots,
        contract: "contract".into(),
        catalogs: Default::default(),
        input: Some(Address {
            database: "raw".into(),
            table: "events".into(),
        }),
        mode: Mode::Ingest,
        every: None,
        max_lag: None,
    }
}

fn scope() -> AccessScope {
    AccessScope {
        connection: "test".into(),
        role: "writer".into(),
        policy: "all".into(),
    }
}

#[test]
fn utc_storage_orders_nanoseconds_without_truncating_the_registry() -> Result<()> {
    let at = |nanos| instant(&batch(1, 1, nanos));
    assert_eq!(at(0)?, "1970-01-01T00:00:01.000000000Z");
    assert_eq!(at(1)?, "1970-01-01T00:00:01.000000001Z");
    assert!(at(0)? < at(1)?);
    assert!(at(100_000_000)? < at(110_000_000)?);
    assert!(at(1_000_000_000).is_err());
    assert!(instant(&batch(1, 253_402_300_800, 0)).is_err());
    Ok(())
}

#[test]
fn first_update_survives_cancellation_and_matches_typed_keys() -> Result<()> {
    let mut db = connection()?;
    db.execute_batch(
        "ATTACH ':memory:' AS dwh;
         CREATE TABLE events(_batch_id,_seq,_op,NUM,PART,VER);
         INSERT INTO events VALUES
            (1,1,'update',1,NULL,1), (1,2,'delete',1,NULL,NULL),
            (1,3,'delete',2,NULL,NULL), (1,4,'update',9007199254740993,'',1),
            (2,1,'update',1.0,NULL,5), (2,2,'update',2,NULL,3),
            (2,3,'update',9007199254740992.0,'',1), (2,4,'update',1,'',9);",
    )?;
    let d = definition("Deal");
    let fact = d.fact.as_ref().unwrap();
    let address = ledger(&d, fact, &scope());
    create(&db, fact, &address, None)?;
    let operations = |db: &Connection, batch: &Batch| {
        let sql = format!("SELECT * FROM events WHERE _batch_id={}", batch.batch_id);
        stage(db, &d, fact, &address, batch, &sql)
    };
    let count = |db: &Connection| {
        db.query_row(
            &format!("SELECT count(*) FROM {}", table(&address)),
            [],
            |r| r.get::<_, u64>(0),
        )
    };
    let first = batch(1, 20, 1);
    let next = batch(2, 10, 0);
    operations(&db, &first)?;
    assert_eq!(count(&db)?, 2);
    {
        let failed = db.transaction()?;
        operations(&failed, &next)?;
        assert_eq!(count(&failed)?, 5);
        failed.rollback()?;
    }
    assert_eq!(count(&db)?, 2);
    operations(&db, &next)?;
    let rows = db
        .prepare("SELECT FIRST FROM temp._tq_delivery_2 ORDER BY _seq")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    assert_eq!(
        rows,
        [
            instant(&first)?,
            instant(&next)?,
            instant(&next)?,
            instant(&next)?
        ]
    );
    Ok(())
}

#[test]
fn a_fixed_role_and_a_supplied_role_share_the_complete_history_key() -> Result<()> {
    let db = connection()?;
    db.execute_batch(
        "ATTACH ':memory:' AS dwh;
         CREATE TABLE dwh.Deal(NUM, PART, FIRST);
         CREATE TABLE dwh._tq_ingestion(history TEXT PRIMARY KEY, target TEXT, digest TEXT, key_digest TEXT);",
    )?;
    let full = definition("Deal");
    let reduced = |tenant: &str| {
        let mut d = full.clone();
        d.key = vec!["NUM".into()];
        d.slots.retain(|s| s.name != "PART");
        let fact = d.fact.as_mut().unwrap();
        fact.properties.remove("PART");
        fact.key = d.key.clone();
        fact.fixed = Some(FixedFactRole {
            index: 1,
            ty: "text".into(),
            nullable: true,
            value: KeyLiteral::Text(tenant.into()),
        });
        d
    };
    let a = reduced("A\0x");
    let b = reduced("A\0y");
    let fact = a.fact.as_ref().unwrap();
    let address = ledger(&a, fact, &scope());
    create(&db, fact, &address, None)?;
    let push = |d: &Definition, index, input| {
        stage(
            &db,
            d,
            d.fact.as_ref().unwrap(),
            &address,
            &batch(index, index, 0),
            input,
        )
    };
    // Both facts are absent from the first two published states. Their
    // fixed values differ only after an embedded NUL.
    let input = "SELECT 'update' AS _op, 17 AS NUM";
    push(&a, 1, input)?;
    save(&db, &a, &scope())?;
    push(&b, 2, input)?;
    save(&db, &b, &scope())?;
    push(
        &full,
        3,
        "SELECT 'update' AS _op,17.0 AS NUM,'A'||char(0)||'x' AS PART
         UNION ALL SELECT 'update',17.0,'A'||char(0)||'y'",
    )?;
    db.execute(
        "INSERT INTO dwh.Deal SELECT NUM,PART,FIRST FROM temp._tq_delivery_3",
        [],
    )?;
    let times = db
        .prepare("SELECT FIRST FROM dwh.Deal ORDER BY PART")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    assert_eq!(
        times,
        [instant(&batch(1, 1, 0))?, instant(&batch(2, 2, 0))?]
    );
    save(&db, &full, &scope())?;
    db.execute("DELETE FROM dwh.Deal", [])?;
    push(&a, 4, input)?;
    db.execute(
        "INSERT INTO dwh.Deal(NUM,FIRST) SELECT NUM,FIRST FROM temp._tq_delivery_4",
        [],
    )?;
    db.execute_batch("PRAGMA query_only=ON")?;
    verify(&db, &a, &scope())?;
    assert!(verify(&db, &b, &scope()).is_err());
    Ok(())
}

#[test]
fn fixed_numbers_and_nullable_roles_share_the_row_correspondence() -> Result<()> {
    let db = connection()?;
    db.execute_batch(
        "ATTACH ':memory:' AS dwh;
         CREATE TABLE dwh.Deal(CODE, PART, FIRST);",
    )?;
    let mut d = definition("Deal");
    d.key = vec!["CODE".into()];
    d.slots.retain(|s| s.name != "NUM");
    d.slots.push(Slot {
        name: "CODE".into(),
        formula: "CODE".into(),
        ty: "text".into(),
        nullable: false,
    });
    let fact = d.fact.as_mut().unwrap();
    fact.properties.remove("NUM");
    fact.properties.insert("CODE".into(), "CODE".into());
    fact.key = vec!["PART".into()];
    fact.fixed = Some(FixedFactRole {
        index: 0,
        ty: "double".into(),
        nullable: false,
        value: KeyLiteral::Number("0.7000000000000001".into()),
    });
    let fact = d.fact.as_ref().unwrap();
    let address = ledger(&d, fact, &scope());
    create(&db, fact, &address, None)?;
    create(&db, fact, &pairs(&d, fact, &address).unwrap(), Some(&d.key))?;
    stage(
        &db,
        &d,
        fact,
        &address,
        &batch(1, 1, 0),
        "SELECT 1 AS _batch_id,1 AS _seq,'update' AS _op,'X' AS CODE,NULL AS PART",
    )?;
    let value = db.query_row(
        &format!("SELECT k0 FROM {} WHERE k1 IS NULL", table(&address)),
        [],
        |r| r.get::<_, f64>(0),
    )?;
    assert_eq!(value.to_bits(), 0.7000000000000001_f64.to_bits());
    db.execute(
        "INSERT INTO dwh.Deal SELECT CODE,PART,FIRST FROM temp._tq_delivery_1",
        [],
    )?;
    check_state(&db, &d, fact, &address)?;
    db.execute("UPDATE dwh.Deal SET CODE='Y'", [])?;
    assert!(check_state(&db, &d, fact, &address).is_err());
    Ok(())
}

#[test]
fn verify_includes_deleted_keys_and_separates_roots() -> Result<()> {
    let db = connection()?;
    db.execute_batch(
        "ATTACH ':memory:' AS dwh;
         CREATE TABLE dwh._tq_ingestion(history TEXT PRIMARY KEY, target TEXT, digest TEXT, key_digest TEXT);",
    )?;
    let mut addresses = vec![];
    for (i, root) in ["Deal", "Order"].into_iter().enumerate() {
        let d = definition(root);
        let fact = d.fact.as_ref().unwrap();
        let address = ledger(&d, fact, &scope());
        db.execute(
            &format!("CREATE TABLE {}(NUM, PART, FIRST)", table(&d.address)),
            [],
        )?;
        create(&db, fact, &address, None)?;
        let b = batch(i as u64 + 1, 10 + i as u64, 0);
        stage(
            &db,
            &d,
            fact,
            &address,
            &b,
            "SELECT 'update' AS _op, 1 AS NUM, NULL AS PART",
        )?;
        save(&db, &d, &scope())?;
        verify(&db, &d, &scope())?;
        addresses.push(address);
    }
    // Both current tables are empty. Losing a deleted fact still invalidates
    // its history, without affecting the other root with the same typed key.
    db.execute(&format!("DELETE FROM {}", table(&addresses[0])), [])?;
    assert_eq!(
        verify(&db, &definition("Deal"), &scope())
            .unwrap_err()
            .to_string(),
        LOST
    );
    verify(&db, &definition("Order"), &scope())?;
    Ok(())
}

#[test]
fn copying_a_key_slot_does_not_change_the_physical_identity() {
    let mut d = definition("Deal");
    let mut alias = d.slots[0].clone();
    alias.name = "COPY".into();
    alias.formula = "copied non-key slot".into();
    d.slots.push(alias);
    let fact = d.fact.as_mut().unwrap();
    fact.properties.insert("COPY".into(), "NUM".into());
    fact.key[0] = "COPY".into();
    assert!(same_keys(&d, d.fact.as_ref().unwrap()));
}

#[test]
fn supplier_codes_are_bound_to_facts_only_during_one_generation() -> Result<()> {
    let mut db = connection()?;
    db.execute_batch(
        "ATTACH ':memory:' AS dwh;
         CREATE TABLE dwh._tq_ingestion(history TEXT PRIMARY KEY, target TEXT, digest TEXT, key_digest TEXT);
         CREATE TABLE dwh.Deal(CODE,NUM,PART,FIRST);
         CREATE TABLE events(_batch_id,_seq,_op,CODE,NUM,PART);
         INSERT INTO events VALUES
            (1,1,'update','a',17,NULL), (1,2,'delete','a',NULL,NULL),
            (2,1,'update','a',18,NULL), (2,2,'delete','a',NULL,NULL),
            (3,1,'update','b',17.0,NULL),
            (4,1,'update','a',18,NULL), (4,2,'update','b',17.0,NULL);"
    )?;
    let mut d = definition("Deal");
    d.key = vec!["CODE".into()];
    d.slots.push(Slot {
        name: "CODE".into(),
        formula: "CODE".into(),
        ty: "text".into(),
        nullable: false,
    });
    let fact = d.fact.as_ref().unwrap();
    let address = ledger(&d, fact, &scope());
    create(&db, fact, &address, None)?;
    create(&db, fact, &pairs(&d, fact, &address).unwrap(), Some(&d.key))?;
    let operations = |db: &Connection, def: &Definition, index| {
        let sql = format!("SELECT * FROM events WHERE _batch_id={index}");
        stage(
            db,
            def,
            def.fact.as_ref().unwrap(),
            &address,
            &batch(index, index, 0),
            &sql,
        )
    };
    operations(&db, &d, 1)?;
    save(&db, &d, &scope())?;
    for index in [2, 3] {
        let tx = db.transaction()?;
        let err = operations(&tx, &d, index).unwrap_err().to_string();
        assert!(err.contains("physical and logical fact keys"), "{err}");
        tx.rollback()?;
    }
    {
        let tx = db.transaction()?;
        let mapping = table(&pairs(&d, fact, &address).unwrap());
        tx.execute(&format!("DELETE FROM {mapping}"), [])?;
        assert_eq!(verify(&tx, &d, &scope()).unwrap_err().to_string(), LOST);
        tx.rollback()?;
    }
    verify(&db, &d, &scope())?;
    d.input.as_mut().unwrap().table = "new_events".into();
    create(&db, fact, &pairs(&d, fact, &address).unwrap(), Some(&d.key))?;
    operations(&db, &d, 4)?;
    db.execute(
        "INSERT INTO dwh.Deal SELECT CODE,NUM,PART,FIRST FROM temp._tq_delivery_4",
        [],
    )?;
    save(&db, &d, &scope())?;
    verify(&db, &d, &scope())?;
    let times = db
        .prepare("SELECT FIRST FROM dwh.Deal ORDER BY CODE")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    assert_eq!(
        times,
        [instant(&batch(4, 4, 0))?, instant(&batch(1, 1, 0))?]
    );
    Ok(())
}
