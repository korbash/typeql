//! The exhausted stream, not a row digest, fixes the delivery after
//! admission. Exercise both old and new wire forms without a live warehouse.
use super::*;

#[test]
fn measure_counts_each_part_without_reading_payloads_and_probes_omitted_tables() {
    for extra in [false, true] {
        let base = Rc::new(Fixture::default()).db();
        let mut db = Db::mock(
            base.scope.clone(),
            Box::new(move |sql| {
                assert!(!sql.contains("SHA2(") && !sql.contains("LISTAGG("));
                if sql.starts_with("SELECT 0 AS PART_INDEX") {
                    assert!(
                        !sql.contains("DIGEST")
                            && !sql.contains("GROUP BY")
                            && !sql.contains("ROW_NUMBER")
                    );
                    assert_eq!(sql.matches("COUNT(*)").count(), 3);
                    for name in ["T0", "T1", "unused"] {
                        assert!(
                            sql.contains(&format!(r#""raw"."{name}" WHERE "_batch_id"=1"#)),
                            "{sql}"
                        );
                    }
                    assert!(sql.contains("LIMIT 1"));
                    return Ok(vec![
                        row(&["0", "0"]),
                        row(&["1", "23"]),
                        row(&["2", if extra { "1" } else { "0" }]),
                    ]);
                }
                base.query(sql)
            }),
        );
        db.trusted = true;
        let mut receipt = record();
        let expected = receipt.batch.clone();
        let info = draft::measure(&db, &receipt.input.address, &mut receipt.batch).unwrap();
        assert_eq!(info.is_some(), !extra);
        if !extra {
            assert!(!request(&expected).matches(&receipt.batch));
            assert_eq!(receipt.batch.parts[1].rows, 23);
            assert!(receipt.batch.parts.iter().all(|p| p.content_hash.is_none()));
            assert!(!serde_json::to_string(&receipt)
                .unwrap()
                .contains("content_hash"));
        }
    }
}

#[test]
fn retry_uses_immutable_receipt_across_hash_migration_and_rejects_changed_parts() {
    for legacy in [true, false] {
        let mut original = record();
        original.batch.parts[1].rows = 23;
        if legacy {
            original.batch.parts[1].content_hash = Some("a".repeat(64));
        } else {
            original.batch.trust_counts();
        }
        let body = serde_json::to_string(&original).unwrap();
        let mut db = Db::mock(
            proposal().request.scope.unwrap(),
            Box::new(move |sql| {
                assert!(!sql.contains("CONTENT_HASH"));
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
        let saved = draft::get(&db, SOURCE, 1).unwrap().unwrap();
        original.batch.trust_counts();
        assert_eq!(saved, original);
        let batch = original.batch;
        assert_eq!(replay(&db, &request(&batch), &saved, None).unwrap(), batch);
        for mutate in [
            |b: &mut HistoryBatch| {
                b.parts.remove(0);
            },
            |b: &mut HistoryBatch| {
                b.parts[0].rows = 1;
                b.parts[1].rows -= 1;
            },
            |b: &mut HistoryBatch| b.parts[1].schema_version += 1,
            |b: &mut HistoryBatch| b.parts[1].version += 1,
            |b: &mut HistoryBatch| b.breaking = true,
        ] {
            let mut changed = batch.clone();
            mutate(&mut changed);
            assert!(replay(&db, &request(&changed), &saved, None).is_err());
        }
        let mut wrong = request(&batch);
        wrong.generation = "another";
        assert!(replay(&db, &wrong, &saved, None).is_err());
        wrong = request(&batch);
        wrong.source = "raw.another";
        assert!(replay(&db, &wrong, &saved, None).is_err());
    }
}

#[test]
fn trusted_layout_does_not_require_a_hash_column_and_guarded_stays_strict() {
    for trusted in [true, false] {
        let base = Rc::new(Fixture::default()).db();
        let mut db = Db::mock(
            base.scope.clone(),
            Box::new(move |sql| {
                if sql.starts_with("DESCRIBE TABLE ") && sql.contains("BATCHES") {
                    let mut fields = base.query(sql)?;
                    fields.retain(|c| c[0].as_deref() != Some("CONTENT_HASH"));
                    return Ok(fields);
                }
                base.query(sql)
            }),
        );
        db.trusted = trusted;
        let mut source = record();
        let measured = draft::measure(&db, &source.input.address, &mut source.batch);
        assert_eq!(measured.is_ok(), trusted);
        let definition = proposal().definition;
        let layouts = inputs::layouts(&definition, trusted).unwrap();
        let (_, columns) = layouts
            .iter()
            .find(|(a, _)| a == &definition.address.batches())
            .unwrap();
        assert_eq!(columns.contains_key("CONTENT_HASH"), !trusted);
    }
}
