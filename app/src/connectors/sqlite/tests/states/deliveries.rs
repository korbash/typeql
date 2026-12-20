use super::*;

#[test]
fn reject_ambiguous_mappings_and_invalid_registry_metadata() -> Result<()> {
    let (f, plan) = fixture()?;
    let db = f.source()?;
    for mapping in [
        r#"{"id":"id","V":"V","V":"V"}"#,
        r#"{"id":"id","V":"ID"}"#,
        r#"{"id":"id","V":"_batch_id"}"#,
        r#"{"id":"id","V":"revision"}"#,
        r#"{"id":"id","V":"V","revision":"revision"}"#,
        r#"{"id":"id","V":"V","_batch_id":"_batch_id"}"#,
        r#"{"id":"id","V":1}"#,
        r#"{"id":"id","V":1.0}"#,
        r#"{"id":"id","V":false}"#,
        r#"{"id":"id","V":"1+0"}"#,
        r#"{"id":"id","V":null}"#,
        r#"{"id":"id"}"#,
        r#"{"id":null,"V":"V"}"#,
        r#"{"id":"(id)","V":"V"}"#,
    ] {
        db.execute("UPDATE SCHEMAS SET columns=? WHERE version=1", [mapping])?;
        assert!(bound(&f, plan.clone()).is_err(), "{mapping}");
    }
    db.execute_batch(r#"UPDATE SCHEMAS SET columns='{"id":"id","V":"V"}' WHERE version=1"#)?;
    bound(&f, plan.clone())?;
    for change in [
        "ALTER TABLE LIVE ADD COLUMN extra",
        "INSERT INTO SCHEMAS SELECT * FROM SCHEMAS",
        "UPDATE SCHEMAS SET source='RAW.events'",
        "UPDATE SCHEMAS SET schema_version=0",
        "UPDATE SCHEMAS SET schema_version='7'",
        "UPDATE SCHEMAS SET schema_version=7.0",
        "UPDATE SCHEMAS SET schema_version=NULL",
        "UPDATE _TQ_DRAFTS SET published_at='2026-01-01T00:00:00.1234567891Z'",
        "UPDATE _TQ_DRAFTS SET published_at='2016-12-31T23:59:60Z'",
    ] {
        let (f, plan) = fixture()?;
        let db = f.source()?;
        db.execute_batch(change)?;
        assert!(bound(&f, plan.clone()).is_err(), "{change}");
    }
    Ok(())
}
#[test]
fn attest_declared_types_nullability_and_ordinary_names() -> Result<()> {
    let (f, plan) = fixture()?;
    let db = f.source()?;
    for change in [
        "UPDATE SCHEMAS SET layout=json_set(layout,'$.id.type','TEXT') WHERE schema_version=4",
        "UPDATE SCHEMAS SET layout=json_set(layout,'$.id.nullable',json('true')) WHERE schema_version=4",
        "UPDATE SCHEMAS SET layout=json_remove(layout,'$.revision')",
        "UPDATE SCHEMAS SET layout=json_remove(layout,'$.V') WHERE schema_version=4",
        "UPDATE SCHEMAS SET layout=json_set(layout,'$.unknown',json_extract(layout,'$.revision'))",
        "UPDATE SCHEMAS SET layout=replace(layout,'id','ID') WHERE schema_version=4",
    ] {
        let (f,plan)=fixture()?;
        let db=f.source()?;
        db.execute_batch(change)?;
        assert!(bound(&f,plan.clone()).is_err(),"{change}");
    }
    for layout in [
        r#"{"X":{"type":"TEXT","nullable":true},"X":{"type":"TEXT","nullable":false}}"#,
        r#"{"X":{"type":"TEXT","nullable":true,"nullable":false}}"#,
        r#"{"X":{"type":"TEXT","nullable":1}}"#,
        r#"{"X":{"type":"TEXT","other":1,"nullable":true}}"#,
    ] {
        db.execute(
            "UPDATE SCHEMAS SET layout=? WHERE schema_version=4",
            [layout],
        )?;
        assert!(bound(&f, plan.clone()).is_err());
    }
    Ok(())
}

#[test]
fn extra_columns_are_hashed_but_unread_and_empty_batches_are_counted() -> Result<()> {
    let (f, plan) = fixture()?;
    let db = f.source()?;
    db.execute_batch(r#"ALTER TABLE LIVE ADD COLUMN COMMENT INTEGER;
 UPDATE LIVE SET COMMENT=9;
 UPDATE SCHEMAS SET layout=json_set(layout,'$.COMMENT',json('{"type":"INTEGER","nullable":true}')) WHERE version=1;"#)?;
    db.execute(
        "UPDATE _TQ_DRAFTS SET content_hash=?",
        [combined(&[hash(&[&[9, 42, 1, 10, 1]])])],
    )?;
    db.execute(
        "INSERT INTO _TQ_DRAFTS VALUES('raw.EVENTS',2,0,2,0,?)",
        [combined(&[])],
    )?;
    let selected = bound(&f, plan.clone())?;
    db.execute("UPDATE LIVE SET COMMENT=10", [])?;
    assert!(f.execute(selected.clone()).is_err());
    db.execute("UPDATE LIVE SET COMMENT=9", [])?;
    let receipt = f.execute(selected)?;
    assert_eq!(receipt.positions[0].version, 2);
    assert_eq!(receipt.counters.inserted, 1);
    assert_eq!(
        f.current()?
            .query_row("SELECT V FROM T", [], |r| r.get::<_, i64>(0))?,
        42
    );
    Ok(())
}

#[test]
fn six_hundred_physical_formats_are_observed_without_losing_a_branch() -> Result<()> {
    let (f, _) = fixture()?;
    let db = connection()?;
    db.execute(
        "ATTACH ? AS raw",
        [f.0.raw.as_ref().unwrap().to_str().unwrap()],
    )?;
    db.execute_batch("BEGIN")?;
    let mut parts = vec![];
    for id in 10..610 {
        db.execute_batch(&format!("CREATE TABLE raw.E{id}(V INTEGER NOT NULL,_batch_id INTEGER NOT NULL,revision INTEGER NOT NULL,id INTEGER NOT NULL);
 INSERT INTO raw.E{id} VALUES({id},2,1,{id});
 INSERT INTO raw.SCHEMAS SELECT source,{id},{id},'E{id}',layout,columns FROM raw.SCHEMAS WHERE schema_version=4;"))?;
        parts.push(publish::RequestedPart {
            version: id,
            schema_version: id,
            expected_rows: 1,
        });
    }
    let request = publish::PublishRequest {
        source: "raw.EVENTS".into(),
        generation: "initial".into(),
        batch_id: 2,
        breaking: false,
        parts,
    };
    let draft = discovery::states::observe(&db, &f.0.registry, &request, Duration::ZERO)?;
    assert_eq!(draft.batch.parts.len(), 600);
    for (part, id) in draft.batch.parts.iter().zip(10..610i64) {
        assert_eq!(part.version, id as u64);
        assert_eq!(part.rows, 1);
        assert_eq!(part.content_hash, Some(hash(&[&[id, 2, id, 1]])));
    }
    Ok(())
}

#[test]
fn nullable_fields_and_payload_copies_require_explicit_mappings() -> Result<()> {
    for name in ["CURRENCY", "V_COPY"] {
        let (f, mut plan) = fixture()?;
        let d = &mut plan.definition;
        let mut added = slot(name);
        if name == "V_COPY" {
            added.formula = "V".into();
        }
        d.slots.push(added);
        let history = d.history.as_mut().unwrap();
        history
            .branches
            .get_mut(&1)
            .unwrap()
            .insert(name.into(), true);
        history.branch_formulas.get_mut(&1).unwrap().insert(
            name.into(),
            (if name == "V_COPY" {
                "value"
            } else {
                "currency"
            })
            .into(),
        );
        plan.seal();
        assert!(bound(&f, plan.clone()).is_err());
        let db = f.source()?;
        db.execute_batch(&format!(r#"ALTER TABLE LIVE ADD COLUMN EXTRA INTEGER;
 UPDATE SCHEMAS SET layout=json_set(layout,'$.EXTRA',json('{{"type":"INTEGER","nullable":true}}')),columns=json_set(columns,'$.{name}','EXTRA') WHERE version=1;
 UPDATE LIVE SET EXTRA=42;"#))?;
        db.execute(
            "UPDATE _TQ_DRAFTS SET content_hash=?",
            [combined(&[hash(&[&[42, 42, 1, 10, 1]])])],
        )?;
        f.execute(bound(&f, plan)?)?;
        assert_eq!(
            f.current()?
                .query_row(&format!("SELECT {name} FROM T"), [], |r| r.get::<_, i64>(0))?,
            42
        );
    }
    Ok(())
}
