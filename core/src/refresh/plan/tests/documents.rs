//! Equal product types are not evidence of equal physical JSON layouts.
use super::*;

#[test]
fn json_role_keys_change_a_managed_slot_and_recheck_the_alias() -> Result<()> {
    fn target(output: &str, alias: &str) -> Result<Target> {
        let model = model_with_records(
            true,
            false,
            |_| {},
            |records| {
                let idx = records
                    .iter()
                    .position(|r| r["ref"] == "@typeql:amount")
                    .unwrap();
                let location = records[idx]["location"].clone();
                records[idx]["returns"] = json!("@typeql:payload");
                records.insert(
                    idx,
                    json!({"kind":"sdk", "name":"named_product", "ref":"@typeql:payload",
                    "location":location, "fields":{"kind":"table", "entries":{
                        "s:serial":{"dimension":{"$typeql_builtin":"String"}}
                    }}}),
                );
                for record in records.iter_mut().filter(|r| r["kind"] == "export") {
                    let is_reader = record["name"] == "copy";
                    let opts = &mut record["table"]["storage"]["entries"];
                    if is_reader {
                        opts.as_object_mut().unwrap().remove("s:refresh");
                        opts["s:table"]["value"] = json!("ORDERS");
                    }
                    let key = if is_reader { alias } else { output };
                    opts["s:json"] = json!({"kind":"table", "entries":{
                        "s:AMOUNT":{"kind":"table", "entries":{
                            "s:keys":{"kind":"table", "entries":{"s:serial":{"value":key}}}
                        }}
                    }});
                }
            },
        )?;
        model.with_reader(|store| {
            let tables = Tables::load_for(store, "orders.events", "sqlite")?;
            tables
                .target("orders.events")?
                .resolve_for(store, "sqlite", &tables)
        })
    }

    let initial = target("id", "id")?;
    assert!(initial.reader_check.is_none());
    let changed = target("id", "other")?;
    let probe = changed.reader_check.as_ref().unwrap();
    assert_eq!(probe.id, "read_contracts");
    assert!(probe.sql.contains("$.other"), "{}", probe.sql);
    assert_ne!(initial.definition.contract, changed.definition.contract);
    assert_eq!(initial.definition.slots, changed.definition.slots);
    let revised = target("other", "other")?;
    assert!(revised.reader_check.is_none());
    assert_ne!(initial.definition.slots, revised.definition.slots);
    Ok(())
}
