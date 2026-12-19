//! A literal tenant and a stored tenant occupy the same role across resets.
use super::*;

#[test]
fn population_fingerprints_preserve_both_encodings() -> Result<()> {
    let filtered = |bound: i32| {
        model_with_records(
            true,
            false,
            |table| {
                table["storage"]["entries"]
                    .as_object_mut()
                    .unwrap()
                    .remove("s:refresh");
                table["row_inverse"] = json!([{"reference":"@typeql:filter"}]);
            },
            |records| {
                let idx = records
                    .iter()
                    .position(|v| v["ref"] == "@typeql:events")
                    .unwrap();
                let location = records[idx]["location"].clone();
                records.insert(idx, json!({"kind":"call","ref":"@typeql:filter","callee":"@typeql:id",
                    "method":"gte","arguments":[{"value":bound}],"location":location}));
            },
        )
    };
    // The deployed manifest and the receipt each have a persistent v1
    // encoding. These pairs were captured before sharing their key inputs.
    for (m, read, refresh) in [
        (
            model(true)?,
            "4a3d85bea82107a68fb85f27a5637a82f4e7834758f0d46494bb81e13245f27d",
            "0136735e55b5cb88f40bbe4c99eb8f2bbc6fff33605ec0e2be14401c0446df44",
        ),
        (
            source(None)?,
            "d9a0aa1998876da588d26ef10a8083bc8c2b9a216ad1bd6d286f4de299395aa5",
            "9bc9ac709ecb383ad0850ce760acdbdc65d23e4e20d386973cc0494df965328b",
        ),
        (
            source(Some("example"))?,
            "718aff5669b46cd6c99059bd0aacb7bfa9709523401dd387306e9766963ce800",
            "5932400633cf2941ee32fa4425715a72c0f7f4223e2405ce8505021b46637bff",
        ),
        (
            filtered(1)?,
            "3cbf50a9c7bd80b334455b1926266ee5d6755056a483fe904b51b7a241802ae4",
            "1831c4b2a39b28e6ed04c09007480f15f58c44143b349c16f2c55f3b5353a634",
        ),
        (
            filtered(2)?,
            "886be425281350113ba85d614f647992a86007c5f0113e27388b87e123238849",
            "9aca62107ee5b15ddd8e188c128f3ebba270a623b8584d07da9e58b1e5a387a8",
        ),
    ] {
        let (population, membership) = m.population_fingerprints("orders.events")?;
        assert_eq!(population, read);
        assert_eq!(membership, refresh);
    }
    Ok(())
}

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
