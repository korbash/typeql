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
    // Pin both v1 encodings for the same declarations, including the
    // alternate serial key and the two distinct inverse predicates.
    let mut actual = Vec::new();
    let mut expected = Vec::new();
    for (m, read, refresh) in [
        (
            model(true)?,
            "40d284cc6566d5e58bd5123c3bb4a2cd28d4bc5133161c018ec0a257f51cd6df",
            "aa49229cc31f65050fc10cb1889c2589bde164de9983955c6aa08bb81450fa65",
        ),
        (
            source(None)?,
            "512af537d8521e47b7080fc4808a3a635cdf2c932121830e4fbe283b17e78c32",
            "750d81976a8e882cd5b523901f47639484d523297bd7478ca9734cf354551555",
        ),
        (
            source(Some("example"))?,
            "faa4671de10b2a2873df5b6d14610458f3349cda094aae41ac04768094f70a7c",
            "a788e058ffe2c24fa9e1d5548f2a1c6fa4e0cd42cfd075deef737f21c8f42e4b",
        ),
        (
            filtered(1)?,
            "32faafeac6a47298e4db116581695d2c823aa45e614119705c176c4bd041c409",
            "5bfd7e648d730c9ad8fd455562d4218ba65c112be85b9ca5e481bbb5d62d3ad7",
        ),
        (
            filtered(2)?,
            "d8da4130f5af1fc42a219e97324af74c305542901ddd7e582a69797e9e8a1e54",
            "c0ccc99ea3d00e201f99ee4ec053c546adb9a355443b6dcf8ddd2c6cf8da910d",
        ),
    ] {
        actual.push(m.population_fingerprints("orders.events")?);
        expected.push((read.to_owned(), refresh.to_owned()));
    }
    assert_eq!(actual, expected);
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
