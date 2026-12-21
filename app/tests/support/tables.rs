//! Tables as local objects and `D:require_storage{from={tables}}` (reverse-sources.md):
//! column formulas, `tq.unused`, atomic publication, row keys, promised
//! properties and exact diagnostics.
use super::*;

fn schema_tables(model: &Model) -> Value {
    let output = model.command(&["schema"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn schema_table(model: &Model, name: &str) -> Value {
    schema_tables(model)
        .as_array()
        .unwrap()
        .iter()
        .find(|table| table["table"] == name)
        .unwrap_or_else(|| panic!("table {name}"))
        .clone()
}

fn compile(model: &Model) -> String {
    let packet = json!({"selector":{"path":model.0.join("demo/model.lua")}});
    let query = model.rpc(
        "typeql/explorer",
        json!({"args":["--compile",packet.to_string()]}),
    );
    query["sql"].as_str().expect("SQL document").to_owned()
}

const ENTRY: &str =
    " return tq.namespace('deals').Deal:with_namespace(tq.namespace('deals_shown'))";

const DEALS_SCHEMA: &str = r#"

local users=tq.namespace('users')
users.User=tq.dimension{key=tq.Number}
users.User:with_namespace(users).identifier=users.User:with_namespace(users).id.key[1]
local deals=tq.namespace('deals')
deals.Deal=tq.dimension{key=tq.Number}
local deal=deals.Deal:with_namespace(deals)
deal.identifier=deal.id.key[1]
deal:declare('amount',tq.Number)
deal:declare('buyer',users.User|nil)
return true
"#;

/// The DEALS table of reverse-sources.md «Таблица».
const DEALS_STORAGE: &str = r#"

local users=tq.use('users')
local deals=tq.use('deals')
local dwh=tq.namespace('dwh')
local u=users.User:materialized_as{database='dwh',table='USERS'}
u.USER_ID=u.id.key[1]
dwh.USERS=u
local t=deals.Deal:materialized_as{database='dwh',table='DEALS'}
t.DEAL_ID=t.id.key[1]
t.AMOUNT=t.amount
t.BUYER_ID=t.buyer.id.key[1]
t.RAW_FLAG=tq.unused
EXTRA
dwh.DEALS=t
AFTER
return true
"#;

const DEALS_RECOVERY: &str = r#"

local users=tq.use('users')
local deals=tq.use('deals')
local dwh=tq.namespace('dwh')
users.User:require_storage{from={dwh.USERS}}
deals.Deal:require_storage{from={SOURCES}}
local shown=tq.namespace('deals_shown')
local view=deals.Deal:with_namespace(shown)
view.amount=deals.Deal.amount
view.buyer_id=deals.Deal.buyer.id.key[1]
return deals.Deal:with_namespace(shown)
"#;

fn deals(storage_extra: &str, after: &str, sources: &str) -> Model {
    Model::new(&[
        ("demo/model.lua", ENTRY),
        ("demo/schema.lua", DEALS_SCHEMA),
        (
            "demo/storage.lua",
            &DEALS_STORAGE
                .replace("EXTRA", storage_extra)
                .replace("AFTER", after),
        ),
        (
            "demo/recovery.lua",
            &DEALS_RECOVERY.replace("SOURCES", sources),
        ),
    ])
}

#[test]
fn deals_table_is_keyed_by_deal_id_and_recovers_id_amount_and_buyer() {
    let model = deals("", "", "dwh.DEALS");
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let sql = compile(&model);
    let shape = sql_execution::profile(&sql);
    // A read row is identified by its key columns only; unused columns are
    // never read.
    assert!(shape.occurrences("function:ROW_NUMBER") == 0, "{sql}");
    assert!(shape.occurrences("function:PACK_READ") == 0, "{sql}");
    assert!(shape.occurrences("column:RAW_FLAG") == 0, "{sql}");
    // A dangling BUYER_ID is outside the image of User.id.key[1]: the buyer is null.
    let fixture = json!({"tables":[
        {"database":"dwh","name":"USERS","fields":[{"name":"USER_ID","kind":"number"}],
         "rows":[{"USER_ID":7}]},
        {"database":"dwh","name":"DEALS","fields":[{"name":"DEAL_ID","kind":"number"},
         {"name":"AMOUNT","kind":"number"},{"name":"BUYER_ID","kind":"number"},
         {"name":"RAW_FLAG","kind":"string"}],
         "rows":[{"DEAL_ID":1,"AMOUNT":10,"BUYER_ID":7,"RAW_FLAG":"x"},
                 {"DEAL_ID":2,"AMOUNT":0,"BUYER_ID":99,"RAW_FLAG":null},
                 {"DEAL_ID":3,"AMOUNT":5,"BUYER_ID":null,"RAW_FLAG":"y"}]}],
        "queries":[{"name":"recovered deals","sql":sql,"parameters":[],"expected":[
            {"amount":10,"buyer_id":7},{"amount":0,"buyer_id":null},{"amount":5,"buyer_id":null}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
    let table = schema_table(&model, "DEALS");
    assert_eq!(
        table["row_key"],
        json!({"rule":"injective metric","columns":["DEAL_ID"],
            "premises":["Deal.id.key: inverse = true"]})
    );
    assert_eq!(table["unused"], json!(["RAW_FLAG"]));
    assert_eq!(
        table["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|field| field["column"].clone())
            .collect::<Vec<_>>(),
        ["DEAL_ID", "AMOUNT", "BUYER_ID"]
    );
    assert_eq!(
        table["recoveries"],
        json!([{"target":"Deal","identity":"id.key",
            "sources":{"dwh.DEALS":"dwh.DEALS"},
            "enumerators":["dwh.DEALS"],
            "fields":[
                {"field":"amount","rule":"direct read","source":"dwh.DEALS",
                 "columns":["AMOUNT"],"row_key":["DEAL_ID"],"premises":[]},
                {"field":"buyer","rule":"reference","source":"dwh.DEALS",
                 "columns":["BUYER_ID"],"row_key":["DEAL_ID"],
                 "premises":["User.id.key: inverse = true",
                    "User.id.key восстанавливается из материализаций User"]},
                {"field":"id.key","rule":"direct read","source":"dwh.DEALS",
                 "columns":["DEAL_ID"],"row_key":["DEAL_ID"],"premises":[]}],
            "stored":[
                {"formula":"amount","kind":"whole","slot":"AMOUNT","table":"dwh.DEALS"},
                {"formula":"buyer.id.key","kind":"whole","slot":"BUYER_ID","table":"dwh.DEALS"},
                {"formula":"id.key","kind":"whole","slot":"DEAL_ID","table":"dwh.DEALS"}]}])
    );
}

#[test]
fn without_published_users_the_buyer_names_the_missing_storage() {
    let recovery = DEALS_RECOVERY
        .replace("users.User:require_storage{from={dwh.USERS}}\n", "")
        .replace("SOURCES", "dwh.DEALS");
    let model = Model::new(&[
        ("demo/model.lua", ENTRY),
        ("demo/schema.lua", DEALS_SCHEMA),
        (
            "demo/storage.lua",
            &DEALS_STORAGE
                .replace("EXTRA", "")
                .replace("AFTER", "")
                .replace("dwh.USERS=u", ""),
        ),
        ("demo/recovery.lua", &recovery),
    ]);
    assert_errors(
        &model.rebuild(),
        &["Deal.buyer: у User нет физической реализации"],
    );
}

#[test]
fn a_view_narrows_the_requirement_but_preserves_the_full_schema() {
    let recovery = DEALS_RECOVERY
        .replace(
            "deals.Deal:require_storage{from={SOURCES}}",
            "deals.Deal:with_namespace(deals:only{'identifier','amount'}):require_storage{from={dwh.DEALS}}",
        )
        .replace("view.buyer_id=deals.Deal.buyer.id.key[1]\n", "");
    let model = Model::new(&[
        ("demo/model.lua", ENTRY),
        ("demo/schema.lua", DEALS_SCHEMA),
        (
            "demo/storage.lua",
            &DEALS_STORAGE.replace("EXTRA", "").replace("AFTER", ""),
        ),
        ("demo/recovery.lua", &recovery),
    ]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let table = schema_table(&model, "DEALS");
    assert_eq!(
        table["recoveries"][0]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|field| field["field"].clone())
            .collect::<Vec<_>>(),
        ["amount", "buyer", "id.key"]
    );
}

#[test]
fn declare_on_a_table_is_an_error() {
    let model = deals("t:declare('flag',tq.Bool)", "", "dwh.DEALS");
    assert_errors(
        &model.rebuild(),
        &["declare на таблице недопустим: базовые свойства объявляются в схеме, колонка задаётся формулой t.NAME = ..."],
    );
}

/// `t.name` reads a metric of the stored set, never a column (semantics
/// §5.3); an unused column is unreadable through `rows` of `t:with_inverse`.
#[test]
fn reading_a_name_through_the_table_reads_a_metric() {
    let model = deals("local flag=t.RAW_FLAG", "", "dwh.DEALS");
    assert_errors(&model.rebuild(), &["no metric RAW_FLAG"]);
}

#[test]
fn a_column_cannot_be_written_to_a_published_table() {
    let model = deals("", "t.EXTRA=t.amount", "dwh.DEALS");
    assert_errors(
        &model.rebuild(),
        &["таблица dwh.DEALS уже опубликована; колонку EXTRA добавить нельзя"],
    );
}

#[test]
fn an_unpublished_table_cannot_be_selected_in_from() {
    let model = deals(
        "local hidden=deals.Deal:materialized_as{database='dwh',table='HIDDEN'}\nhidden.DEAL_ID=hidden.id.key[1]\ndeals.Deal:require_storage{from={hidden}}",
        "",
        "dwh.DEALS",
    );
    assert_errors(
        &model.rebuild(),
        &["require_storage from expects a non-empty list of published tables"],
    );
}

#[test]
fn storage_rejects_builders_extra_arguments_and_named_entries_in_from() {
    let options = "require_storage expects an optional options table";
    for (call, expected) in [
        (
            "deals.Deal:require_storage({from={dwh.DEALS}}, function(rows) return rows end)",
            options,
        ),
        (
            "deals.Deal:require_storage({from={dwh.DEALS}}, {identity='id'})",
            options,
        ),
        (
            "deals.Deal:require_storage{from={dwh.DEALS, identity='id'}}",
            "require_storage from expects a non-empty list of published tables",
        ),
        (
            "deals.Deal:require_storage(function(rows) return rows end)",
            options,
        ),
    ] {
        let model = Model::new(&[
            ("demo/model.lua", ENTRY),
            ("demo/schema.lua", DEALS_SCHEMA),
            (
                "demo/storage.lua",
                &DEALS_STORAGE.replace("EXTRA", "").replace("AFTER", ""),
            ),
            (
                "demo/recovery.lua",
                &DEALS_RECOVERY.replace("deals.Deal:require_storage{from={SOURCES}}", call),
            ),
        ]);
        assert_errors(&model.rebuild(), &[expected]);
    }
}

#[test]
fn a_table_without_an_inferred_or_explicit_key_is_an_error() {
    let storage = DEALS_STORAGE
        .replace("t.DEAL_ID=t.id.key[1]\n", "")
        .replace("EXTRA", "")
        .replace("AFTER", "");
    let model = Model::new(&[
        (
            "demo/model.lua",
            " return true",
        ),
        ("demo/schema.lua", DEALS_SCHEMA),
        ("demo/storage.lua", &storage),
    ]);
    assert_errors(
        &model.rebuild(),
        &["ключ строки DEALS не выведен: не сохранена ни одна тотальная инъективная метрика Deal; сохраните её или укажите key"],
    );
    // An explicit key is a trusted uniqueness condition; an unused column
    // cannot be one.
    let model = Model::new(&[
        ("demo/model.lua", " return true"),
        ("demo/schema.lua", DEALS_SCHEMA),
        (
            "demo/storage.lua",
            &storage.replace("table='DEALS'}", "table='DEALS',key={'RAW_FLAG'}}"),
        ),
    ]);
    assert_errors(
        &model.rebuild(),
        &["колонка RAW_FLAG помечена tq.unused и не может быть ключом строки"],
    );
}

#[test]
fn independent_storage_requirements_report_each_missing_publication() {
    let model = deals(
        "",
        "",
        "dwh.DEALS}}\ndeals.Deal:require_storage{from={dwh.ABSENT}}\ndeals.Deal:with_namespace(deals:only{'identifier','amount'}):require_storage{from={dwh.OTHER",
    );
    assert_errors(
        &model.rebuild(),
        &[
            "таблица dwh.ABSENT не опубликована",
            "таблица dwh.OTHER не опубликована",
        ],
    );
}

const DAILY_SCHEMA: &str = r#"

local deals=tq.namespace('deals')
deals.Deal=tq.dimension{key=tq.Integer}
local deal=deals.Deal:with_namespace(deals)

deal:declare('amount',tq.Number)
deal:declare('country',tq.String)
deal:declare('created_at',tq.Time)
local reports=tq.namespace('reports')
tq.set_default_namespace(reports)
tq.use(deals)
local Deal=deals.Deal
local key=tq.tuple{day=Deal.created_at:to_day(),country=Deal.country}
local Days=key:image()
Days.revenue=Deal.amount:sum{by=key}
reports.DailyRevenue=Days
return true
"#;

/// The DAILY table of reverse-sources.md «Ключ строки».
const DAILY_STORAGE: &str = r#"

local reports=tq.use('reports')
local dwh=tq.namespace('dwh')
local t=reports.DailyRevenue:materialized_as{database='dwh',table='DAILY_REVENUE'}
t.DAY=t.day
t.COUNTRY=t.country
t.REVENUE=t.revenue
dwh.DAILY=t
return true
"#;

const DAILY_RECOVERY: &str = r#"

local reports=tq.use('reports')
local dwh=tq.namespace('dwh')
reports.DailyRevenue:require_storage{from={dwh.DAILY}}
return reports.DailyRevenue:with_namespace(reports)
"#;

#[test]
fn daily_table_is_keyed_by_day_and_country_and_recovers_the_image_and_revenue() {
    let model = Model::new(&[
        ("demo/model.lua", "local reports=tq.namespace('reports');return reports.DailyRevenue:with_namespace(reports)"),
        ("demo/schema.lua", DAILY_SCHEMA),
        ("demo/storage.lua", DAILY_STORAGE),
        ("demo/recovery.lua", DAILY_RECOVERY),
    ]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let sql = compile(&model);
    let shape = sql_execution::profile(&sql);
    assert!(shape.occurrences("function:ROW_NUMBER") == 0, "{sql}");
    assert!(shape.occurrences("function:PACK_READ") == 0, "{sql}");
    let fixture = json!({"tables":[
        {"database":"dwh","name":"DAILY_REVENUE","fields":[{"name":"DAY","kind":"date"},
         {"name":"COUNTRY","kind":"string"},{"name":"REVENUE","kind":"number"}],
         "rows":[{"DAY":"2026-01-01","COUNTRY":"RU","REVENUE":15},
                 {"DAY":"2026-01-01","COUNTRY":"US","REVENUE":7}]}],
        "queries":[{"name":"recovered daily revenue","sql":sql,"parameters":[],"expected":[
            {"country":"RU","day":"2026-01-01","revenue":15},
            {"country":"US","day":"2026-01-01","revenue":7}]}]});
    assert_eq!(sql_execution::check(&fixture, true), 1);
    let table = schema_table(&model, "DAILY_REVENUE");
    assert_eq!(
        table["row_key"],
        json!({"rule":"key projections","columns":["COUNTRY","DAY"],"premises":[]})
    );
    let field = |name: &str, column: &str| {
        json!({"field":name,"rule":"direct read","source":"dwh.DAILY",
            "columns":[column],"row_key":["COUNTRY","DAY"],"premises":[]})
    };
    assert_eq!(
        table["recoveries"],
        json!([{"target":"{ country: String, day: Day }","identity":"(country, day)",
            "sources":{"dwh.DAILY":"dwh.DAILY_REVENUE"},
            "enumerators":["dwh.DAILY"],
            "fields":[field("country","COUNTRY"),field("day","DAY"),field("revenue","REVENUE")],
            "stored":[
                {"formula":"формула на { country: String, day: Day }","kind":"whole","slot":"COUNTRY","table":"dwh.DAILY"},
                {"formula":"формула на { country: String, day: Day }","kind":"whole","slot":"DAY","table":"dwh.DAILY"},
                {"formula":"sum(amount, {country = country, day = to_day(created_at)})","kind":"whole","slot":"REVENUE","table":"dwh.DAILY"}]}])
    );
}

const PARTIES: &str = r#"

local ns=tq.namespace('parties')
tq.use(ns)
ns.User=tq.dimension{key=tq.Number}

ns.Bot=tq.dimension{key=tq.Number}

ns.Actor=tq.one_of{ns.User,ns.Bot}
local Actor=ns.Actor
local keys=tq.namespace('actor_keys')
Actor:with_namespace(keys).key=Actor:case{{Actor:is(ns.User),ns.User.id.key[1]},{Actor:is(ns.Bot),ns.Bot.id.key[1]}}
tq.use(keys)
ns.Order=tq.dimension{key=tq.Number}
local order=ns.Order:with_namespace(ns)

order:declare('party',Actor|nil)
local dwh=tq.namespace('dwh')
local users=ns.User:materialized_as{database='main',table='USERS'}
users.ID=users.id.key[1]
dwh.USERS=users
local bots=ns.Bot:materialized_as{database='main',table='BOTS'}
bots.ID=bots.id.key[1]
dwh.BOTS=bots
local orders=ns.Order:materialized_as{database='main',table='ORDERS'}
orders.ORDER_ID=orders.id.key[1]
orders.PARTY_ID=orders.party.key
DISCRIMINATOR
dwh.ORDERS=orders
ns.User:require_storage{from={dwh.USERS}}
ns.Bot:require_storage{from={dwh.BOTS}}
ns.Order:require_storage{from={dwh.ORDERS}}
local shown=tq.file_namespace('shown')
local view=ns.Order:with_namespace(shown)
view.identifier=ns.Order.id.key[1]
view.user=ns.Order.party:is(ns.User)
view.bot=ns.Order.party:is(ns.Bot)
return ns.Order:with_namespace(shown)
"#;

#[test]
fn a_union_reference_with_overlapping_ids_needs_a_branch_discriminator_column() {
    let failing = Model::new(&[("demo/model.lua", &PARTIES.replace("DISCRIMINATOR", ""))]);
    assert_errors(
        &failing.rebuild(),
        &["Order.party: Bot | User имеют пересекающиеся ID; нужна колонка-различитель ветви или ключ, уникальный на объединении"],
    );
    let model = Model::new(&[(
        "demo/model.lua",
        &PARTIES.replace(
            "DISCRIMINATOR",
            "orders.PARTY_IS_BOT=orders.party:is(ns.Bot)",
        ),
    )]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    // Equal IDs 42 of a user and a bot stay different facts; 7 is dangling.
    let sql = compile(&model);
    let fixture = json!({"tables":[
        {"database":"main","name":"USERS","fields":[{"name":"ID","kind":"number"}],"rows":[{"ID":42}]},
        {"database":"main","name":"BOTS","fields":[{"name":"ID","kind":"number"}],"rows":[{"ID":42}]},
        {"database":"main","name":"ORDERS","fields":[{"name":"ORDER_ID","kind":"number"},
         {"name":"PARTY_ID","kind":"number"},{"name":"PARTY_IS_BOT","kind":"boolean"}],
         "rows":[{"ORDER_ID":1,"PARTY_ID":42,"PARTY_IS_BOT":false},
                 {"ORDER_ID":2,"PARTY_ID":42,"PARTY_IS_BOT":true},
                 {"ORDER_ID":3,"PARTY_ID":7,"PARTY_IS_BOT":false}]}],
        "queries":[{"name":"discriminated parties","sql":sql,"parameters":[],"expected":[
            {"identifier":1,"user":true,"bot":false},{"identifier":2,"user":false,"bot":true},
            {"identifier":3,"user":false,"bot":false}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn renaming_a_column_changes_sql_but_no_logical_cell_without_rerunning_the_requirement() {
    let model = deals("", "", "dwh.DEALS");
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let logical = |model: &Model| {
        let report = model.rpc("typeql/rebuildReport", json!({}));
        report["cells"]
            .as_object()
            .unwrap()
            .values()
            .flat_map(|members| members.as_object().unwrap().iter())
            .filter(|(key, _)| key.starts_with("deals::") || key.starts_with("users::"))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    let before = logical(&model);
    assert!(!before.is_empty());
    let sql = compile(&model);
    assert!(
        sql_execution::profile(&sql).occurrences("column:AMOUNT") > 0,
        "{sql}"
    );
    let renamed = DEALS_STORAGE
        .replace("EXTRA", "")
        .replace("AFTER", "")
        .replace("t.AMOUNT=", "t.AMOUNT_RUB=");
    let report = model.save("demo/storage.lua", &renamed);
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(logical(&model), before);
    let sql = compile(&model);
    let shape = sql_execution::profile(&sql);
    assert!(shape.occurrences("column:AMOUNT_RUB") > 0, "{sql}");
    assert!(shape.occurrences("column:AMOUNT") == 0, "{sql}");
}

#[test]
fn materialized_as_on_a_qualified_receiver_is_an_error() {
    let model = deals(
        "local view=deals.Deal:with_namespace(deals):materialized_as{database='dwh',table='VIEW'}",
        "",
        "dwh.DEALS",
    );
    assert_errors(
        &model.rebuild(),
        &["materialized_as вызывается на самом dimension: колонки читают метрики области файла, with_namespace не нужен"],
    );
}

const KINDS: &str = r#"

local kinds=tq.namespace('kinds')
tq.use(kinds)
kinds.Kind=tq.dimension{key=tq.String}
local kind=kinds.Kind:with_namespace(kinds)
kind.identifier=kind.id.key[1]
kind:declare('title',tq.String)
kind:declare('enabled',tq.Bool|nil)
local dwh=tq.namespace('dwh')
local c=tq.catalog{schema=kinds.Kind,rows={
  {ID='worker',TITLE='Worker',ENABLED=false},
  {ID='interactive',TITLE=''},
}}
c.ID=c.id.key[1]
c.TITLE=c.title
c.ENABLED=c.enabled
dwh.KINDS=c
kinds.Kind:require_storage{from={dwh.KINDS}}
return kinds.Kind:with_namespace(kinds)
"#;

#[test]
fn a_catalog_is_a_table_keyed_by_the_record_number() {
    let model = Model::new(&[("demo/model.lua", KINDS)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let sql = compile(&model);
    assert!(
        sql_execution::profile(&sql).occurrences("function:ROW_NUMBER") == 0,
        "{sql}"
    );
    let fixture = json!({"tables":[],
        "queries":[{"name":"catalog kinds","sql":sql,"parameters":[],"expected":[
            {"identifier":"worker","title":"Worker","enabled":false},
            {"identifier":"interactive","title":"","enabled":null}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
    let catalog = schema_table(&model, "dwh.KINDS");
    assert_eq!(catalog["schema"], "catalog");
    assert_eq!(catalog["rows"], 2);
    assert_eq!(
        catalog["row_key"],
        json!({"rule":"catalog ordinal","columns":[],"premises":[]})
    );
    assert_eq!(
        catalog["recoveries"][0]["sources"],
        json!({"dwh.KINDS":"dwh.KINDS"})
    );
    // A literal outside the column formula type is rejected with the table.
    let model = Model::new(&[("demo/model.lua", &KINDS.replace("TITLE=''}", "TITLE=1}"))]);
    assert_errors(
        &model.rebuild(),
        &["catalog value does not belong to column TITLE"],
    );
}

const DEALS_FIXTURE_ROWS: &str =
    r#"[{"DEAL_ID":1,"AMOUNT":10,"BUYER_ID":7},{"DEAL_ID":2,"AMOUNT":0,"BUYER_ID":99}]"#;

fn deals_result(sql: &str) -> usize {
    let fixture = json!({"tables":[
        {"database":"dwh","name":"USERS","fields":[{"name":"USER_ID","kind":"number"}],
         "rows":[{"USER_ID":7}]},
        {"database":"dwh","name":"DEALS","fields":[{"name":"DEAL_ID","kind":"number"},
         {"name":"AMOUNT","kind":"number"},{"name":"BUYER_ID","kind":"number"}],
         "rows":serde_json::from_str::<Value>(DEALS_FIXTURE_ROWS).unwrap()}],
        "queries":[{"name":"deals","sql":sql,"parameters":[],"expected":[
            {"amount":10,"buyer_id":7},{"amount":0,"buyer_id":null}]}]});
    sql_execution::check(&fixture, false)
}

/// `require_storage` reads its tables through the name graph: the module order of the
/// build does not decide the result, and warm and cold builds agree.
#[test]
fn requirement_executed_before_the_table_module_derives_once_the_table_appears() {
    let entry = "local shown=tq.namespace('deals').Deal:with_namespace(tq.namespace('deals_shown')); return shown";
    let files = |entry: &str| {
        Model::new(&[
            ("demo/model.lua", entry),
            ("demo/schema.lua", DEALS_SCHEMA),
            (
                "demo/storage.lua",
                &DEALS_STORAGE.replace("EXTRA", "").replace("AFTER", ""),
            ),
            (
                "demo/recovery.lua",
                &DEALS_RECOVERY.replace("SOURCES", "dwh.DEALS"),
            ),
        ])
    };
    let late = files(entry);
    let report = late.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let cold = compile(&late);
    assert_eq!(deals_result(&cold), 1);
    // The same model in the opposite order compiles the same SQL.
    let early = files(ENTRY);
    assert_eq!(early.rebuild()["errors"], json!([]));
    assert_eq!(compile(&early), cold);
    // Warm: the table module changes without touching `require_storage`; then the
    // `require_storage` module re-executes alone.
    let storage = DEALS_STORAGE
        .replace("EXTRA", "-- edited")
        .replace("AFTER", "");
    let report = late.save("demo/storage.lua", &storage);
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(compile(&late), cold);
    let recovery = format!(
        "-- edited\n{}",
        DEALS_RECOVERY.replace("SOURCES", "dwh.DEALS")
    );
    let report = late.save("demo/recovery.lua", &recovery);
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(compile(&late), cold);
}

#[test]
fn a_table_that_is_never_published_is_reported_after_the_build() {
    let model = deals("", "", "dwh.DEALS, dwh.NOPE");
    assert_errors(&model.rebuild(), &["таблица dwh.NOPE не опубликована"]);
}

#[test]
fn a_failed_column_is_reported_once() {
    let model = deals("t.BAD=t.missing", "", "dwh.DEALS");
    let report = model.rebuild();
    assert_errors(&report, &["no metric missing"]);
}

const PEOPLE: &str = r#"

local ns=tq.namespace('shop')
tq.use(ns)
ns.Person=tq.dimension{key=tq.Number}
local person=ns.Person:with_namespace(ns)
person:declare('uid',tq.String,{inverse=true})

ns.Member=tq.dimension(ns.Person)
ns.Order=tq.dimension{key=tq.Number}
local order=ns.Order:with_namespace(ns)

order:declare('buyer',REFTYPE)
local dwh=tq.namespace('dwh')
local function people(name,table,set)
  local t=set:materialized_as{database='main',table=table}
  t.ID=t.id.key[1]; t.UID=t.uid; dwh[name]=t
end
people('PEOPLE','people',ns.Person)
people('ARCHIVE','archived_people',ns.Person)
people('MEMBERS','members',ns.Member)
local o=ns.Order:materialized_as{database='main',table='orders'}
o.ID=o.id.key[1]; o.BUYER=o.buyer.uid; dwh.ORDERS=o
FROM
local shown=tq.file_namespace('shown')
local view=ns.Order:with_namespace(shown)
view.identifier=ns.Order.id.key[1]
view.buyer=ns.Order.buyer
return ns.Order:with_namespace(shown)
"#;

fn people_model(buyer: &str, from: &str) -> Model {
    Model::new(&[(
        "demo/model.lua",
        &PEOPLE.replace("REFTYPE", buyer).replace("FROM", from),
    )])
}

fn people_result(sql: &str, expected: Value) -> usize {
    let people = |name: &str, rows: Value| {
        json!({"database":"main","name":name,"fields":[{"name":"ID","kind":"number"},
            {"name":"UID","kind":"string"}],"rows":rows})
    };
    let fixture = json!({"tables":[
        people("people", json!([{"ID":1,"UID":"a"},{"ID":2,"UID":"b"}])),
        people("archived_people", json!([{"ID":1,"UID":"a"},{"ID":2,"UID":"b"}])),
        people("members", json!([{"ID":2,"UID":"b"}])),
        {"database":"main","name":"orders","fields":[{"name":"ID","kind":"number"},
         {"name":"BUYER","kind":"string"}],
         "rows":[{"ID":10,"BUYER":"a"},{"ID":11,"BUYER":"b"},{"ID":12,"BUYER":"c"}]}],
        "queries":[{"name":"orders","sql":sql,"parameters":[],"expected":expected}]});
    sql_execution::check(&fixture, false)
}

/// Rule 4 reads the key through the published tables of the referenced set; a table
/// of another set in `from`, even one storing the key, is an error.
#[test]
fn rule_four_reads_the_key_through_the_storage_of_its_set() {
    let other = people_model(
        "ns.Person|nil",
        "ns.Person:require_storage{from={dwh.PEOPLE}}\nns.Order:require_storage{from={dwh.ORDERS,dwh.ARCHIVE}}",
    );
    assert_errors(
        &other.rebuild(),
        &["Order: from перечисляет только таблицы Order и его частей; dwh.ARCHIVE хранит Person"],
    );
    let model = people_model(
        "ns.Person|nil",
        "ns.Person:require_storage{from={dwh.PEOPLE}}\nns.Order:require_storage{from={dwh.ORDERS}}",
    );
    assert_eq!(model.rebuild()["errors"], json!([]));
    // Both people tables map the stored UIDs "a" and "b" to IDs 1
    // and 2. The dangling UID "c" is absent from both.
    assert_eq!(
        people_result(
            &compile(&model),
            json!([{"identifier":10,"buyer":r#"{"type":{"@base":["shop","Person"]},"key":[1]}"#},{"identifier":11,"buyer":r#"{"type":{"@base":["shop","Person"]},"key":[2]}"#},{"identifier":12,"buyer":null}])
        ),
        1
    );
}

/// A reference to a declared subset is recovered through the parent's key
/// restricted to the subset (rules 3 and 4); a dangling key of a promised
/// composition does not widen a non-null reference (trusted contract).
#[test]
fn a_subset_and_a_non_null_reference_are_recovered_through_the_key() {
    let member = people_model(
        "ns.Member|nil",
        "ns.Member:require_storage{from={dwh.MEMBERS}}\nns.Order:require_storage{from={dwh.ORDERS}}",
    );
    assert_eq!(member.rebuild()["errors"], json!([]));
    assert_eq!(
        people_result(
            &compile(&member),
            json!([{"identifier":10,"buyer":null},{"identifier":11,"buyer":r#"{"type":{"@base":["shop","Person"]},"key":[2]}"#},{"identifier":12,"buyer":null}])
        ),
        1
    );
    let required = people_model(
        "ns.Person",
        "ns.Person:require_storage{from={dwh.PEOPLE}}\nns.Order:require_storage{from={dwh.ORDERS}}",
    );
    assert_eq!(required.rebuild()["errors"], json!([]));
}

#[test]
fn a_tuple_key_stored_by_its_components_is_the_row_key() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"
 local ns=tq.namespace('k'); tq.use(ns)
ns.Item=tq.dimension{key=tq.Integer}; local item=ns.Item:with_namespace(ns)
item:declare('key',tq.product{source=tq.String,native=tq.String|nil},{inverse=true})
local dwh=tq.namespace('dwh')
local t=ns.Item:materialized_as{database='main',table='ITEMS'}
t.SOURCE=t.key.source; t.NATIVE=t.key.native
dwh.ITEMS=t
ns.Item:require_storage{from={dwh.ITEMS}}
return true
"#,
    )]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    assert_eq!(
        schema_table(&model, "ITEMS")["row_key"],
        json!({"rule":"injective metric","columns":["NATIVE","SOURCE"],
            "premises":["Item.key: inverse = true"]})
    );
}

#[test]
fn a_catalog_without_a_schema_is_reported_once() {
    let model = Model::new(&[(
        "demo/model.lua",
        " local dwh=tq.namespace('dwh')\nlocal c=tq.catalog{database='x'}\nc.ID=c.id.key[1]\ndwh.C=c\nreturn true",
    )]);
    assert_errors(&model.rebuild(), &["catalog requires a dimension schema"]);
}

#[test]
fn a_non_null_reference_inside_a_tuple_is_recovered_through_its_key() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"
 local ns=tq.namespace('m'); tq.use(ns)
ns.Currency=tq.dimension{key=tq.String}; 
ns.B=tq.dimension{key=tq.String}; local b=ns.B:with_namespace(ns)

b:declare('price',tq.product{amount=tq.Number,currency=ns.Currency})
local dwh=tq.namespace('dwh')
local c=ns.Currency:materialized_as{database='main',table='currencies'}; c.ID=c.id.key[1]; dwh.C=c
local t=ns.B:materialized_as{database='main',table='b'}
t.ID=t.id.key[1]; t.AMOUNT=t.price.amount; t.CURRENCY=t.price.currency.id.key[1]; dwh.B=t
ns.Currency:require_storage{from={dwh.C}}
ns.B:require_storage{from={dwh.B}}
local shown=tq.file_namespace('shown')
local view=ns.B:with_namespace(shown)
view.amount=ns.B.price.amount
view.currency=ns.B.price.currency.id.key[1]
return ns.B:with_namespace(shown)
"#,
    )]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let fixture = json!({"tables":[
        {"database":"main","name":"currencies","fields":[{"name":"ID","kind":"string"}],
         "rows":[{"ID":"rub"}]},
        {"database":"main","name":"b","fields":[{"name":"ID","kind":"string"},
         {"name":"AMOUNT","kind":"number"},{"name":"CURRENCY","kind":"string"}],
         "rows":[{"ID":"x","AMOUNT":5,"CURRENCY":"rub"}]}],
        "queries":[{"name":"price","sql":compile(&model),"parameters":[],
            "expected":[{"amount":5,"currency":"rub"}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}
