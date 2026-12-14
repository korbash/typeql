//! Use a real publication to cover the boundary between the declarations,
//! the plan fingerprint and the SQL that sees an untrusted delivery.
use super::*;
use rusqlite::Connection;
use serde_json::Value;
use typeql_protocol::refresh::FactContract;

fn declaration(records: &[Value], name: &str) -> usize {
    records.iter().position(|r| r["ref"] == name).unwrap()
}

fn identity(
    configure: impl Fn(&mut Value),
    declarations: impl FnOnce(&mut Vec<Value>),
) -> Result<FactContract> {
    let m = model_with_records(true, false, configure, declarations)?;
    let plan = m.refresh_plan(&request("events"))?;
    Ok(plan.definition.fact.unwrap())
}

/// Read the same selected metric on a filtered source and a derived copy.
/// The filter may either change population or narrow the ID itself.
fn filtered_keys(condition: Option<i64>, selected: &str) -> Result<(Definition, Definition)> {
    let m = model_with_records(
        true,
        false,
        |_| {},
        |records| {
            let at = declaration(records, "@typeql:events");
            let location = records[at]["location"].clone();
            let mut added = vec![
                json!({"kind":"call","ref":"@typeql:modern","callee":"@typeql:version",
                "method":"gte","arguments":[{"value":condition.unwrap_or(2)}],"location":location}),
                json!({"kind":"field","ref":"@typeql:discount","domain":"@typeql:d",
                "namespace":"shop","name":"discount","returns":{"$typeql_builtin":"Number"},
                "options":{"kind":"table","entries":{"s:when":{"reference":"@typeql:modern"}}},
                "location":location}),
            ];
            let (callee, method, value) = match condition {
                Some(_) => ("@typeql:discount", "gte", 0),
                None => ("@typeql:id", "eq", 17),
            };
            let mut other = records[declaration(records, "@typeql:id")].clone();
            other["name"] = json!("alternate");
            other["ref"] = json!("@typeql:other");
            added.push(other);
            added.extend([
                json!({"kind":"call","ref":"@typeql:test","callee":callee,
                "method":method,"arguments":[{"value":value}],"location":location}),
                json!({"kind":"call","ref":"@typeql:filtered","callee":"@typeql:d",
                "method":"filter","arguments":[{"reference":"@typeql:test"}],"location":location}),
                json!({"kind":"member","ref":"@typeql:selected","receiver":"@typeql:filtered",
                "name":selected,"scope":{"namespace":"shop"},"location":location}),
            ]);
            for table in ["@typeql:events", "@typeql:copy"] {
                let index = declaration(records, table);
                let table = &mut records[index]["table"];
                table["domain"] = json!("@typeql:filtered");
                table["columns"][0]["value"]["reference"] = json!("@typeql:selected");
                table["columns"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"name":"DISCOUNT","value":{"reference":"@typeql:discount"}}));
            }
            records.splice(at..at, added);
        },
    )?;
    m.with_reader(|store, _| {
        let tables = Tables::load(store, "orders.events")?;
        Ok((
            tables.target("orders.events")?.resolve(store)?.definition,
            tables.target("orders.copy")?.resolve(store)?.definition,
        ))
    })
}

#[test]
fn filtering_keeps_the_declared_id_and_its_carrier() -> Result<()> {
    let model = model(true)?;
    let base = model.refresh_plan(&request("copy"))?.definition;
    let events = model.refresh_plan(&request("events"))?.definition;
    let (old_events, old) = filtered_keys(Some(3), "id")?;
    let (new_events, new) = filtered_keys(Some(2), "id")?;
    let (one_event, singleton) = filtered_keys(None, "id")?;
    let (other_events, other) = filtered_keys(Some(3), "alternate")?;
    for source in [&old_events, &new_events, &one_event] {
        assert!(source.can_transfer_fact_history(&events));
        assert!(source.key_proof.is_none());
    }
    assert!(!other_events.can_transfer_fact_history(&events));
    let key = |d: &Definition| d.slots.iter().find(|s| s.name == "ID").unwrap().clone();
    assert_ne!(old.domain, new.domain);
    assert_ne!(key(&old).formula, key(&new).formula);
    for (a, b) in [(&new, &old), (&old, &base), (&base, &singleton)] {
        assert!(a.same_key_formula(b, &key(a), &key(b)));
        assert!(b.same_key_formula(a, &key(b), &key(a)));
    }
    assert!(!new.same_key_formula(&other, &key(&new), &key(&other)));
    Ok(())
}

fn closed_versions(records: &mut Vec<Value>) {
    versions(records, 1, 3)
}

fn versions(records: &mut Vec<Value>, first: i64, second: i64) {
    let index = declaration(records, "@typeql:version");
    let integer = records[index]["returns"].clone();
    records[index]["returns"] = json!("@typeql:versions");
    let literal = |v| json!({"dimension":{"$typeql_literal":{"dtype":integer,"value":v}}});
    records.insert(
        index,
        json!({
            "kind":"sdk","name":"set_operation","operator":"public_union","ref":"@typeql:versions",
            "left":literal(first),"right":literal(second)
        }),
    );
}

#[test]
fn arrival_identity_survives_storage_and_non_key_changes() -> Result<()> {
    let original = identity(|_| {}, |_| {})?;
    let revised = identity(
        |table| {
            table["storage"]["entries"]["s:table"]["value"] = json!("NEW_TABLE");
            let changes = &mut table["storage"]["entries"]["s:changes"]["entries"];
            changes["s:allow_delete"] = json!({"value":true});
            changes["s:input"]["entries"]["s:table"]["value"] = json!("NEW_FEED");
            let columns = table["columns"].as_array_mut().unwrap();
            let id = columns.iter_mut().find(|c| c["name"] == "ID").unwrap();
            id["name"] = json!("RENAMED_KEY");
            columns.push(json!({"name":"TAX","value":{"reference":"@typeql:tax"}}));
        },
        closed_versions,
    )?;
    assert_eq!(original.identity, revised.identity);
    for (name, field, value) in [
        ("@typeql:d", "name", json!("OtherOrder")),
        ("@typeql:id", "returns", json!({"$typeql_builtin":"String"})),
    ] {
        let changed = identity(
            |_| {},
            |records| {
                let at = declaration(records, name);
                records[at][field] = value;
            },
        )?;
        assert_ne!(original.identity, changed.identity, "{name}");
    }

    let composite = |first: &str, second: &str| {
        identity(
            |table| {
                table["columns"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"name":"TAX","value":{"reference":"@typeql:tax"}}));
                table["storage"]["entries"]["s:key"] = json!({"kind":"table","entries":{
                    "n:1":{"value":first},"n:2":{"value":second}
                }});
            },
            |_| {},
        )
    };
    let pair = composite("ID", "TAX")?;
    // Both physical layouts prove the same total inverse for Order.id.
    assert_eq!(pair.key, ["ID"]);
    assert_eq!(original.identity, pair.identity);
    assert_eq!(pair.identity, composite("TAX", "ID")?.identity);
    Ok(())
}

#[test]
fn conditional_columns_keep_their_carrier_when_a_read_is_narrowed() -> Result<()> {
    use crate::data_tests::TestRelation;
    use crate::semantic_plan::{identity::BuiltinKind, Type};

    let text = Type::builtin(BuiltinKind::String);
    let null = Type::builtin(BuiltinKind::Null);
    for (threshold, required) in [(Some(3), false), (None, false), (Some(1), true)] {
        let model = model_with_records(
            true,
            false,
            |table| {
                table["columns"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"name":"CURRENCY","value":{"reference":"@typeql:read"}}));
            },
            |records| {
                versions(records, 1, 2);
                let at = declaration(records, "@typeql:events");
                let location = records[at]["location"].clone();
                let mut fields = Vec::new();
                let condition = if let Some(version) = threshold {
                    fields.push(
                        json!({"kind":"call","ref":"@typeql:applies","callee":"@typeql:version",
                        "method":"gte","arguments":[{"value":version}],"location":location}),
                    );
                    json!({"reference":"@typeql:applies"})
                } else {
                    json!({"value":false})
                };
                fields.push(
                    json!({"kind":"field","ref":"@typeql:currency","domain":"@typeql:d",
                    "namespace":"shop","name":"currency","returns":{"$typeql_builtin":"String"},
                    "options":{"kind":"table","entries":{"s:when":condition}},"location":location}),
                );
                fields.push(
                    json!({"kind":"member","ref":"@typeql:read","receiver":"@typeql:d",
                    "name":"currency","scope":{"namespace":"shop"},"location":location}),
                );
                records.splice(at..at, fields);
            },
        )?;
        model.with_reader(|store, _| {
            let tables = Tables::load(store, "orders.events")?;
            let table = tables.target("orders.events")?;
            let target = table.resolve(store)?;
            let column = target
                .definition
                .slots
                .iter()
                .find(|s| s.name == "CURRENCY")
                .unwrap();
            assert_eq!(column.ty, "text");
            assert!(column.nullable);
            let rows = TestRelation::new(store, &table.binding, &table.representation)?;
            let slot = rows
                .equations
                .iter()
                .find(|e| e.label == "CURRENCY")
                .unwrap();
            assert_eq!(&slot.result, if required { &text } else { &null });
            assert_eq!(rows.columns["CURRENCY"], text.union(&null)?);
            assert!(rows.scalar(slot)?);
            let schema = refresh_input::Schema::for_source(
                store,
                &table.binding,
                &table.representation,
                &target.definition,
                &target.columns,
                "sqlite",
            )?;
            let checks = refresh_input::validate_state(&schema)?;
            let db = Connection::open_in_memory().unwrap();
            db.execute_batch(
                "
                CREATE TEMP TABLE _tq_old(ID,VERSION,INGESTED_AT,AMOUNT,CURRENCY);
                INSERT INTO _tq_old VALUES(1,1,'1970-01-01T00:00:20.000000000Z',9,NULL);
            ",
            )
            .unwrap();
            assert_eq!(rejected(&db, &checks), required);
            db.execute_batch("UPDATE _tq_old SET CURRENCY='USD'")
                .unwrap();
            assert_eq!(rejected(&db, &checks), !required);
            Ok(())
        })?;
    }
    Ok(())
}

fn conditional_model() -> Result<PublishedModel> {
    model_with_records(
        true,
        false,
        |table| {
            for name in ["FLAG", "DISCOUNT", "TIP"] {
                let reference = format!("@typeql:{}", name.to_lowercase());
                table["columns"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"name":name,"value":{"reference":reference}}));
            }
        },
        |records| {
            // Exercise the independent scalar refinement query as well.
            let amount = declaration(records, "@typeql:amount");
            let carrier = records[amount]["returns"].clone();
            records[amount]["returns"] = json!({"$typeql_literal":{"dtype":carrier,"value":9}});
            closed_versions(records);
            let at = declaration(records, "@typeql:events");
            let location = records[at]["location"].clone();
            let when = json!({"kind":"table","entries":{"s:when":{"reference":"@typeql:applies"}}});
            records.splice(at..at, [
                json!({"kind":"sdk","name":"set_operation","operator":"public_union",
                    "ref":"@typeql:nullable","left":{"dimension":{"$typeql_builtin":"Number"}},
                    "right":{"dimension":{"$typeql_builtin":"Null"}}}),
                json!({"kind":"field","ref":"@typeql:flag","domain":"@typeql:d","namespace":"shop",
                    "name":"flag","returns":"@typeql:nullable","location":location}),
                json!({"kind":"call","ref":"@typeql:applies","callee":"@typeql:flag",
                    "method":"gte","arguments":[{"value":2}],"location":location}),
                json!({"kind":"field","ref":"@typeql:discount","domain":"@typeql:d","namespace":"shop",
                    "name":"discount","returns":{"$typeql_builtin":"Number"},"options":when,
                    "location":location}),
                json!({"kind":"field","ref":"@typeql:tip","domain":"@typeql:d","namespace":"shop",
                    "name":"tip","returns":"@typeql:nullable","options":when,"location":location}),
            ]);
        },
    )
}

fn rejected(db: &Connection, jobs: &[Job]) -> bool {
    for job in jobs {
        if job.role == JobRole::Check && db.prepare(&job.sql).unwrap().exists([]).unwrap() {
            return true;
        }
    }
    false
}

#[test]
fn repeated_equations_must_agree_even_before_delta_folding() -> Result<()> {
    let m = model_with_records(
        true,
        false,
        |table| {
            table["columns"].as_array_mut().unwrap().extend([
                json!({"name":"MEMO","value":{"reference":"@typeql:memo"}}),
                json!({"name":"ANOTHER","value":{"reference":"@typeql:memo"}}),
            ]);
        },
        |records| {
            let at = declaration(records, "@typeql:events");
            let location = records[at]["location"].clone();
            records.splice(at..at, [
                json!({"kind":"sdk","name":"set_operation","operator":"public_union",
                    "ref":"@typeql:maybe","left":{"dimension":{"$typeql_builtin":"String"}},
                    "right":{"dimension":{"$typeql_builtin":"Null"}}}),
                json!({"kind":"field","ref":"@typeql:memo","domain":"@typeql:d","namespace":"shop",
                    "name":"memo","returns":"@typeql:maybe","location":location}),
            ]);
        },
    )?;
    m.with_reader(|store, _| {
        let tables = Tables::load(store, "orders.events")?;
        let table = tables.target("orders.events")?;
        let target = table.resolve(store)?;
        let schema = refresh_input::Schema::for_source(
            store, &table.binding, &table.representation, &target.definition, &target.columns, "sqlite",
        )?;
        let batch = Batch {
            batch_id: 7, kind: BatchKind::Delta, rows: 2, breaking: true,
            published_at: 20, published_at_nanos: 0,
            schema_version: Some(1), format: Some("mapped".into()), fingerprint: "stamp".into(),
        };
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("
            CREATE TEMP TABLE _tq_old(ID,VERSION,INGESTED_AT,AMOUNT,MEMO,ANOTHER);
            INSERT INTO _tq_old VALUES(17,1,'1970-01-01T00:00:10.000000000Z',9,'x','x');
            CREATE TEMP TABLE _tq_delivery_7(_batch_id,_seq,_op,ID,VERSION,INGESTED_AT,AMOUNT,MEMO,ANOTHER);
            INSERT INTO _tq_delivery_7 VALUES
                (7,1,'update',17,1,'1970-01-01T00:00:10.000000000Z',9,'x',NULL),
                (7,2,'update',17,1,'1970-01-01T00:00:10.000000000Z',9,NULL,NULL);
        ").unwrap();
        let jobs = refresh_input::ingest(&schema, &batch, None)?;
        assert!(rejected(&db, &jobs));
        db.execute_batch("UPDATE _tq_delivery_7 SET ANOTHER='x' WHERE _seq=1").unwrap();
        assert!(!rejected(&db, &jobs));
        db.execute_batch("UPDATE _tq_delivery_7 SET ANOTHER='y' WHERE _seq=1").unwrap();
        assert!(rejected(&db, &jobs));
        db.execute_batch("UPDATE _tq_delivery_7 SET _op='delete' WHERE _seq=1").unwrap();
        assert!(!rejected(&db, &jobs));
        let state = refresh_input::validate_state(&schema)?;
        assert!(!rejected(&db, &state));
        db.execute_batch("UPDATE _tq_old SET ANOTHER=NULL").unwrap();
        assert!(rejected(&db, &state));
        Ok(())
    })
}

#[test]
fn reset_compares_preserved_slots_but_writes_a_fresh_snapshot() -> Result<()> {
    let m = model_with_bindings(true, false, |t| {
        // The new generation uses a different physical key. Its ID is
        // still the proven logical identity, so transitions follow ID.
        t["storage"]["entries"]["s:key"] = json!({"kind":"table","entries":{
            "n:1":{"value":"TAX"}
        }});
        t["storage"]["entries"]["s:changes"]["entries"]
            .as_object_mut()
            .unwrap()
            .remove("s:mutable");
        t["columns"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":"TAX","value":{"reference":"@typeql:tax"}}));
    })?;
    m.with_reader(|store, _| {
        let tables = Tables::load(store, "orders.events")?;
        let table = tables.target("orders.events")?;
        let target = table.resolve(store)?;
        let schema = refresh_input::Schema::for_source(
            store,
            &table.binding,
            &table.representation,
            &target.definition,
            &target.columns,
            "sqlite",
        )?;
        assert_eq!(target.definition.key, ["TAX"]);
        assert_eq!(target.definition.fact.as_ref().unwrap().key, ["ID"]);
        let mut old = target.definition.clone();
        let fact = old.fact.as_mut().unwrap();
        old.key = vec!["OLD_ID".into()];
        fact.key = vec!["OLD_ID".into()];
        old.slots.retain(|s| s.name != "TAX");
        fact.properties.remove("TAX");
        fact.declarations.remove("TAX");
        for slot in &mut old.slots {
            let old_name = format!("OLD_{}", slot.name);
            if let Some(property) = fact.properties.remove(&slot.name) {
                fact.properties.insert(old_name.clone(), property);
            }
            if let Some(declaration) = fact.declarations.remove(&slot.name) {
                fact.declarations.insert(old_name.clone(), declaration);
            }
            slot.name = old_name;
            slot.formula.push_str("_prior");
        }
        fact.version = "OLD_VERSION".into();
        fact.ingested_at = "OLD_INGESTED_AT".into();
        let mut batch = Batch {
            batch_id: 1,
            kind: BatchKind::Snapshot,
            rows: 1,
            breaking: false,
            published_at: 20,
            published_at_nanos: 0,
            schema_version: Some(1),
            format: Some("mapped".into()),
            fingerprint: "stamp".into(),
        };
        let before = typeql_protocol::refresh::Stage::Before(&old.address).name();
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(&format!(
            "
            CREATE TEMP TABLE _tq_old(ID,VERSION,INGESTED_AT,AMOUNT,TAX);
            CREATE TEMP TABLE _tq_delivery_1(_batch_id,_seq,_op,ID,VERSION,INGESTED_AT,AMOUNT,TAX);
            CREATE TEMP TABLE {before}(OLD_ID,OLD_VERSION,OLD_INGESTED_AT,OLD_AMOUNT);
            INSERT INTO {before} VALUES (17,1,'1970-01-01T00:00:10.000000000Z',9);
            INSERT INTO _tq_delivery_1 VALUES
                (1,1,'update',17,1,'1970-01-01T00:00:10.000000000Z',9,42);
        "
        ))
        .unwrap();
        let jobs = refresh_input::ingest(&schema, &batch, Some(&old))?;
        assert!(!rejected(&db, &jobs));
        let patch = &jobs.last().unwrap().sql;
        assert!(!patch.contains(&before));
        assert!(db
            .prepare(&format!(
                "SELECT 1 FROM ({patch})
            WHERE NOT was_present AND is_present AND write_TAX AND new_TAX=42"
            ))
            .unwrap()
            .exists([])
            .unwrap());
        for assignments in ["VERSION=2", "VERSION=1, AMOUNT=10", "AMOUNT=9, ID=18"] {
            db.execute_batch(&format!("UPDATE _tq_delivery_1 SET {assignments}"))
                .unwrap();
            assert!(rejected(&db, &jobs), "{assignments}");
        }
        let mut unrelated = old.clone();
        unrelated.fact.as_mut().unwrap().identity.push_str("_other");
        let jobs = refresh_input::ingest(&schema, &batch, Some(&unrelated))?;
        assert!(jobs.iter().all(|job| !job.sql.contains(&before)));
        assert!(!rejected(&db, &jobs));
        let amount = old.slots.iter().find(|s| s.name == "OLD_AMOUNT").unwrap();
        let mut alias = amount.clone();
        alias.name = "OTHER_AMOUNT".into();
        alias.formula.push_str("_ambiguous");
        old.slots.push(alias);
        let properties = &mut old.fact.as_mut().unwrap().properties;
        properties.insert("OTHER_AMOUNT".into(), properties["OLD_AMOUNT"].clone());
        assert!(refresh_input::ingest(&schema, &batch, Some(&old))
            .unwrap_err()
            .to_string()
            .contains("breaking"));
        batch.breaking = true;
        let jobs = refresh_input::ingest(&schema, &batch, Some(&old))?;
        assert!(jobs.iter().all(|job| !job.sql.contains(&before)));
        assert!(!rejected(&db, &jobs));
        db.execute_batch("UPDATE _tq_delivery_1 SET VERSION=0")
            .unwrap();
        assert!(rejected(&db, &jobs));
        Ok(())
    })
}

#[test]
fn staged_rows_and_state_use_the_same_unmasked_fact_predicate() -> Result<()> {
    conditional_model()?.with_reader(|store, _| {
        let tables = Tables::load(store, "orders.events")?;
        let table = tables.target("orders.events")?;
        let target = table.resolve(store)?;
        let schema = |dialect| refresh_input::Schema::for_source(
            store, &table.binding, &table.representation, &target.definition, &target.columns, dialect
        );
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("
            CREATE TEMP TABLE _tq_old(ID,VERSION,INGESTED_AT,AMOUNT,FLAG,DISCOUNT,TIP);
            CREATE TEMP TABLE _tq_delivery_7(_batch_id,_seq,_op,ID,VERSION,INGESTED_AT,AMOUNT,FLAG,DISCOUNT,TIP);
        ").unwrap();
        let sqlite = schema("sqlite")?;
        let state = refresh_input::validate_state(&sqlite)?;
        for kind in [BatchKind::Delta, BatchKind::Snapshot] {
            let batch = Batch {
                batch_id: 7, kind, rows: 2, breaking: true, published_at: 20,
                published_at_nanos: 0, schema_version: Some(1), format: Some("mapped".into()),
                fingerprint: "stamp".into(),
            };
            let jobs = refresh_input::ingest(&sqlite, &batch, None)?;
            let portable = refresh_input::ingest(&schema("snowflake")?, &batch, None)?;
            assert_eq!(jobs.len(), portable.len());
            assert!(portable.iter().all(|job| job.sql.contains("_tq_delivery_7")));
            assert!(jobs.iter().any(|job| job.id == "batch_7_promises"));
            assert!(matches!(jobs.last().unwrap().role, JobRole::Patch { batch: Some(7) }));
            let id = if kind == BatchKind::Delta { 1 } else { 2 };
            // The final update is valid. In a delta it would hide a bad
            // first update on the same key if checked after normalization.
            for (values, bad) in [
                ("1,NULL,NULL,NULL", false),
                ("3,2,0,NULL", false),
                ("3,3,7,0", false),
                ("3,3,NULL,1", true),
                ("1,1,0,NULL", true),
                ("1,NULL,NULL,0", true),
                ("1,NULL,0,NULL", true),
                ("0,2,0,1", true),
                ("2,2,0,1", true),
                ("3.0,2,0,1", true),
                ("'3',2,0,1", true),
                ("NULL,2,0,1", true),
            ] {
                db.execute_batch(&format!("
                    DELETE FROM _tq_old;
                    DELETE FROM _tq_delivery_7;
                    INSERT INTO _tq_old(ID,INGESTED_AT,AMOUNT,VERSION,FLAG,DISCOUNT,TIP)
                        VALUES (1,'1970-01-01T00:00:20.000000000Z',9,{values});
                    INSERT INTO _tq_delivery_7 SELECT 7,1,'update',* FROM _tq_old;
                    INSERT INTO _tq_delivery_7 VALUES
                        (7,2,'update',{id},3,'1970-01-01T00:00:20.000000000Z',9,2,0,NULL);
                ")).unwrap();
                assert_eq!(rejected(&db, &state), bad, "state {values}");
                assert_eq!(rejected(&db, &jobs), bad, "{kind:?} {values}");
            }
            db.execute_batch("
                UPDATE _tq_old SET VERSION=3,AMOUNT=8;
                UPDATE _tq_delivery_7 SET VERSION=3,AMOUNT=8 WHERE _seq=1;
            ").unwrap();
            assert!(rejected(&db, &state));
            assert!(rejected(&db, &jobs));
            db.execute_batch("UPDATE _tq_delivery_7 SET _op='delete',INGESTED_AT=NULL,
                AMOUNT=NULL,DISCOUNT='ignored' WHERE _seq=1").unwrap();
            assert_eq!(rejected(&db, &jobs), kind == BatchKind::Snapshot);
            db.execute_batch("
                DELETE FROM _tq_old;
                UPDATE _tq_delivery_7 SET _op='update',INGESTED_AT='1970-01-01T00:00:20.000000000Z',
                    AMOUNT=9,VERSION=1,FLAG=NULL,DISCOUNT=NULL,TIP=NULL WHERE _seq=1;
            ").unwrap();
            assert!(!rejected(&db, &jobs));
            let patch = &jobs.last().unwrap().sql;
            let accepted: i64 = db.query_row(&format!("
                SELECT count(*) FROM ({patch})
                WHERE is_present AND new_INGESTED_AT='1970-01-01T00:00:20.000000000Z'"),
                [], |row| row.get(0)
            ).unwrap();
            assert_eq!(accepted, id);
        }
        Ok(())
    })
}
