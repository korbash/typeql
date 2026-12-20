use super::super::super::states;
use super::*;

#[test]
fn tuple_and_unit_keep_the_same_key_through_ingest_latest_and_audit() -> Result<()> {
    for unit in [false, true] {
        let (f, mut plan) = fixture()?;
        let raw = f.source()?;
        let d = &mut plan.definition;
        d.slots.retain(|s| s.name != "id");
        let history = d.history.as_mut().unwrap();
        history.key.clear();
        raw.execute_batch(
            "ALTER TABLE LIVE DROP COLUMN id;
             ALTER TABLE GONE DROP COLUMN id;
             UPDATE SCHEMAS SET layout=json_remove(layout,'$.id'),columns=json_remove(columns,'$.id');
             INSERT INTO GONE VALUES(1,2);",
        )?;
        let digest = if unit {
            combined(&[hash(&[&[42, 1, 1]]), hash(&[&[1, 2]])])
        } else {
            // Physical, lexical and logical orders need not coincide.
            raw.execute_batch(
                "ALTER TABLE LIVE ADD COLUMN SHOP INTEGER NOT NULL DEFAULT 10;
                 ALTER TABLE GONE ADD COLUMN SHOP INTEGER NOT NULL DEFAULT 10;
                 ALTER TABLE LIVE ADD COLUMN PART INTEGER NOT NULL DEFAULT 9;
                 ALTER TABLE GONE ADD COLUMN PART INTEGER NOT NULL DEFAULT 9;
                 UPDATE SCHEMAS SET
                    layout=json_set(layout,'$.SHOP',json_extract(layout,'$.revision'),
                                            '$.PART',json_extract(layout,'$.revision')),
                    columns=json_set(columns,'$.SHOP','SHOP','$.PART','PART');
                 INSERT INTO LIVE VALUES(41,1,1,10,8),(40,1,1,11,9);",
            )?;
            for name in ["SHOP", "PART"] {
                history.key.push(name.into());
                d.slots.push(Slot {
                    nullable: false,
                    ..slot(name)
                });
            }
            combined(&[
                hash(&[&[9, 10, 42, 1, 1], &[8, 10, 41, 1, 1], &[9, 11, 40, 1, 1]]),
                hash(&[&[9, 10, 1, 2]]),
            ])
        };
        d.key = history.key.clone();
        d.key.push(history.revision.clone());
        let rows = if unit { 2u64 } else { 4 };
        raw.execute(
            "UPDATE _TQ_DRAFTS SET rows=?,content_hash=?",
            params![rows, digest],
        )?;
        plan.seal();
        let receipt = f.execute(bound(&f, plan.clone())?)?;
        assert_eq!(receipt.counters.inserted, rows);
        let cut = f.discover(plan.clone())?;
        let db = connection()?;
        db.execute("ATTACH ? AS dwh", [f.0.path.to_str().unwrap()])?;
        states::verify(&db, &receipt)?;
        let d = &plan.definition;
        plan.check_reads
            .push((d.address.clone(), vec![slot("VER")]));
        states::prepare(&db, &plan, d.history.as_ref().unwrap(), &cut)?;
        let latest = quote(&Stage::Latest(&d.address).name());
        let winners: (u64, u64) = db.query_row(
            &format!("SELECT count(*), count(VER) FROM {latest}"),
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        // The tombstone suppresses only (10,9), or the one Unit fact.
        assert_eq!(winners, if unit { (1, 0) } else { (3, 2) });
        db.execute(
            if unit {
                "UPDATE dwh.T_CHANGES SET key_revision=99 WHERE new_VER IS NULL"
            } else {
                "UPDATE dwh.T_CHANGES SET key_PART=99 WHERE new_VER IS NULL"
            },
            [],
        )?;
        assert!(states::verify(&db, &receipt).is_err());
    }
    Ok(())
}

#[test]
fn pair_and_field_diagnostics_identify_the_whole_key_without_payload() -> Result<()> {
    let (_, mut plan) = fixture()?;
    let d = &mut plan.definition;
    d.slots.extend([
        Slot {
            ty: "text".into(),
            nullable: false,
            ..slot("batch")
        },
        Slot {
            ty: "bool".into(),
            nullable: false,
            ..slot("version")
        },
    ]);
    d.history.as_mut().unwrap().key = vec!["batch".into(), "version".into(), "id".into()];
    d.key = vec![
        "batch".into(),
        "version".into(),
        "id".into(),
        "revision".into(),
    ];
    let db = connection()?;
    let long = "x".repeat(300);
    for sql in [
        format!("SELECT 1 pair_conflict, 'raw.S' source, '{long}' key_0, 0 key_1,
                 9007199254740993 key_2, 22 new_revision, 1 old_batch, 0 old_version, 2 new_batch, 1 new_version"),
        format!("SELECT 'missing V' violation, 1 new_VER, 22 new_revision, 'secret' new_V,
                 9007199254740993 new_id, 0 new_version, '{long}' new_batch"),
    ] {
        let error = jobs::check_row(&db, "test", &sql, &d.key, Some(d)).unwrap_err();
        let violation = &error.downcast_ref::<jobs::FailedCheck>().unwrap().violation;
        assert_eq!(violation.id, Some(vec![long.clone().into(),false.into(),9007199254740993_i64.into()]));
        assert_eq!(violation.revision, Some(22.into()));
        assert!(!violation.error.contains("secret"));
    }
    Ok(())
}
