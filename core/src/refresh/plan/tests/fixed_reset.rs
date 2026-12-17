//! A literal tenant and a stored tenant occupy the same role across resets.
use super::*;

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

fn definition(tenant: Option<&str>) -> Result<Definition> {
    source(tenant)?.with_reader(|store| {
        let tables = Tables::load(store, "orders.events")?;
        Ok(tables.target("orders.events")?.resolve(store)?.definition)
    })
}
#[test]
fn resets_compare_both_directions_of_a_fixed_key_role() -> Result<()> {
    let a = "A'\0tenant";
    for (old, new, same) in [
        (Some(a), None, false),
        (None, Some(a), false),
        (Some(a), Some("B"), false),
        (Some(a), Some(a), true),
        (None, None, true),
    ] {
        let prior = definition(old)?;
        let next = definition(new)?;
        assert_eq!(prior.same_row_key(&next), same);
        assert_eq!(prior.fixed_key_role.is_some(), old.is_some());
        let mut d = binding(&ordinary("A", "B", false)?.refresh_plan(&request("copy"))?);
        d.intervals.clear();
        d.previous = Some(RefreshReceipt {
            history: None,
            version: VERSION,
            plan_id: "previous".into(),
            scope: d.scope.clone(),
            publication: Position {
                address: prior.address.clone(),
                generation: "A".into(),
                version: 1,
            },
            definition: prior,
            read_equations: vec![],
            order_independent: false,
            predecessor: None,
            positions: vec![],
            ancestors: vec![],
            breaking: false,
            completed_at: 10,
            counters: Default::default(),
            results: vec![],
        });
        let decision = migration::decide(&next, Some(&d), true, false, &[])?;
        assert_eq!(
            decision.action,
            if same { Action::Full } else { Action::Reset }
        );
    }
    Ok(())
}
