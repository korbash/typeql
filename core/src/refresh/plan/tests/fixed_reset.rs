//! A literal tenant and a stored tenant occupy the same role across resets.
use super::*;
use rusqlite::{Connection, OptionalExtension};
use typeql_protocol::refresh::Stage;

fn source(tenant: Option<&str>) -> Result<PublishedModel> {
    model_with_records(
        true,
        false,
        |table| {
            table["columns"][0]["value"]["reference"] = json!("@typeql:number");
            if tenant.is_some() {
                table["domain"] = json!("@typeql:filtered");
            } else {
                table["columns"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"name":"TENANT","value":{"reference":"@typeql:tenant"}}));
            }
        },
        |records| {
            records.retain(|r| r["ref"] != "@typeql:copy");
            let id = records
                .iter()
                .position(|r| r["ref"] == "@typeql:id")
                .unwrap();
            let location = records[id]["location"].clone();
            let integer = records[id]["returns"].clone();
            records[id]["returns"] = json!("@typeql:tuple");
            records.insert(id, json!({"kind":"sdk","name":"named_product","ref":"@typeql:tuple",
                "location":location,"fields":{"kind":"table","entries":{
                    "s:number":{"dimension":integer},"s:tenant":{"dimension":{"$typeql_builtin":"String"}}
                }}}));
            let mut roles = vec![];
            for name in ["number", "tenant"] {
                roles.push(
                    json!({"kind":"member","ref":format!("@typeql:{name}"),"receiver":"@typeql:id",
                    "name":name,"scope":{"namespace":"shop"},"location":location}),
                );
            }
            if let Some(value) = tenant {
                roles.extend([
                    json!({"kind":"call","ref":"@typeql:test","callee":"@typeql:tenant",
                        "method":"eq","arguments":[{"value":value}],"location":location}),
                    json!({"kind":"call","ref":"@typeql:filtered","callee":"@typeql:d",
                        "method":"filter","arguments":[{"reference":"@typeql:test"}],"location":location}),
                ]);
            }
            let table = records
                .iter()
                .position(|r| r["ref"] == "@typeql:events")
                .unwrap();
            records.splice(table..table, roles);
        },
    )
}

fn transition(
    old: Option<&str>,
    new: Option<&str>,
    stored: &str,
    version: u32,
) -> Result<Option<String>> {
    let prior = source(old)?.with_reader(|store, _| {
        let tables = Tables::load(store, "orders.events")?;
        Ok(tables.target("orders.events")?.resolve(store)?.definition)
    })?;
    source(new)?.with_reader(|store, _| {
        let tables = Tables::load(store, "orders.events")?;
        let table = tables.target("orders.events")?;
        let target = table.resolve(store)?;
        assert!(target.definition.can_transfer_fact_history(&prior));
        let schema = refresh_input::Schema::for_source(
            store, &table.binding, &table.representation, &target.definition, &target.columns, "sqlite",
        )?;
        let batch = Batch {
            batch_id: 1, kind: BatchKind::Snapshot, rows: 1, breaking: false,
            published_at: 20, published_at_nanos: 0,
            schema_version: Some(1), format: Some("mapped".into()), fingerprint: "stamp".into(),
        };
        let jobs = refresh_input::ingest(&schema, &batch, Some(&prior))?;
        let check = jobs.iter().find(|job| job.id.ends_with("_transitions")).unwrap();
        let db = Connection::open_in_memory().unwrap();
        let before = Stage::Before(&prior.address).name();
        let delivery = Stage::Delivery(1).name();
        for (relation, header, values, tenant, revision) in [
            (before, "", "", old, 1),
            (delivery, "_batch_id,_seq,_op,", "1,1,'update',", new, version),
        ] {
            let column = if tenant.is_none() { ",TENANT" } else { "" };
            let value = if tenant.is_none() { ",?1" } else { "" };
            db.execute_batch(&format!(
                "CREATE TEMP TABLE {relation}({header}ID,VERSION,INGESTED_AT,AMOUNT{column})"
            )).unwrap();
            db.execute(&format!(
                "INSERT INTO {relation} VALUES({values}17,{revision},'1970-01-01T00:00:10.000000000Z',9{value})"
            ), rusqlite::params_from_iter(tenant.is_none().then_some(stored))).unwrap();
        }
        Ok(db.query_row(&check.sql, [], |row| row.get(0)).optional().unwrap())
    })
}

#[test]
fn resets_compare_both_directions_of_a_fixed_key_role() -> Result<()> {
    let a = "A'\0tenant";
    for (old, new) in [(Some(a), None), (None, Some(a))] {
        assert_eq!(transition(old, new, a, 1)?, None);
        assert_eq!(
            transition(old, new, a, 2)?.as_deref(),
            Some("immutable VERSION")
        );
        assert_eq!(
            transition(old, new, "B", 1)?.as_deref(),
            Some("delete forbidden")
        );
    }
    assert_eq!(
        transition(Some(a), Some("B"), "", 1)?.as_deref(),
        Some("delete forbidden")
    );
    Ok(())
}
