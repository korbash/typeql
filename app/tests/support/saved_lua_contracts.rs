//! Saved model checks for Lua construction and physical binding behavior.
use super::*;

#[test]
fn symbolic_support_uses_unit_and_keeps_false_as_an_observation() {
    let source = r#"

local raw=tq.use('witness_input')
raw.Row=tq.dimension{key=tq.Number}
local Row=raw.Row:with_namespace(raw)

Row:declare('flag',tq.Bool|nil)
Row:declare('country',tq.String|nil)
local stored=tq.catalog{schema=raw.Row,rows={{id=1,flag=false,country='DE'},{id=2}}}
stored.id=Row.id.key[1];stored.flag=Row.flag;stored.country=Row.country
local tables=tq.namespace('witness_tables')
tables.ROWS=stored
Row:require_storage{from={tables.ROWS}}
local output=tq.file_namespace('witness_output')
local shown=Row:with_namespace(output)
shown.key=Row.id.key[1]
shown.support=tq.witness(Row.flag)
shown.total=tq.witness(Row.id.key[1])
shown.explicit=Row.country:is(tq.String):choose(tq.unit,nil)
shown.any_support=Row.flag:is_not():and_(Row.flag:is(tq.Any)):choose(tq.unit,nil)
shown.null_support=Row.flag:is_not():and_(Row.flag:is(nil)):choose(tq.unit,nil)
return shown
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let shown = display(&model, "demo/model.lua");
    assert_eq!(
        column_names(&shown),
        [
            "any_support",
            "explicit",
            "key",
            "null_support",
            "support",
            "total"
        ]
    );
    for (index, nullable) in [(0, true), (1, true), (4, true), (5, false)] {
        let column = &shown["columns"][index];
        assert_eq!(column["nullable"], nullable, "{column}");
        assert!(
            column["type"]["name"].as_str().unwrap().contains("Unit"),
            "{column}"
        );
    }
    let result = aggregate_sql(&model, "demo/model.lua");
    assert!(
        result["sql"].as_str().unwrap().contains("IS NOT NULL"),
        "{result}"
    );
    assert!(result["sql"].as_str().unwrap().contains("CASE"), "{result}");
    assert_eq!(
        sql_execution::check(
            &json!({"tables":[],"queries":[{
                "name":"symbolic unit support",
                "sql":result["sql"], "parameters":result["parameters"],
                "expected":[{"any_support":"all","explicit":"all","key":1,"null_support":null,"support":"all","total":"all"},
                            {"any_support":null,"explicit":null,"key":2,"null_support":null,"support":null,"total":"all"}]
            }]}),
            false
        ),
        1
    );
}

#[test]
fn defined_direct_member_removes_null_but_a_self_relation_does_not() {
    let source = r#"

local ns=tq.use('optional_rows')
ns.Row=tq.dimension{key=tq.Number}
local Row=ns.Row
local declared=Row:with_namespace(ns)
declared.identifier=declared.id.key[1]
declared:declare('optional',tq.String|nil)
declared:declare('parent',Row|nil)
local stored=Row:materialized_as{database='fixture',table='optional_rows'}
stored.id=declared.id.key[1];stored.optional=declared.optional;stored.parent=declared.parent.id.key[1]
local tables=tq.namespace('optional_tables')
tables.ROWS=stored
declared:require_storage{from={tables.ROWS}}
return Row.optional:defined():with_namespace(ns:only{'identifier','optional'})
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let tables = json!([{
        "database":"fixture","name":"optional_rows",
        "fields":[{"name":"id","kind":"number"},{"name":"optional","kind":"string"},{"name":"parent","kind":"number"}],
        "rows":[{"id":1,"optional":"present","parent":null},{"id":2,"optional":null,"parent":1}]
    }]);
    let verify = |report: &Value, nullable, expected: Value| {
        assert_eq!(report["errors"], json!([]), "{report}");
        let shown = display(&model, "demo/model.lua");
        assert_eq!(column_names(&shown), vec!["identifier", "optional"]);
        assert_eq!(shown["columns"][1]["nullable"], nullable, "{shown}");
        let query = aggregate_sql(&model, "demo/model.lua");
        assert_eq!(
            sql_execution::check(
                &json!({"tables":tables,"queries":[{
                    "name":"defined optional facts",
                    "sql":query["sql"],"parameters":query["parameters"],"expected":expected
                }]}),
                false
            ),
            1
        );
    };
    verify(
        &model.rebuild(),
        false,
        json!([{"identifier":1,"optional":"present"}]),
    );
    let related = source.replace("Row.optional:defined()", "Row.parent.optional:defined()");
    verify(
        &model.save("demo/model.lua", &related),
        true,
        json!([{"identifier":2,"optional":null}]),
    );
}

#[test]
fn inverse_key_recovers_catalog_facts_and_an_invalid_key_repairs() {
    let source = r#"

local ns=tq.namespace('inverse_source')
ns.Item=tq.dimension{key=tq.Number}
local Item=ns.Item:with_namespace(ns)
Item.identifier=Item.id.key[1]
Item:declare('account',tq.Number,{inverse=true})
local stored=tq.catalog{schema=ns.Item,rows={{id=1}}}
stored.id=Item.id.key[1]
local tables=tq.namespace('inverse_tables')
tables.ITEMS=stored
Item:with_namespace(ns:only{'identifier'}):require_storage{from={tables.ITEMS}}
local key=Item.id.key[1]:inverse(Item.id.key[1])
return key.id.key[1]:image{'key'}
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let read_key = |expected| {
        let query = aggregate_sql(&model, "demo/model.lua");
        let fixtures = json!({"tables":[],"queries":[{
            "name":"inverse key",
            "sql":query["sql"],"parameters":query["parameters"],"expected":[{"key":expected}]
        }]});
        assert_eq!(sql_execution::check(&fixtures, false), 1);
        query["sql"].clone()
    };
    let initial = model.rebuild();
    assert_eq!(initial["errors"], json!([]), "{initial}");
    let original_sql = read_key(1);
    // An alternate inverse is independent of the stored system key.
    let account_source = source
        .replace("rows={{id=1}}", "rows={{id=1,account=99}}")
        .replace("stored.id=Item.id.key[1]", "stored.id=Item.id.key[1]\nstored.account=Item.account")
        .replace("return key.id.key[1]", "return key:with_namespace(ns).account")
        .replace("ns:only{'identifier'}", "ns:only{'account'}")
        .replace(
            "Item.id.key[1]:inverse(Item.id.key[1])",
            "Item.account:inverse(Item.account)",
        );
    let changed = model.save("demo/model.lua", &account_source);
    assert_eq!(changed["errors"], json!([]), "{changed}");
    for field in ["identifier", "account"] {
        assert_eq!(
            metric(&changed, "inverse_source", field),
            metric(&initial, "inverse_source", field)
        );
    }
    let changed_sql = read_key(99);
    assert_ne!(changed_sql, original_sql);
    let missing_key = account_source.replace("id=1,", "").replace("stored.id=Item.id.key[1]\n", "");
    assert_errors(&model.save("demo/model.lua", &missing_key), &[
        "Item.id.key: ни одна колонка выбранных таблиц не хранит это свойство; добавьте колонку с его формулой"
    ]);
    let broken =
        account_source.replace("'account',tq.Number,{inverse=true}", "'account',tq.Number");
    assert_errors(
        &model.save("demo/model.lua", &broken),
        &["metric is not invertible"],
    );
    let restored = model.save("demo/model.lua", &account_source);
    assert_eq!(restored["errors"], json!([]), "{restored}");
    assert_eq!(read_key(99), changed_sql);
}

#[test]
fn saved_constructor_errors_keep_independent_causes_and_repair() {
    let source = r#"

local ns=tq.namespace('constructor_errors')
ns.Row=tq.dimension{key=tq.Integer}
local Row=ns.Row:with_namespace(ns)
Row:declare('broken',tq.Number|nil,{inverse=true})
Row:declare('healthy',tq.Number)
Row.bad_name=Row.healthy:parameter('', 'Missing name')
Row.bad_description=Row.healthy:parameter('threshold')
Row.bad_branches=Row:case(1)
Row.missing_condition=Row:case{{[2]=1}}
return Row
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let invalid = model.rebuild();
    let errors = invalid["errors"].as_array().unwrap();
    for (needle, line) in [
        (
            "invertible metric cannot return null on its domain",
            "Row:declare('broken'",
        ),
        ("parameter name must be a SQL identifier", "Row.bad_name="),
        (
            "parameter expects a name and description",
            "Row.bad_description=",
        ),
        ("case expects one ordered branch table", "Row.bad_branches="),
        ("case branch needs a condition", "Row.missing_condition="),
    ] {
        let error = errors
            .iter()
            .find(|error| error["message"] == needle)
            .unwrap_or_else(|| panic!("missing {needle}: {errors:?}"));
        let line = source
            .lines()
            .position(|source_line| source_line.starts_with(line))
            .unwrap()
            + 1;
        assert_eq!(error["line"], line, "{error}");
    }
    let healthy = metric(&invalid, "constructor_errors", "healthy");
    let inspected = model.rpc("typeql/inspect", json!({"cell":healthy}));
    assert_eq!(
        inspected["result"]["type"]["Metric"]["result"],
        json!({"Base":{"Builtin":"Number"}})
    );
    let repaired_code = source
        .replace("'broken',tq.Number|nil", "'broken',tq.Number")
        .replace(
            "parameter('', 'Missing name')",
            "parameter('limit', 'Limit')",
        )
        .replace(
            "parameter('threshold')",
            "parameter('threshold', 'Threshold')",
        )
        .replace("Row:case(1)", "Row:case{{true,1}}")
        .replace("Row:case{{[2]=1}}", "Row:case{{true,1}}");
    let repaired = model.save("demo/model.lua", &repaired_code);
    assert_eq!(repaired["errors"], json!([]), "{repaired}");
    assert_eq!(metric(&repaired, "constructor_errors", "healthy"), healthy);
}

#[test]
fn one_project_has_independent_names_and_rows_in_two_stores() {
    let provider = r#"

local data=tq.use('fixture_data').load()
local ns=tq.namespace('shared_model')
ns.Item=tq.dimension{key=tq.Number}
local Item=ns.Item:with_namespace(ns)

Item:declare('amount',tq.Number)
local source=tq.catalog{schema=ns.Item,rows={{id=1,amount=data.amount}}}
source.id=Item.id.key[1];source.amount=Item.amount
local tables=tq.namespace('shared_tables')
tables.ITEMS=source
Item:require_storage{from={tables.ITEMS}}
if data.marker then ns.Marker=tq.String end
ns.query=function() return tq.namespace('shared_model').Item:with_namespace(tq.namespace('shared_model'):only{'amount'}) end
return ns
"#;
    let entry = "return tq.use('shared_model').query()";
    let make = |data| {
        Model::new(&[
            ("demo/model.lua", entry),
            ("demo/provider.lua", provider),
            ("demo/data.lua", data),
        ])
    };
    let left = make("tq.namespace('fixture_data').load=function() return {amount=5,marker=true} end");
    let right = make("tq.namespace('fixture_data').load=function() return {amount=2} end");
    for (model, marker, amount) in [(&left, true, 5), (&right, false, 2), (&left, true, 5)] {
        let report = model.rebuild();
        assert_eq!(report["errors"], json!([]), "{report}");
        assert_eq!(
            report["names"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row[0] == "shared_model" && row[1] == "Marker"),
            marker
        );
        let query = aggregate_sql(model, "demo/model.lua");
        assert_eq!(
            sql_execution::check(
                &json!({"tables":[],"queries":[{
                    "name":"independent stored rows",
                    "sql":query["sql"],"parameters":query["parameters"],"expected":[{"amount":amount}]
                }]}),
                false
            ),
            1
        );
    }
}

/// A bot is a user, so the two namespaces give it two functions under
/// `identifier` and under `name`. The file must say which one it shows.
fn assert_seven_bot_columns(population: &str) {
    let declarations = r#"

local core=tq.use('core',{hide={'identifier','name'}})
local bots=tq.use('bots')
core.User=tq.dimension{key=tq.Number}
core.Bot=tq.dimension(core.User)
local User,Bot=core.User,core.Bot
local user,bot=User:with_namespace(core),Bot:with_namespace(bots)
user.identifier=user.id.key[1]
user:declare('name',tq.String)
user:declare('email',tq.String|nil)
user:declare('registration_date',tq.Date|nil)
user:declare('kind',tq.String)
user:declare('confirmed',tq.Bool|nil)
user.upper_name=user.name:upper()
bot.identifier=bot.id.key[1]
bot:declare('name',tq.String)
"#;
    let source = format!("{declarations}\ncore.OnlyBots={population}\nreturn core.OnlyBots");
    let unhidden = source.replace(",{hide={'identifier','name'}}", "");
    // Importing both namespaces is not an error. Showing a bot is: the
    // display stops at its first ambiguous name.
    let ambiguous = Model::new(&[("demo/model.lua", &unhidden)]);
    assert_eq!(ambiguous.rebuild()["errors"], json!([]));
    let reply = ambiguous.rpc_reply(
        "typeql/explorer",
        json!({"args":["--explorer",json!({"method":"display","selector":{"path":ambiguous.0.join("demo/model.lua")}}).to_string()]}),
    );
    assert_eq!(reply["error"]["data"]["kind"], "ambiguous_metric", "{reply}");
    assert_eq!(reply["error"]["data"]["name"], "identifier", "{reply}");
    let namespaces = reply["error"]["data"]["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .map(|candidate| candidate["namespace"].as_str().unwrap())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(namespaces.into_iter().collect::<Vec<_>>(), ["bots", "core"]);
    let model = Model::new(&[("demo/model.lua", &source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let view = display(&model, "demo/model.lua");
    for name in ["identifier", "name"] {
        let selected = view["columns"]
            .as_array()
            .unwrap()
            .iter()
            .find(|column| column["name"] == name)
            .unwrap();
        assert_eq!(selected["binding"]["cell"], metric(&report, "bots", name));
        assert_ne!(selected["binding"]["cell"], metric(&report, "core", name));
    }
    let selected = view["columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|column| {
            (
                column["name"].as_str().unwrap(),
                column["binding"]["namespace"].as_str().unwrap(),
                column["applicability"].as_str().unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert_eq!(
        selected,
        vec![
            ("confirmed", "core", "full"),
            ("email", "core", "full"),
            ("identifier", "bots", "full"),
            ("kind", "core", "full"),
            ("name", "bots", "full"),
            ("registration_date", "core", "full"),
            ("upper_name", "core", "full"),
        ]
    );
}

#[test]
fn declared_bot_subtype_shows_five_inherited_and_two_chosen_bindings() {
    assert_seven_bot_columns("Bot");
}

#[test]
fn membership_filter_shows_five_inherited_and_two_chosen_bindings() {
    assert_seven_bot_columns("User:filter(User:is(Bot))");
}

/// A membership test narrows the filtered set's type the same way when it
/// is read through a published name or as a true conjunct (semantics §3.2,
/// rules 4 and 5).
#[test]
fn saved_filters_with_published_or_conjoined_predicates_narrow_like_the_direct_test() {
    let source = r#"

local ns=tq.use('filter_types')
ns.User=tq.dimension{key=tq.Integer}
ns.Bot=tq.dimension(ns.User)
local User,Bot=ns.User:with_namespace(ns),ns.Bot
User:declare('active',tq.Bool)
User.is_bot=User:is(Bot)
ns.Direct=User:filter(User:is(Bot))
ns.Alias=User:filter(User.is_bot)
ns.Conjoined=User:filter(User:is(Bot):and_(User.active))
return ns.Alias
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]));
    let set_type = |name| {
        let declaration = report["names"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row[0] == "filter_types" && row[1] == name)
            .unwrap();
        let inspected = model.rpc("typeql/inspect", json!({"cell":declaration[2]["cell"]}));
        let dtype = &inspected["result"]["type"]["Set"];
        assert!(dtype.is_object(), "{name}: {inspected}");
        dtype.clone()
    };
    assert_ne!(set_type("Bot"), set_type("User"));
    assert_eq!(set_type("Direct"), set_type("Bot"));
    assert_eq!(set_type("Alias"), set_type("Bot"));
    assert_eq!(set_type("Conjoined"), set_type("Bot"));
}
