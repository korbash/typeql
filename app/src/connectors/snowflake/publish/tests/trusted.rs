//! The announced number of rows is checked before a delivery is written. The
//! receipt fixes it afterwards, so a retry reads no rows.
use super::*;

#[test]
fn measure_only_counts_the_rows_of_the_batch() {
    for trusted in [true, false] {
        let base = Rc::new(Fixture::default()).db();
        let mut db = Db::mock(
            base.scope.clone(),
            Box::new(move |sql| {
                if sql.starts_with("SELECT COUNT(*) FROM") {
                    assert!(sql.contains(r#""raw"."S""#) && sql.contains(r#""_batch_id"=7"#));
                    return Ok(vec![row(&["23"])]);
                }
                assert!(sql.starts_with("DESCRIBE TABLE "), "{sql}");
                base.query(sql)
            }),
        );
        db.trusted = trusted;
        let definition = proposal().definition;
        assert_eq!(registry::measure(&db, &definition, 7).unwrap(), 23);
    }
}

#[test]
fn a_wrong_input_or_registry_layout_is_refused_before_counting() {
    for (table, changed) in [
        ("BATCHES", row(&["CONTENT_HASH", "VARCHAR", "COLUMN", "Y"])),
        ("S", row(&["params", "VARCHAR", "COLUMN", "Y"])),
        ("S", row(&["revision", INT, "COLUMN", "Y"])),
        ("S", row(&["version", "VARCHAR", "COLUMN", "N"])),
        ("S", row(&["id", "VARCHAR", "COLUMN", "N"])),
    ] {
        let base = Rc::new(Fixture::default()).db();
        let db = Db::mock(
            base.scope.clone(),
            Box::new(move |sql| {
                assert!(sql.starts_with("DESCRIBE TABLE "), "{sql}");
                let mut fields = base.query(sql)?;
                if sql.ends_with(&format!("{}", quote(table))) {
                    fields.retain(|c| c[0] != changed[0]);
                    fields.push(changed.clone());
                }
                Ok(fields)
            }),
        );
        assert!(registry::measure(&db, &proposal().definition, 1).is_err());
    }
}

#[test]
fn a_retry_uses_the_immutable_receipt_and_rejects_a_changed_request() {
    let mut original = record();
    original.batch = batch(1, 23);
    let body = serde_json::to_string(&original).unwrap();
    let mut db = Db::mock(
        proposal().request.scope.unwrap(),
        Box::new(move |sql| {
            if sql.starts_with("SELECT SOURCE,BATCH_ID") {
                return Ok(vec![row(&[SOURCE, "1", "false", "20123000000", "23"])]);
            }
            if sql.starts_with("SELECT BODY FROM _TQ_BATCH_LOG") {
                return Ok(vec![row(&[&body])]);
            }
            panic!("replay must not scan rows or modify state: {sql}")
        }),
    );
    db.trusted = true;
    let saved = registry::accepted(&db, SOURCE, 1).unwrap().unwrap();
    assert_eq!(saved, original);
    let same = wire(&original.batch);
    assert_eq!(
        replay(&db, &request(&same), saved.clone(), None).unwrap(),
        original.batch
    );
    for mutate in [
        |w: &mut PublishRequest| w.rows += 1,
        |w: &mut PublishRequest| w.breaking = true,
        |w: &mut PublishRequest| w.generation = "another".into(),
        |w: &mut PublishRequest| w.source = "raw.another".into(),
    ] {
        let mut changed = same.clone();
        mutate(&mut changed);
        assert!(replay(&db, &request(&changed), saved.clone(), None).is_err());
    }
}
