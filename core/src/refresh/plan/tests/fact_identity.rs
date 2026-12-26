//! Use a real publication to cover the boundary between the declarations,
//! the plan fingerprint and the SQL that sees an untrusted delivery.
use super::*;
use rusqlite::Connection;
use serde_json::Value;

fn declaration(records: &[Value], name: &str) -> usize {
    records.iter().position(|r| r["ref"] == name).unwrap()
}

fn order_records(
    configure: impl Fn(&mut Value),
    declarations: impl FnOnce(&mut Vec<Value>),
) -> Result<PublishedModel> {
    model_with_records(true, false, configure, |records| {
        let at = declaration(records, "@typeql:events");
        let integer = records[declaration(records, "@typeql:id")]["returns"].clone();
        let location = records[at]["location"].clone();
        records.insert(at,json!({"kind":"field","ref":"@typeql:version","namespace":"shop","domain":"@typeql:d","name":"version","returns":integer,"location":location}));
        let at = declaration(records, "@typeql:events");
        records[at]["table"]["columns"]
            .as_array_mut()
            .unwrap()
            .push(json!({"name":"VERSION","value":{"reference":"@typeql:version"}}));
        declarations(records)
    })
}

/// Read the same selected metric on a filtered source and a derived copy.
/// The filter may either change population or narrow the ID itself.
fn filtered_keys(condition: Option<i64>, selected: &str) -> Result<(Definition, Definition)> {
    let m = order_records(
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
    m.with_reader(|store| {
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
    let (old_events, old) = filtered_keys(Some(3), "serial")?;
    let (new_events, new) = filtered_keys(Some(2), "serial")?;
    let (one_event, singleton) = filtered_keys(None, "serial")?;
    let (other_events, other) = filtered_keys(Some(3), "alternate")?;
    let key = |d: &Definition| d.slots.iter().find(|s| s.name == "ID").unwrap().clone();
    for source in [&old_events, &new_events, &one_event] {
        assert!(source.same_key_formula(&events, &key(source), &key(&events)));
    }
    assert!(!other_events.same_key_formula(&events, &key(&other_events), &key(&events)));
    assert_ne!(old.domain, new.domain);
    assert_ne!(key(&old).formula, key(&new).formula);
    for (a, b) in [(&new, &old), (&old, &base), (&base, &singleton)] {
        assert!(a.same_key_formula(b, &key(a), &key(b)));
        assert!(b.same_key_formula(a, &key(b), &key(a)));
    }
    assert!(!new.same_key_formula(&other, &key(&new), &key(&other)));
    Ok(())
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
fn conditional_columns_keep_their_carrier_when_a_read_is_narrowed() -> Result<()> {
    use crate::data_tests::TestRelation;
    use crate::semantic_plan::{identity::BuiltinKind, Type};

    let text = Type::builtin(BuiltinKind::String);
    let null = Type::builtin(BuiltinKind::Null);
    for (threshold, required) in [(Some(3), false), (None, false), (Some(1), true)] {
        let model = order_records(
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
        model.with_reader(|store| {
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
            Ok(())
        })?;
        let check = model
            .data_tests()?
            .into_iter()
            .find(|t| t.table == "orders.events" && t.check == "when")
            .unwrap()
            .sql
            .unwrap();
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TABLE ORDERS(ID,VERSION,AMOUNT,CURRENCY); INSERT INTO ORDERS VALUES(1,1,9,NULL)").unwrap();
        let invalid = || db.prepare(&check).unwrap().exists([]).unwrap();
        assert_eq!(invalid(), required);
        db.execute_batch("UPDATE ORDERS SET CURRENCY='USD'")
            .unwrap();
        assert_eq!(invalid(), !required);
    }
    Ok(())
}
