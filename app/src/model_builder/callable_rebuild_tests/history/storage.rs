//! Publication is atomic. An invalid writer must never supply readable slots.
use super::*;

fn schema(model: &PublishedModel) -> Vec<Value> {
    model
        .schema()
        .unwrap()
        .into_iter()
        .map(|t| json!(t))
        .collect()
}

fn keys(table: &Value) -> BTreeSet<&str> {
    assert!(table["fields"].is_array(), "{table}");
    table["row_key"]["columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|column| column.as_str().unwrap())
        .collect()
}

#[test]
fn documented_intake_current_and_totals_publish_and_reopen() {
    let source = refresh().join("\n");
    let mut p = Project::new();
    p.write("shop.lua", Some(&source));
    for _ in 0..2 {
        let tables = schema(&accepted(&mut p));
        assert_eq!(tables.len(), 4, "{tables:?}");
        for (name, expected) in [
            ("USER_HISTORY", vec!["ID", "REV"]),
            ("DEAL_HISTORY", vec!["ID", "REV"]),
            ("DEALS", vec!["ID"]),
            ("BUYER_TOTALS", vec!["BUYER_ID"]),
        ] {
            let table = tables.iter().find(|t| t["table"] == name).unwrap();
            assert_eq!(keys(table), expected.into_iter().collect(), "{name}");
        }
        p.restart();
    }
}

#[test]
fn required_and_optional_buyer_share_the_same_reference_key() {
    let [source, _] = refresh();
    let (history, _) = source.split_once("local Deal = shop.Deal").unwrap();
    let mixed = history.replace(
        r#"for _, V in ipairs{V1, V2} do
    V:declare("buyer", identity.User)"#,
        r#"V1:declare("buyer", identity.User)
V2:declare("buyer", identity.User | nil)
for _, V in ipairs{V1, V2} do"#,
    );
    assert_ne!(mixed, history);
    let mut p = Project::new();
    p.write("shop.lua", Some(&mixed));
    let tables = schema(&accepted(&mut p));
    assert_eq!(tables.len(), 2);
    let deals = tables
        .iter()
        .find(|t| t["table"] == "DEAL_HISTORY")
        .unwrap();
    assert_eq!(keys(deals), BTreeSet::from(["ID", "REV"]));
    assert!(deals.to_string().contains("BUYER_ID"));
}

#[test]
fn history_requires_all_structural_roles_payload_and_reference_keys() {
    let [source, _] = refresh();
    let (history, _) = source.split_once("local Deal = shop.Deal").unwrap();
    let mut p = Project::new();
    p.write("shop.lua", Some(history));
    assert_eq!(schema(&accepted(&mut p)).len(), 2);
    for role in [
        "id",
        "revision",
        "version",
        "batch.generation",
        "batch.id",
        "buyer.id",
        "status",
        "amount",
    ] {
        let suffix = format!(" = H.{role}");
        let missing = history
            .lines()
            .filter(|line| !line.ends_with(&suffix))
            .collect::<Vec<_>>()
            .join("\n");
        p.write("shop.lua", Some(&missing));
        let tables = schema(&rejected(&mut p, "shop.lua", role));
        assert!(
            tables
                .iter()
                .all(|t| t["table"] != "DEAL_HISTORY" || t.get("fields").is_none()),
            "partial publication without {role}: {tables:?}"
        );
    }
    p.write("shop.lua", Some(history));
    assert_eq!(schema(&accepted(&mut p)).len(), 2);
}

#[test]
fn composite_id_keeps_all_roles_even_with_explicit_row_key() {
    let source = FAMILY.replace(
        "id=tq.Integer",
        "id=tq.product{tenant=tq.String,seq=tq.Integer}",
    ) + r#"
n.H=tq.one_of{D,V}
local H=n.H
local t=H:materialized_as{
    database="dwh", table="EVENTS", max_lag=tq.minutes(0),
    changes={input={database="raw",table="EVENTS"}}
}
t.OWNER=H.id.tenant
t.ITEM=H.id.seq
t.STAMP=H.revision
t.KIND=H.version
t.SERIES=H.batch.generation
t.BATCH=H.batch.id
n.Events=t
"#;
    let mut p = Project::new();
    p.write("schema.lua", Some(&source));
    let tables = schema(&accepted(&mut p));
    assert_eq!(keys(&tables[0]), BTreeSet::from(["OWNER", "ITEM", "STAMP"]));
    assert_eq!(tables[0]["max_lag"], 0);
    let broken = source
        .replace("t.OWNER=H.id.tenant", "")
        .replace("max_lag=", "key={'ITEM','STAMP'}, max_lag=");
    p.write("schema.lua", Some(&broken));
    rejected(&mut p, "schema.lua", "tenant");
}

#[test]
fn one_intake_per_family_even_at_distinct_addresses() {
    let [source, _] = refresh();
    let (users, _) = source.split_once("local H = history.Deal").unwrap();
    let (_, bindings) = users.split_once("local U = history.User").unwrap();
    let other = bindings
        .replace("USER_HISTORY", "USER_COPY")
        .replace("\"USERS\"", "\"USERS2\"");
    let mut p = Project::new();
    p.write("shop.lua", Some(users));
    accepted(&mut p);
    p.write("shop.lua", Some(&format!("{users}\n{other}")));
    let tables = schema(&rejected(&mut p, "shop.lua", "writer"));
    assert!(tables.iter().filter(|t| t.get("fields").is_some()).count() <= 1);
    p.write("shop.lua", Some(users));
    accepted(&mut p);
}
