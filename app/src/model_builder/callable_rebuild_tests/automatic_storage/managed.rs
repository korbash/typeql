//! Exercise the real Lua declaration bridge, publication and saved-name wave.
use super::*;

const DEALS_AND_TOTALS: &str = r#"
local shop = tq.namespace("shop")
local dwh = tq.namespace("dwh")
tq.use(shop)
tq.set_default_namespace(shop)

shop.User = tq.dimension()
local User = shop.User
User:declare("id", tq.Integer, {inverse = true})
User:declare("version", tq.Integer)
User:declare("ingested_at", tq.Time)

local users = User:materialized_as {
    database = "dwh", table = "USERS",
    changes = {input = {database = "raw", table = "USERS"}},
}
users.ID = User.id
users.VERSION = User.version
users.INGESTED_AT = User.ingested_at
dwh.USERS = users

shop.Deal = tq.dimension()
local Deal = shop.Deal
Deal:declare("id", tq.Integer, {inverse = true})
Deal:declare("version", tq.Integer)
Deal:declare("ingested_at", tq.Time)
Deal:declare("buyer", User)
Deal:declare("amount", tq.Number | nil)
Deal:declare("status", tq.String)

local deals = Deal:materialized_as {
    database = "dwh", table = "DEALS",
    changes = {
        input = {database = "raw", table = "DEALS"},
        allow_delete = false,
        mutable = {
            AMOUNT = true,
            STATUS = {
                pending = {"paid", "cancelled"},
                paid = {"refunded"},
                cancelled = {},
                refunded = {},
            },
        },
    },
}
deals.ID       = Deal.id
deals.BUYER_ID = Deal.buyer.id
deals.AMOUNT   = Deal.amount
deals.STATUS   = Deal.status
deals.VERSION = Deal.version
deals.INGESTED_AT = Deal.ingested_at
dwh.DEALS = deals
local Paid = Deal:filter(Deal.status:eq("paid"))
local key = Paid.buyer.id
local Buyers = key:image{"buyer_id"}
Buyers.total = Paid.amount:sum{by = key}
Buyers.deals = Paid:count{by = key}
shop.PayingBuyers = Buyers

local totals = shop.PayingBuyers:materialized_as {
    database = "dwh", table = "BUYER_TOTALS",
    refresh = {mode = "incremental", every = tq.hours(1)},
}
totals.BUYER_ID = shop.PayingBuyers.buyer_id
totals.TOTAL    = shop.PayingBuyers.total
totals.DEALS    = shop.PayingBuyers.deals
dwh.BUYER_TOTALS = totals
"#;

#[test]
fn schema_policy_is_per_source_and_survives_reopen() {
    use typeql_protocol::refresh::{AccessScope, RefreshRequest, SchemaPolicy};

    let mut p = Project::new();
    let model = DEALS_AND_TOTALS.replace("allow_delete = false,", "on_schema_change = 'stop',")
        + r#"
local count = tq.Unit:materialized_as{
    database='dwh', table='COUNTS',
    changes={input={database='raw',table='COUNTS'},on_schema_change='stop'}
}
count.COUNT = Deal:count()
dwh.COUNTS = count
"#;
    p.write("shop.lua", Some(&model));
    for _ in 0..2 {
        let published = build(&mut p);
        let errors = published.checked_diagnostics(None).unwrap();
        assert!(errors.is_empty(), "{errors:?}");
        for (target, policy) in [
            ("dwh.DEALS", SchemaPolicy::Stop),
            ("dwh.USERS", SchemaPolicy::Compatible),
            ("dwh.BUYER_TOTALS", SchemaPolicy::Compatible),
            ("dwh.COUNTS", SchemaPolicy::Stop),
        ] {
            let request = RefreshRequest {
                target: target.into(),
                scope: Some(AccessScope {
                    connection: "fixture".into(),
                    role: "writer".into(),
                    policy: "shop".into(),
                }),
                dialect: "sqlite".into(),
                full: false,
                reset: false,
                discovery: None,
            };
            let plan = published.refresh_plan(&request).unwrap();
            assert_eq!(plan.definition.on_schema_change, policy, "{target}");
        }
        drop(published);
        p.restart();
    }
}

#[test]
fn deliveries_and_incremental_buyer_totals_publish_together_and_reopen() {
    let mut p = Project::new();
    p.write("shop.lua", Some(DEALS_AND_TOTALS));
    for _ in 0..2 {
        let model = build(&mut p);
        let errors = model.checked_diagnostics(None).unwrap();
        assert!(errors.is_empty(), "{errors:?}");
        let tables = json!(model.schema().unwrap());
        assert_eq!(tables.as_array().unwrap().len(), 3);
        for (index, key) in ["BUYER_ID", "ID", "ID"].iter().enumerate() {
            assert_eq!(
                tables[index]["row_key"]["columns"],
                json!([key]),
                "{tables}"
            );
            assert!(tables[index].get("max_lag").is_none());
        }
        drop(model);
        p.restart();
    }
}

// Keep the sales projection (id, amount) the same across all fill modes.
// The physical writer also binds the two properties declared in intake.
fn managed_schema() -> String {
    format!(
        r#"{SCHEMA}
local intake = n.Deal:with_namespace(tq.namespace('intake'))
intake:declare('version', tq.Integer)
intake:declare('ingested_at', tq.Time)
"#
    )
}

const FACT_BINDINGS: &str = r#"
local intake = d:with_namespace(tq.namespace('intake'))
a.VERSION = intake.version
a.INGESTED_AT = intake.ingested_at
"#;

fn table(options: &str, body: &str) -> String {
    format!(
        r#"
local d = tq.use('sales').Deal
local w = tq.namespace('warehouse')
local a = d:materialized_as{{database='fixture', table='STATE', {options}}}
{body}
{FACT_BINDINGS}
w.State = a
"#
    )
}

const BINDINGS: &str = "a.ID=d.id; a.AMOUNT=d.amount";
const INPUT: &str = "input={database='raw',table='SOURCE'}";

fn rejected_table(p: &mut Project, options: &str, body: &str, expected: &str) {
    rejected_table_with_diagnostics(p, options, body, &[expected]);
}

fn rejected_table_with_diagnostics(p: &mut Project, options: &str, body: &str, expected: &[&str]) {
    rejected_source(p, &table(options, body), expected);
}

fn rejected_source(p: &mut Project, source: &str, expected: &[&str]) {
    p.write("storage.lua", Some(source));
    let model = build(p);
    let diagnostics = model.checked_diagnostics(None).unwrap();
    assert_eq!(
        diagnostics.len(),
        expected.len(),
        "{source}: {diagnostics:?}"
    );
    for (diagnostic, expected) in diagnostics.iter().zip(expected) {
        let message = diagnostic.to_string();
        assert!(
            message.contains("storage.lua") && message.contains(*expected),
            "{source}: {message}"
        );
    }
    // An invalid table can carry a diagnostic, but exposes no usable slots.
    let schema = json!(model.schema().unwrap());
    assert!(
        schema
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t.get("fields").is_none()),
        "{schema}"
    );
}

#[test]
fn invalid_options_never_publish_equations() {
    let mut p = project(&managed_schema(), &table("refresh={mode='full'}", BINDINGS));
    Reader::open(&mut p).sales(None, "STATE");
    for (options, expected) in [
        ("changes={}, refresh={}", "mutually exclusive"),
        ("changes={}", "changes.input"),
        ("changes={input={}}", "changes.input.database"),
        ("changes={input={database='raw'}}", "changes.input.table"),
        (
            "changes={input={database='fixture',table='STATE'}}",
            "separate",
        ),
        ("changes={input={junk=1}}", "changes.input option junk"),
        ("changes={junk=1}", "changes option junk"),
        (
            "on_schema_change='stop'",
            "materialized_as option on_schema_change",
        ),
        (
            "refresh={mode='full',on_schema_change='stop'}",
            "refresh option on_schema_change",
        ),
        (
            "changes={input={database='raw',table='T',on_schema_change='stop'}}",
            "changes.input option on_schema_change",
        ),
        ("refresh={junk=1}", "refresh option junk"),
        ("refresh={}", "refresh.mode"),
        ("refresh={mode='auto'}", "refresh.mode"),
        ("refresh={mode='full', every=60}", "refresh.every"),
        (
            "refresh={mode='full', every=tq.minutes(0)}",
            "refresh.every",
        ),
        ("refresh={mode='full', every=tq.hours(-1)}", "refresh.every"),
        (
            "refresh={mode='full', every=tq.hours(9223372036854775807)}",
            "every overflows seconds",
        ),
        ("refresh={mode='full'}, optional=true", "optional"),
        ("refresh={mode='full'}, key={'NO'}", "row key column NO"),
    ] {
        rejected_table(&mut p, options, BINDINGS, expected);
    }
    // Both the duration constructor and the publication reject this value.
    rejected_table_with_diagnostics(
        &mut p,
        "refresh={mode='full', every=tq.hours(1.5)}",
        BINDINGS,
        &["duration count must be a finite integer", "refresh.every"],
    );
    for (options, expected) in [
        ("allow_delete=1", "changes.allow_delete"),
        ("on_schema_change='ignore'", "changes.on_schema_change"),
        ("on_schema_change='Stop'", "changes.on_schema_change"),
        ("on_schema_change=false", "changes.on_schema_change"),
        ("on_schema_change=1", "changes.on_schema_change"),
        ("on_schema_change={}", "changes.on_schema_change"),
        ("mutable={AMOUNT=false}", "changes.mutable.AMOUNT"),
        ("mutable={MISSING=true}", "MISSING"),
        ("mutable={ID=true}", "key column ID"),
        ("mutable={AMOUNT={paid={}}}", "non-null tq.String"),
        ("mutable={AMOUNT={x={'y'}}}", "undeclared state y"),
        ("mutable={AMOUNT={x={'x','x'}}}", "repeats destination x"),
        ("mutable={AMOUNT={x={[2]='x'}}}", "dense list"),
        ("mutable={AMOUNT={[1]={}}}", "string states"),
    ] {
        rejected_table(
            &mut p,
            &format!("changes={{{INPUT}, {options}}}"),
            BINDINGS,
            expected,
        );
    }
    for (body, expected) in [
        ("a.ID=d.id; a.AMOUNT=tq.unused", "tq.unused"),
        (
            "local row=a:row{ID=tq.Integer}; a[row.ID]=d.id",
            "full bindings",
        ),
        ("a:row{RAW=tq.Integer}; a.ID=d.id", "RAW"),
        ("a.ID=d.id; a.updated_at=d.id", "updated_at"),
        ("a.ID=d.id; a._op=d.amount", "_op"),
        (
            "a.ID=d.id; a:with_inverse(function(r) return r:filter(r.ID:gt(0)) end)",
            "t:with_inverse",
        ),
    ] {
        rejected_table(&mut p, &format!("changes={{{INPUT}}}"), body, expected);
    }
    rejected_table(
        &mut p,
        "refresh={mode='full'},key={'AMOUNT'}",
        "a.AMOUNT=d.amount",
        "recoverable fact identity",
    );
    p.write(
        "storage.lua",
        Some(&table("refresh={mode='incremental'}", BINDINGS)),
    );
    Reader::open(&mut p).sales(None, "STATE");
}

#[test]
fn managed_tables_need_a_writable_column_and_only_unit_can_use_an_empty_key() {
    let mut p = project(&managed_schema(), &table("key={}", BINDINGS));
    Reader::open(&mut p);
    for mode in [
        "refresh={mode='incremental'}",
        "refresh={mode='full'}",
        "changes={input={database='raw',table='SOURCE'}}",
    ] {
        rejected_table(
            &mut p,
            &format!("{mode}, key={{}}"),
            BINDINGS,
            "only a single-row refresh target can have an empty row key",
        );
        let unit = format!(
            "local w=tq.namespace('warehouse')
             local a=tq.Unit:materialized_as{{database='fixture', table='STATE', {mode}}}
             w.State=a"
        );
        rejected_source(
            &mut p,
            &unit,
            &["managed table requires at least one short binding"],
        );
    }
}

#[test]
fn nullable_scalar_key_cannot_hide_a_written_fact_even_with_a_separate_identity() {
    let schema = managed_schema().replace("'amount', tq.Integer", "'amount', tq.Integer | nil");
    let body = "a.ID=d.id; a.CODE=d.amount";
    let mut p = project(&schema, &table("key={'CODE'}", body));
    // The existing read-only contract continues to permit a NULL scalar key.
    Reader::open(&mut p);
    for mode in [
        "refresh={mode='incremental'}",
        "refresh={mode='full'}",
        "changes={input={database='raw',table='SOURCE'}}",
    ] {
        rejected_table(
            &mut p,
            &format!("{mode}, key={{'CODE'}}"),
            body,
            "managed scalar row key CODE must be non-null",
        );
        p.write(
            "storage.lua",
            Some(&table(&format!("{mode}, key={{'ID','CODE'}}"), body)),
        );
        Reader::open(&mut p);
    }
}

#[test]
fn write_direction_and_transition_graph_revalidate_on_schema_edits() {
    let source = table(
        &format!("changes={{{INPUT},mutable={{STATUS={{a={{'b'}},b={{'a','c'}},c={{}}}}}}}}"),
        "a.ID=d.id; a.STATUS=d.status; a:row{AMOUNT=tq.Integer}; a.AMOUNT=d.amount",
    );
    let schema = format!("{}\nd:declare('status', tq.String)", managed_schema());
    let mut p = project(&schema, &source);
    Reader::open(&mut p);
    for (edit, expected) in [
        (
            schema.replace("tq.String", "tq.String | nil"),
            "non-null tq.String",
        ),
        (
            schema.replace("'amount', tq.Integer", "'amount', tq.Number"),
            "cannot write AMOUNT",
        ),
        (
            schema.replace("'amount', tq.Integer", "'amount', tq.Integer | nil"),
            "cannot write AMOUNT",
        ),
    ] {
        p.write("schema.lua", Some(&edit));
        let errors = build(&mut p).checked_diagnostics(None).unwrap();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].to_string().contains(expected), "{errors:?}");
        p.write("schema.lua", Some(&schema));
        Reader::open(&mut p);
    }
}

#[test]
fn writer_address_is_exclusive_across_modules_and_repaired_without_replaying_the_other() {
    let source = table(&format!("changes={{{INPUT}}}"), BINDINGS);
    let other = table("refresh={mode='full'}", BINDINGS).replace("w.State", "w.Alias");
    let mut p = project(&managed_schema(), &source);
    for file in ["a.lua", "z.lua"] {
        Reader::open(&mut p);
        p.write(file, Some(&other));
        for _ in 0..2 {
            let model = build(&mut p);
            let errors = model.checked_diagnostics(None).unwrap();
            assert_eq!(errors.len(), 1, "{errors:?}");
            assert!(
                errors[0]
                    .to_string()
                    .contains("duplicate writer for fixture.STATE"),
                "{errors:?}"
            );
            let schema = json!(model.schema().unwrap());
            assert_eq!(
                schema
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|t| t.get("fields").is_some())
                    .count(),
                1
            );
            drop(model);
            p.restart();
        }
        p.write(file, Some(&other.replace("'fixture'", "'second'")));
        Reader::open(&mut p);
        p.write(file, Some(&other.replace("refresh={mode='full'}", "")));
        Reader::open(&mut p);
        p.write(file, None);
    }
    p.write("storage.lua", Some(&format!("{source}\n{other}")));
    let errors = build(&mut p).checked_diagnostics(None).unwrap();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0]
            .to_string()
            .contains("duplicate writer for fixture.STATE"),
        "{errors:?}"
    );
}

#[test]
fn rejected_candidate_never_reserves_the_address_of_a_valid_writer() {
    let source = table(
        &format!("changes={{{INPUT},mutable={{STATUS={{a={{}}}}}}}}"),
        "a.ID=d.id; a.STATUS=d.status",
    )
    .replace("w.State", "w.Alias");
    let schema = format!("{}\nd:declare('status', tq.String)", managed_schema());
    let valid = table("refresh={mode='full'}", BINDINGS);
    let mut p = project(&schema, &valid);
    p.write("a.lua", Some(&source));
    for (nullable, expected) in [
        (true, "non-null tq.String"),
        (false, "duplicate writer"),
        (true, "non-null tq.String"),
    ] {
        let current = if nullable {
            schema.replace("tq.String", "tq.String | nil")
        } else {
            schema.clone()
        };
        p.write("schema.lua", Some(&current));
        let model = build(&mut p);
        let errors = model.checked_diagnostics(None).unwrap();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].to_string().contains(expected), "{errors:?}");
        let schema = json!(model.schema().unwrap());
        assert_eq!(
            schema
                .as_array()
                .unwrap()
                .iter()
                .filter(|t| t.get("fields").is_some())
                .count(),
            1,
            "{schema}"
        );
    }
}

#[test]
fn fill_and_every_do_not_change_formula_identity_read_choice_or_freshness() {
    let tables = STORAGE.replace("w.Archive = a", &format!("{FACT_BINDINGS}\nw.Archive = a"));
    let mut p = project(&managed_schema(), &tables);
    let initial = Reader::open(&mut p);
    let columns = initial.sales(Some(900), "RECENT");
    let sql = initial.compile("sales", None).unwrap().query.sql.clone();
    for fill in [
        "refresh={mode='incremental',every=tq.minutes(1)}",
        "refresh={mode='full'}",
        "changes={input={database='raw',table='DATA'},allow_delete=true,mutable={AMOUNT=true}}",
        "changes={input={database='raw',table='DATA'},allow_delete=true,mutable={AMOUNT=true},on_schema_change='stop'}",
    ] {
        let storage = tables.replace("'ARCHIVE'", &format!("'ARCHIVE', {fill}"));
        p.write("storage.lua", Some(&storage));
        let reader = Reader::open(&mut p);
        assert_eq!(reader.sales(Some(900), "RECENT"), columns);
        reader.unavailable("sales", Some(899));
        assert_eq!(reader.compile("sales", None).unwrap().query.sql, sql);
        let live = storage.replace("'ARCHIVE'", "'ARCHIVE',max_lag=tq.minutes(0)");
        p.write("storage.lua", Some(&live));
        assert_eq!(Reader::open(&mut p).sales(Some(0), "ARCHIVE"), columns);
    }
}
