use super::*;

fn slot(name: &str, ty: &str, nullable: bool) -> Slot {
    Slot {
        name: name.into(),
        ty: ty.into(),
        nullable,
        formula: name.into(),
    }
}

fn typed_fixture() -> Result<(Connection, Definition)> {
    let (db, d) = fixture()?;
    db.execute_batch("DROP TABLE raw.T;
        CREATE TABLE raw.T(_batch_id INTEGER,_seq INTEGER,_op TEXT,ID INTEGER,V INTEGER,_updated_at INTEGER)")?;
    Ok((db, d))
}

fn register_layouts(db: &Connection) -> Result<()> {
    db.execute_batch(
        r#"UPDATE raw.SCHEMAS AS s SET layout = (
        SELECT json_group_object(name, json_object('type',type, 'nullable',
            json(CASE "notnull" WHEN 0 THEN 'true' ELSE 'false' END)))
        FROM pragma_table_xinfo(s.input_table, 'raw')
    ) WHERE layout IS NULL"#,
    )?;
    Ok(())
}

fn facts() -> Result<(Connection, Definition)> {
    let (db, mut d) = typed_fixture()?;
    d.slots.extend([
        slot("VERSION", "int", false),
        slot("INGESTED_AT", "timestamp", false),
    ]);
    d.fact = Some(FactContract {
        version: "VERSION".into(),
        ingested_at: "INGESTED_AT".into(),
        identity: "test".into(),
        key: d.key.clone(),
        fixed: None,
        properties: d
            .slots
            .iter()
            .map(|s| (s.name.clone(), s.formula.clone()))
            .collect(),
        declarations: Default::default(),
    });
    Ok((db, d))
}

fn versioned() -> Result<(Connection, Definition)> {
    let (db, d) = facts()?;
    db.execute_batch(
        r#"DROP TABLE raw.T;
           ALTER TABLE raw.BATCHES ADD COLUMN schema_version;
           CREATE TABLE raw.SCHEMAS(source,schema_version,input_table,columns,layout);
           CREATE TABLE raw.EARLY(_batch_id INTEGER,_seq INTEGER,_op TEXT,old_id INTEGER,_updated_at INTEGER);
           CREATE TABLE raw.LATE(_batch_id INTEGER,_seq INTEGER,_op TEXT,ID INTEGER,V INTEGER,VER INTEGER);
           INSERT INTO raw.SCHEMAS(source,schema_version,input_table,columns) VALUES
              ('raw.T',7,'EARLY','{"ID":"old_id","V":null,"VERSION":1}'),
              ('raw.T',9,'LATE','{"ID":"ID","V":"V","VERSION":"VER"}');
           INSERT INTO raw.BATCHES VALUES
              ('raw.T',1,'snapshot',0,1,'2026-01-01T01:00:00.123456789+01:00',7),
              ('raw.T',2,'delta',0,2,1767225601,9),
              ('raw.T',3,'snapshot',0,2,1767225602,9);
           INSERT INTO raw.EARLY VALUES(1,1,'update',1,23);
           INSERT INTO raw.LATE VALUES
              (2,1,'update',1,NULL,1), (2,2,'update',2,0,2),
              (3,1,'update',1,NULL,1), (3,2,'update',2,0,2);"#,
    )?;
    register_layouts(&db)?;
    Ok((db, d))
}

#[test]
fn formats_select_one_physical_batch_without_supplying_ingestion_time() -> Result<()> {
    let (db, d) = versioned()?;
    let batches = discover(&db, &raw("BATCHES"), &d, &[])?;
    assert_eq!(batches.len(), 3);
    assert_eq!(batches[0].schema_version, Some(7));
    assert_eq!(batches[0].published_at, 1767225600);
    assert_eq!(batches[0].published_at_nanos, 123456789);
    assert_eq!(batches[1].schema_version, Some(9));
    assert_ne!(batches[0].format, batches[1].format);
    assert_eq!(batches[1].format, batches[2].format);
    let selected = formats::load(&db, &d, Some(&BTreeSet::from([7, 9])))?;
    for batch in &batches {
        let format = &selected[&batch.schema_version.unwrap()];
        let mut query = db.prepare(&format!(
            "{} ORDER BY _seq",
            format.select(&d, false, batch.batch_id)?
        ))?;
        assert_eq!(
            query.column_names(),
            ["_batch_id", "_seq", "_op", "ID", "V", "VERSION"]
        );
        let values = query
            .query_map([], |r| {
                Ok((
                    r.get::<_, u64>(0)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut expected = vec![(batch.batch_id, 1, None, 1)];
        if batch.batch_id > 1 {
            expected.push((batch.batch_id, 2, Some(0), 2));
        }
        assert_eq!(values, expected);
    }
    Ok(())
}

#[test]
fn new_nullable_slot_preserves_inputs_and_rejects_rewritten_history() -> Result<()> {
    let (db, mut d) = versioned()?;
    let accepted = discover(&db, &raw("BATCHES"), &d, &[])?;
    d.slots.push(slot("CURRENCY", "text", true));
    let read = || discover(&db, &raw("BATCHES"), &d, &accepted);
    assert!(read()?.is_empty());
    missing_column_error(&db, &d, &[], 3, 1);
    let selected = formats::load(&db, &d, Some(&BTreeSet::from([7])))?;
    assert!(selected[&7].select(&d, false, 1).is_err());
    db.execute_batch("CREATE TABLE raw.COPY(_batch_id INTEGER,_seq INTEGER,_op TEXT,old_id INTEGER,_updated_at INTEGER);
        INSERT INTO raw.COPY SELECT * FROM raw.EARLY")?;
    for change in [
        "UPDATE raw.EARLY SET _updated_at=24",
        "UPDATE raw.SCHEMAS SET input_table='COPY' WHERE schema_version=7",
        // An omitted nullable field and an explicit NULL read the same value.
        r#"UPDATE raw.SCHEMAS SET columns='{"ID":"old_id","VERSION":1}' WHERE schema_version=7"#,
        r#"UPDATE raw.SCHEMAS SET columns='{"ID":"old_id","V":null,"VERSION":2}' WHERE schema_version=7"#,
        "UPDATE raw.SCHEMAS SET schema_version=8 WHERE schema_version=7;
         UPDATE raw.BATCHES SET schema_version=8 WHERE batch_id=1",
    ] {
        db.execute_batch("SAVEPOINT change")?;
        db.execute_batch(change)?;
        assert!(
            read()
                .unwrap_err()
                .to_string()
                .contains("fingerprint mismatch"),
            "{change}"
        );
        db.execute_batch("ROLLBACK TO change; RELEASE change")?;
    }
    d.slots.last_mut().unwrap().nullable = false;
    assert!(discover(&db, &raw("BATCHES"), &d, &accepted).is_err());
    Ok(())
}

#[test]
fn backlog_does_not_read_future_descriptions_or_rows() -> Result<()> {
    let (db, d) = versioned()?;
    db.execute_batch(
        "DROP TABLE raw.LATE; UPDATE raw.SCHEMAS SET columns='invalid' WHERE schema_version=9",
    )?;
    let limited = |recheck| {
        super::super::discover(
            &db,
            &raw("BATCHES"),
            &d,
            &mut std::iter::empty(),
            Window {
                after: 0,
                through: 1,
                recheck,
            },
        )
    };
    let prefix = limited(false)?;
    assert_eq!(prefix.through, 1);
    assert_eq!(prefix.published_at_nanos, 123456789);
    assert_eq!(prefix.available_through, Some(3));
    assert_eq!(limited(true)?.batches, prefix.batches);
    assert!(discover(&db, &raw("BATCHES"), &d, &prefix.batches).is_err());
    db.execute_batch("DELETE FROM raw.BATCHES WHERE batch_id=2")?;
    assert!(limited(false).is_err());
    assert_eq!(limited(true)?.batches, prefix.batches);
    Ok(())
}

#[test]
fn exact_legacy_delivery_can_be_registered_as_format_one() -> Result<()> {
    let (db, mut d) = facts()?;
    db.execute_batch(
        "INSERT INTO raw.BATCHES VALUES('raw.T',1,'snapshot',0,1,1);
         INSERT INTO raw.T VALUES(1,1,'update',1,NULL,2)",
    )?;
    assert!(discover(&db, &raw("BATCHES"), &d, &[]).is_err());
    db.execute_batch("ALTER TABLE raw.T ADD COLUMN VERSION INTEGER DEFAULT 1")?;
    let accepted = discover(&db, &raw("BATCHES"), &d, &[])?;
    assert_eq!(accepted[0].schema_version, Some(1));
    assert!(accepted[0].format.is_some());
    db.execute_batch(
        r#"ALTER TABLE raw.BATCHES ADD COLUMN schema_version INTEGER DEFAULT 1;
           CREATE TABLE raw.SCHEMAS(source,schema_version,input_table,columns,layout);
           INSERT INTO raw.SCHEMAS(source,schema_version,input_table,columns) VALUES('raw.T',1,'T','{"VERSION":"VERSION","ID":"ID","V":"V"}');"#
    )?;
    register_layouts(&db)?;
    d.slots.push(slot("CURRENCY", "text", true));
    assert!(discover(&db, &raw("BATCHES"), &d, &accepted)?.is_empty());
    Ok(())
}

#[test]
fn reject_ambiguous_mappings_and_invalid_registry_metadata() -> Result<()> {
    let (db, d) = versioned()?;
    let read = || discover(&db, &raw("BATCHES"), &d, &[]);
    for mapping in [
        r#"{"ID":"old_id","VERSION":1,"VERSION":1}"#,
        r#"{"ID":"old_id","VERSION":1,"V":"OLD_ID"}"#,
        r#"{"ID":"old_id","VERSION":1,"INGESTED_AT":null}"#,
        r#"{"ID":"old_id","VERSION":1,"V":"_updated_at"}"#,
        r#"{"ID":"old_id","VERSION":1,"V":1}"#,
        r#"{"ID":"old_id","VERSION":1.0}"#,
        r#"{"ID":"old_id","VERSION":0}"#,
        r#"{"ID":"old_id","VERSION":false}"#,
        r#"{"ID":"old_id","VERSION":"1+0"}"#,
        r#"{"ID":"old_id","VERSION":null}"#,
        r#"{"ID":"old_id"}"#,
        r#"{"ID":null,"VERSION":1}"#,
        r#"{"ID":"_seq","VERSION":1}"#,
        r#"{"ID":"(old_id)","VERSION":1}"#,
    ] {
        db.execute_batch("SAVEPOINT mapping")?;
        db.execute(
            "UPDATE raw.SCHEMAS SET columns=? WHERE schema_version=7",
            [mapping],
        )?;
        assert!(read().is_err(), "{mapping}");
        db.execute_batch("ROLLBACK TO mapping; RELEASE mapping")?;
    }
    for change in [
        "ALTER TABLE raw.EARLY ADD COLUMN extra",
        "ALTER TABLE raw.EARLY RENAME COLUMN old_id TO INGESTED_AT;
         UPDATE raw.SCHEMAS SET columns=replace(columns,'old_id','INGESTED_AT')",
        "UPDATE raw.EARLY SET old_id=NULL",
        "INSERT INTO raw.SCHEMAS SELECT * FROM raw.SCHEMAS",
        "UPDATE raw.SCHEMAS SET source='RAW.t'",
        "UPDATE raw.BATCHES SET schema_version=0",
        "UPDATE raw.BATCHES SET schema_version='7'",
        "UPDATE raw.BATCHES SET schema_version=7.0",
        "UPDATE raw.BATCHES SET schema_version=NULL",
        "UPDATE raw.BATCHES SET published_at='2026-01-01T00:00:00.1234567891Z'",
        "UPDATE raw.BATCHES SET published_at='2016-12-31T23:59:60Z'",
    ] {
        db.execute_batch("SAVEPOINT change")?;
        db.execute_batch(change)?;
        assert!(read().is_err(), "{change}");
        db.execute_batch("ROLLBACK TO change; RELEASE change")?;
    }
    Ok(())
}

#[test]
fn shared_registry_upgrade_preserves_direct_non_fact_history() -> Result<()> {
    let (db, d) = typed_fixture()?;
    db.execute_batch(
        "INSERT INTO raw.BATCHES VALUES('raw.T',1,'snapshot',0,1,1);
         INSERT INTO raw.T VALUES(1,1,'update',1,NULL,2)",
    )?;
    let accepted = discover(&db, &raw("BATCHES"), &d, &[])?;
    assert_eq!(accepted[0].schema_version, None);
    assert_eq!(accepted[0].format, None);
    db.execute_batch(
        r#"ALTER TABLE raw.BATCHES ADD COLUMN schema_version INTEGER DEFAULT 1;
           CREATE TABLE raw.SCHEMAS(source,schema_version,input_table,columns,layout);
           INSERT INTO raw.SCHEMAS(source,schema_version,input_table,columns) VALUES('raw.T',1,'T','{"ID":"ID","V":"V"}');"#,
    )?;
    register_layouts(&db)?;
    let read = || discover(&db, &raw("BATCHES"), &d, &accepted);
    assert!(read()?.is_empty());
    let versioned = discover(&db, &raw("BATCHES"), &d, &[])?;
    assert_eq!(versioned[0].schema_version, Some(1));
    let shared = |other: Batch| {
        super::super::discover(
            &db,
            &raw("BATCHES"),
            &d,
            &mut [accepted[0].clone(), other].into_iter().map(Ok),
            Window {
                after: 1,
                through: 1,
                recheck: true,
            },
        )
    };
    let prefix = shared(versioned[0].clone())?;
    assert_eq!(prefix.schemas.unwrap().previous.as_ref(), versioned.first());
    let mut stale = versioned[0].clone();
    stale.fingerprint.clear();
    assert!(shared(stale).is_err());
    for change in [
        "UPDATE raw.BATCHES SET schema_version=2; UPDATE raw.SCHEMAS SET schema_version=2",
        r#"UPDATE raw.SCHEMAS SET columns='{"ID":"id","V":"V"}'"#,
        "ALTER TABLE raw.T RENAME COLUMN V TO v",
        "UPDATE raw.T SET V=3",
    ] {
        db.execute_batch("SAVEPOINT change")?;
        db.execute_batch(change)?;
        assert!(read().is_err(), "{change}");
        db.execute_batch("ROLLBACK TO change; RELEASE change")?;
    }
    Ok(())
}

#[test]
fn six_hundred_physical_formats_replay_their_published_prefix() -> Result<()> {
    let (db, d) = facts()?;
    db.execute_batch(
        "DROP TABLE raw.T;
         DROP TABLE raw.BATCHES;
         CREATE TABLE raw.BATCHES(source TEXT,batch_id INTEGER,kind TEXT,breaking INTEGER,
            rows INTEGER,published_at INTEGER,schema_version INTEGER,PRIMARY KEY(source,batch_id));
         CREATE TABLE raw.SCHEMAS(source TEXT,schema_version INTEGER,input_table TEXT,columns TEXT,layout TEXT,
            PRIMARY KEY(source,schema_version));",
    )?;
    for id in 1..=600 {
        db.execute_batch(&format!(
            r#"CREATE TABLE raw.E{id}(_batch_id INTEGER,_seq INTEGER,_op TEXT,old_id INTEGER,
                    PRIMARY KEY(_batch_id,_seq));
               INSERT INTO raw.E{id} VALUES({id},1,'update',{id});
               INSERT INTO raw.SCHEMAS(source,schema_version,input_table,columns) VALUES('raw.T',{id},'E{id}',
                    '{{"ID":"old_id","V":null,"VERSION":1}}');
               INSERT INTO raw.BATCHES VALUES('raw.T',{id},'snapshot',0,1,{id},{id});"#
        ))?;
    }
    register_layouts(&db)?;
    let mut accepted = Vec::new();
    for through in [200, 400, 600] {
        let prefix = super::super::discover(
            &db,
            &raw("BATCHES"),
            &d,
            &mut accepted.iter().cloned().map(Ok),
            Window {
                after: accepted.len() as u64,
                through,
                recheck: false,
            },
        )?;
        assert_eq!(prefix.through, through);
        assert_eq!(prefix.batches.len(), 200);
        let schemas = prefix.schemas.as_ref().unwrap();
        assert_eq!(schemas.previous.as_ref(), accepted.last());
        assert_eq!(
            schemas.formats.len(),
            200 + usize::from(!accepted.is_empty())
        );
        assert!(prefix
            .batches
            .iter()
            .all(|b| b.schema_version == Some(b.batch_id) && b.rows == 1));
        accepted.extend(prefix.batches);
    }
    Ok(())
}

fn missing_column_error(
    db: &Connection,
    d: &Definition,
    accepted: &[Batch],
    through: u64,
    batch_id: u64,
) {
    for recheck in [false, true] {
        let result = super::super::discover(
            db,
            &raw("BATCHES"),
            d,
            &mut accepted.iter().cloned().map(Ok),
            Window {
                after: accepted.len() as u64,
                through,
                recheck,
            },
        );
        let prefix = result.expect("discovery should pass the incomplete mapping to the planner");
        let reason = validate_pending(d, &prefix).unwrap_err().to_string();
        assert!(
            reason.contains(&format!("batch {batch_id}"))
                && reason.contains("explicit format mapping for column CURRENCY"),
            "{reason}"
        );
    }
}

#[test]
fn a_new_format_cannot_omit_a_nullable_field_after_an_idle_migration() -> Result<()> {
    let (db, mut d) = versioned()?;
    let mut accepted = discover(&db, &raw("BATCHES"), &d, &[])?;
    d.slots.push(slot("CURRENCY", "text", true));
    assert!(discover(&db, &raw("BATCHES"), &d, &accepted)?.is_empty());
    db.execute_batch(
        r#"CREATE TABLE raw.EXTRA(_batch_id INTEGER,_seq INTEGER,_op TEXT,ID INTEGER,V INTEGER,VER INTEGER,CODE TEXT);
           INSERT INTO raw.EXTRA VALUES(4,1,'update',1,5,1,'RUB');
           INSERT INTO raw.SCHEMAS(source,schema_version,input_table,columns) VALUES('raw.T',10,'EXTRA',
              '{"ID":"ID","V":"V","VERSION":"VER","CURRENCY":"CODE"}');
           INSERT INTO raw.BATCHES VALUES('raw.T',4,'delta',0,1,4,10);"#,
    )?;
    register_layouts(&db)?;
    accepted.extend(discover(&db, &raw("BATCHES"), &d, &accepted)?);
    db.execute_batch(
        r#"INSERT INTO raw.SCHEMAS(source,schema_version,input_table,columns) VALUES('raw.T',11,'LATE',
              '{"ID":"ID","V":"V","VERSION":"VER"}');
           INSERT INTO raw.LATE VALUES(5,1,'update',1,6,1);
           INSERT INTO raw.BATCHES VALUES('raw.T',5,'delta',0,1,5,11);"#,
    )?;
    register_layouts(&db)?;
    missing_column_error(&db, &d, &accepted, 5, 5);
    // Reusing an old complete-at-the-time layout is also insufficient.
    db.execute_batch("UPDATE raw.BATCHES SET schema_version=9 WHERE batch_id=5")?;
    missing_column_error(&db, &d, &accepted, 5, 5);
    Ok(())
}

#[test]
fn each_pending_delta_and_snapshot_requires_a_complete_mapping() -> Result<()> {
    let (db, mut d) = versioned()?;
    let history = discover(&db, &raw("BATCHES"), &d, &[])?;
    let first = &history[..1];
    d.slots.push(slot("CURRENCY", "text", true));
    missing_column_error(&db, &d, &[], 3, 1);
    missing_column_error(&db, &d, first, 3, 2);
    db.execute_batch(
        r#"INSERT INTO raw.SCHEMAS(source,schema_version,input_table,columns) VALUES('raw.T',10,'LATE',
               '{"ID":"ID","V":"V","VERSION":"VER","CURRENCY":null}');
           UPDATE raw.BATCHES SET schema_version=10 WHERE batch_id=2;"#,
    )?;
    register_layouts(&db)?;
    // The chosen interval may stop just before the malformed second batch.
    let prefix = super::super::discover(
        &db,
        &raw("BATCHES"),
        &d,
        &mut first.iter().cloned().map(Ok),
        Window {
            after: 1,
            through: 2,
            recheck: false,
        },
    )?;
    assert_eq!(prefix.available_through, Some(3));
    missing_column_error(&db, &d, first, 3, 3);
    db.execute_batch("UPDATE raw.BATCHES SET kind='delta' WHERE batch_id=3")?;
    missing_column_error(&db, &d, first, 3, 3);
    db.execute_batch("UPDATE raw.BATCHES SET schema_version=10 WHERE batch_id=3")?;
    assert_eq!(discover(&db, &raw("BATCHES"), &d, first)?.len(), 2);
    Ok(())
}

fn add_copy(d: &mut Definition, prior: &str, name: &str) {
    let mut slot = d.slots.iter().find(|s| s.name == prior).unwrap().clone();
    let fact = d.fact.as_mut().unwrap();
    fact.properties
        .insert(name.into(), fact.properties[prior].clone());
    if d.key.contains(&slot.name) {
        // A physical key includes its role in the formula fingerprint.
        slot.formula = format!("ordinary-{prior}");
    }
    slot.name = name.into();
    d.slots.push(slot);
}

#[test]
fn historical_copies_can_use_a_key_or_nullable_value_but_new_batches_must_supply_both() -> Result<()>
{
    let (db, mut d) = versioned()?;
    let registry = raw("BATCHES");
    let mut accepted = discover(&db, &registry, &d, &[])?;
    add_copy(&mut d, "ID", "ID_COPY");
    add_copy(&mut d, "V", "V_COPY");
    assert!(discover(&db, &registry, &d, &accepted)?.is_empty());
    let mut unrelated = d.clone();
    unrelated
        .fact
        .as_mut()
        .unwrap()
        .properties
        .insert("ID_COPY".into(), "other".into());
    assert!(discover(&db, &registry, &unrelated, &accepted).is_err());
    let mut incompatible = d.clone();
    incompatible
        .slots
        .iter_mut()
        .find(|s| s.name == "ID_COPY")
        .unwrap()
        .ty = "text".into();
    assert!(discover(&db, &registry, &incompatible, &accepted).is_err());

    db.execute_batch(
        r#"CREATE TABLE raw.COPIES(_batch_id INTEGER,_seq INTEGER,_op TEXT,ID INTEGER,V INTEGER,VER INTEGER,ID2 INTEGER,V2 INTEGER);
           INSERT INTO raw.COPIES VALUES(4,1,'update',1,5,1,1,5);
           INSERT INTO raw.SCHEMAS(source,schema_version,input_table,columns) VALUES('raw.T',10,'COPIES',
              '{"ID":"ID","V":"V","VERSION":"VER","ID_COPY":"ID2","V_COPY":"V2"}');
           INSERT INTO raw.BATCHES VALUES('raw.T',4,'delta',0,1,4,10);"#,
    )?;
    register_layouts(&db)?;
    accepted.extend(discover(&db, &registry, &d, &accepted)?);
    assert_eq!(accepted.len(), 4);
    assert!(discover(&db, &registry, &d, &accepted)?.is_empty());
    db.execute_batch(
        "INSERT INTO raw.LATE VALUES(5,1,'update',1,6,1);
         INSERT INTO raw.BATCHES VALUES('raw.T',5,'delta',0,1,5,9);",
    )?;
    for recheck in [false, true] {
        let result = super::super::discover(
            &db,
            &registry,
            &d,
            &mut accepted.iter().cloned().map(Ok),
            Window {
                after: 4,
                through: 5,
                recheck,
            },
        );
        let error = validate_pending(&d, &result?).expect_err("a new update may not omit copies");
        assert!(error
            .to_string()
            .contains("explicit format mapping for column ID_COPY"));
    }
    Ok(())
}

#[test]
fn direct_history_keeps_its_original_layout_before_the_format_registry_is_added() -> Result<()> {
    let (db, mut d) = facts()?;
    let registry = raw("BATCHES");
    db.execute_batch(
        "ALTER TABLE raw.T ADD COLUMN VERSION INTEGER DEFAULT 1;
         INSERT INTO raw.T VALUES(1,1,'update',1,4,2,1);
         INSERT INTO raw.BATCHES VALUES('raw.T',1,'snapshot',0,1,1);",
    )?;
    let accepted = discover(&db, &registry, &d, &[])?;
    add_copy(&mut d, "ID", "ID_COPY");
    d.slots.push(slot("CURRENCY", "text", true));
    assert!(discover(&db, &registry, &d, &accepted)?.is_empty());
    assert!(discover(&db, &registry, &d, &[]).is_err());
    db.execute_batch(
        "INSERT INTO raw.T VALUES(2,1,'update',1,6,3,1);
         INSERT INTO raw.BATCHES VALUES('raw.T',2,'delta',0,1,2);",
    )?;
    assert!(discover(&db, &registry, &d, &accepted)
        .unwrap_err()
        .to_string()
        .contains("explicit format mapping for column ID_COPY"));
    Ok(())
}

#[test]
fn attest_declared_types_nullability_ordinary_names_and_rowid_aliases() -> Result<()> {
    let (db, d) = versioned()?;
    let read = || discover(&db, &raw("BATCHES"), &d, &[]);
    for change in [
        "UPDATE raw.SCHEMAS SET layout=json_set(layout,'$.old_id.type','TEXT') WHERE schema_version=7",
        "UPDATE raw.SCHEMAS SET layout=json_set(layout,'$.old_id.nullable',json('false')) WHERE schema_version=7",
        "UPDATE raw.SCHEMAS SET layout=json_remove(layout,'$._op')",
        "UPDATE raw.SCHEMAS SET layout=json_remove(layout,'$._updated_at') WHERE schema_version=7",
        "UPDATE raw.SCHEMAS SET layout=json_set(layout,'$.unknown',json_extract(layout,'$._op'))",
        "UPDATE raw.SCHEMAS SET layout=replace(layout,'old_id','OLD_ID') WHERE schema_version=7",
    ] {
        db.execute_batch("SAVEPOINT change")?;
        db.execute_batch(change)?;
        assert!(read().unwrap_err().to_string().contains("physical layout differs"), "{change}");
        db.execute_batch("ROLLBACK TO change; RELEASE change")?;
    }
    for layout in [
        r#"{"X":{"type":"TEXT","nullable":true},"X":{"type":"TEXT","nullable":false}}"#,
        r#"{"X":{"type":"TEXT","nullable":true,"nullable":false}}"#,
        r#"{"X":{"type":"TEXT","nullable":1}}"#,
        r#"{"X":{"type":"TEXT","other":1,"nullable":true}}"#,
    ] {
        db.execute(
            "UPDATE raw.SCHEMAS SET layout=? WHERE schema_version=7",
            [layout],
        )?;
        assert!(read()
            .unwrap_err()
            .to_string()
            .contains("invalid SCHEMAS layout"));
    }
    db.execute_batch(
        "CREATE TABLE raw.A(ID INTEGER PRIMARY KEY, V TEXT NOT NULL);
         CREATE TABLE raw.B(ID INTEGER PRIMARY KEY DESC);
         CREATE TABLE raw.C(ID INTEGER,K INTEGER,PRIMARY KEY(ID,K));",
    )?;
    let cols = inspect(&db, &raw("A"))?.layout;
    assert!(!cols["ID"].nullable && !cols["V"].nullable);
    assert!(inspect(&db, &raw("B"))?.layout["ID"].nullable);
    assert!(inspect(&db, &raw("C"))?.layout["ID"].nullable);
    Ok(())
}

#[test]
fn extra_columns_are_hashed_but_unread_and_empty_batches_retain_their_layout() -> Result<()> {
    let (db, d) = versioned()?;
    let registry = raw("BATCHES");
    let mut accepted = discover(&db, &registry, &d, &[])?;
    db.execute_batch(
        r#"CREATE TABLE raw.MORE(_batch_id INTEGER,_seq INTEGER,_op TEXT,ID INTEGER,V INTEGER,VER INTEGER,COMMENT TEXT);
           INSERT INTO raw.MORE VALUES(4,1,'update',1,NULL,1,'old');
           INSERT INTO raw.SCHEMAS(source,schema_version,input_table,columns)
             SELECT source,10,'MORE',columns FROM raw.SCHEMAS WHERE schema_version=9;
           INSERT INTO raw.BATCHES VALUES('raw.T',4,'delta',0,1,4,10),
              ('raw.T',5,'snapshot',0,0,5,7),('raw.T',6,'delta',0,0,6,9);
           INSERT INTO raw.SCHEMAS VALUES('raw.T',12,'Missing','invalid','invalid');"#
    )?;
    register_layouts(&db)?;
    let prefix = super::super::discover(
        &db,
        &registry,
        &d,
        &mut accepted.iter().cloned().map(Ok),
        Window {
            after: 3,
            through: 6,
            recheck: false,
        },
    )?;
    validate_pending(&d, &prefix)?;
    let schemas = prefix.schemas.as_ref().unwrap();
    assert!(!schemas.direct);
    assert_eq!(schemas.previous.as_ref(), accepted.last());
    assert_eq!(schemas.formats.len(), 3);
    assert_eq!(schemas.formats[&10].columns["COMMENT"].ty, "TEXT");
    assert_eq!(
        prefix
            .batches
            .iter()
            .filter_map(|b| b.schema_version)
            .collect::<Vec<_>>(),
        [10, 7, 9]
    );
    let formats = formats::load(&db, &d, Some(&BTreeSet::from([10])))?;
    let sql = formats[&10].select(&d, false, 4)?;
    assert!(!db.prepare(&sql)?.column_names().contains(&"COMMENT"));
    accepted.extend(prefix.batches);
    db.execute_batch("UPDATE raw.MORE SET COMMENT='new'")?;
    assert!(discover(&db, &registry, &d, &accepted)
        .unwrap_err()
        .to_string()
        .contains("fingerprint mismatch"));
    db.execute_batch(
        "UPDATE raw.MORE SET COMMENT='old';
         ALTER TABLE raw.MORE DROP COLUMN COMMENT;
         UPDATE raw.SCHEMAS SET layout=json_remove(layout,'$.COMMENT') WHERE schema_version=10;",
    )?;
    assert!(discover(&db, &registry, &d, &accepted)
        .unwrap_err()
        .to_string()
        .contains("fingerprint mismatch"));
    Ok(())
}
