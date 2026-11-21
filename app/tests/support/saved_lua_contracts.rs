//! Saved entrypoint checks for Lua construction and physical binding behavior.
use super::*;

#[test]
fn symbolic_support_uses_unit_and_keeps_false_as_an_observation() {
    let source = r#"
local tq=require('typeql')
local raw=tq.use('witness_input')
raw.Row=tq.dimension(tq.Number)
local Row=raw.Row.with_namespace(raw)
Row:declare('id',tq.Number,{inverse=true})
Row:declare('flag',tq.Bool|nil)
Row:declare('country',tq.String|nil)
local stored=tq.catalog{schema=Row,rows={{id=1,flag=false,country='DE'},{id=2}}}
local decoder=tq.file_namespace('decoded')
Row:from(stored,function(read)
  local source=read.with_namespace(stored.columns)
  local target=read.with_namespace(decoder)
  target.id=source.id
  target.flag=source.flag
  target.country=source.country
  return target
end,{identity='id'})
local output=tq.file_namespace('witness_output')
local shown=Row.with_namespace(output)
shown.key=Row.id
shown.support=tq.witness(Row.flag)
shown.total=tq.witness(Row.id)
shown.explicit=Row.country:is(tq.String):choose(tq.unit,nil)
shown.any_support=Row.flag:is_not():and_(Row.flag:is(tq.Any)):choose(tq.unit,nil)
shown.null_support=Row.flag:is_not():and_(Row.flag:is(nil)):choose(tq.unit,nil)
return shown
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(report["attempt"]["barriers"], 0, "{report}");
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
                "expected":[{"any_support":"unit","explicit":"unit","key":1,"null_support":null,"support":"unit","total":"unit"},
                            {"any_support":null,"explicit":null,"key":2,"null_support":null,"support":null,"total":"unit"}]
            }]}),
            false
        ),
        1
    );
}

#[test]
fn defined_direct_member_removes_null_but_a_self_relation_does_not() {
    let source = r#"
local tq=require('typeql')
local ns=tq.use('optional_rows')
ns.Row=tq.dimension(tq.Number)
local Row=ns.Row
local declared=Row.with_namespace(ns)
declared:declare('id',tq.Number,{inverse=true})
declared:declare('optional',tq.String|nil)
declared:declare('parent',Row|nil)
local stored=declared:materialized_as{database='fixture',table='optional_rows'}
local decoder=tq.file_namespace('decoded')
declared:from(stored,function(read)
  local raw=read.with_namespace(stored.columns)
  local out=read.with_namespace(decoder)
  out.id=raw.id;out.optional=raw.optional;out.parent=raw.parent
  return out
end,{identity='id'})
return Row.optional:defined().with_namespace(ns:only{'id','optional'})
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let tables = json!([{
        "database":"fixture","name":"optional_rows",
        "fields":[{"name":"id","kind":"number"},{"name":"optional","kind":"string"},{"name":"parent","kind":"number"}],
        "rows":[{"id":1,"optional":"present","parent":null},{"id":2,"optional":null,"parent":1}]
    }]);
    let verify = |report: &Value, nullable, expected: Value| {
        assert_eq!(report["errors"], json!([]), "{report}");
        assert_eq!(report["attempt"]["barriers"], 0, "{report}");
        let shown = display(&model, "demo/model.lua");
        assert_eq!(column_names(&shown), vec!["id", "optional"]);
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
        json!([{"id":1,"optional":"present"}]),
    );
    let related = source.replace("Row.optional:defined()", "Row.parent.optional:defined()");
    verify(
        &model.save("demo/model.lua", &related),
        true,
        json!([{"id":2,"optional":null}]),
    );
}

#[test]
fn selected_inverse_key_changes_recovered_facts_and_invalid_key_repairs() {
    let source = r#"
local tq=require('typeql')
local ns=tq.namespace('inverse_source')
ns.Item=tq.dimension(tq.Number)
local Item=ns.Item.with_namespace(ns)
Item:declare('id',tq.Number,{inverse=true})
Item:declare('account',tq.Number,{inverse=true})
local stored=tq.catalog{schema=Item,rows={{id=1,account=99}}}
local decoder=tq.file_namespace('decoded')
Item:from(stored,function(read)
  local raw=read.with_namespace(stored.columns)
  local out=read.with_namespace(decoder)
  out.id=raw.id;out.account=raw.account
  return out
end,{identity='id'})
local shown=tq.file_namespace('shown');tq.set_default_namespace(shown)
local keys=Item:count{by={key=Item}}:defined()
local out=keys.with_namespace(shown)
return out
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let read_key = |expected| {
        let query = aggregate_sql(&model, "demo/model.lua");
        let fixtures = json!({"tables":[],"queries":[{
            "name":"selected inverse key",
            "sql":query["sql"],"parameters":query["parameters"],"expected":[{"key":expected}]
        }]});
        assert_eq!(sql_execution::check(&fixtures, false), 1);
        query["sql"].clone()
    };
    let initial = model.rebuild();
    assert_eq!(initial["errors"], json!([]), "{initial}");
    let original_sql = read_key(1);
    let changed_source = source.replace("identity='id'", "identity='account'");
    let changed = model.save("demo/model.lua", &changed_source);
    assert_eq!(changed["errors"], json!([]), "{changed}");
    for field in ["id", "account"] {
        assert_eq!(
            metric(&changed, "inverse_source", field),
            metric(&initial, "inverse_source", field)
        );
    }
    let changed_sql = read_key(99);
    assert_ne!(changed_sql, original_sql);
    let broken =
        changed_source.replace("'account',tq.Number,{inverse=true}", "'account',tq.Number");
    let report = model.save("demo/model.lua", &broken);
    assert!(
        report["errors"].to_string().contains("invertible"),
        "{report}"
    );
    let restored = model.save("demo/model.lua", &changed_source);
    assert_eq!(restored["errors"], json!([]), "{restored}");
    assert_eq!(read_key(99), changed_sql);
}

#[test]
fn saved_constructor_errors_keep_independent_causes_and_repair() {
    let source = r#"
local tq=require('typeql')
local ns=tq.namespace('constructor_errors')
ns.Row=tq.dimension(tq.Number)
local Row=ns.Row.with_namespace(ns)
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
        ("cannot return null", "Row:declare('broken'"),
        ("parameter name", "Row.bad_name="),
        (
            "parameter expects a name and description",
            "Row.bad_description=",
        ),
        ("case expects one ordered branch table", "Row.bad_branches="),
        ("case branch needs a condition", "Row.missing_condition="),
    ] {
        let error = errors
            .iter()
            .find(|error| error["message"].as_str().unwrap_or("").contains(needle))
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
fn one_required_model_has_independent_names_and_rows_in_two_stores() {
    let provider = r#"
local tq=require('typeql')
local data=require('demo.data')
local ns=tq.namespace('shared_model')
ns.Item=tq.dimension(tq.Number)
local Item=ns.Item.with_namespace(ns)
Item:declare('id',tq.Number,{inverse=true})
Item:declare('amount',tq.Number)
local source=tq.catalog{schema=Item,rows={{id=1,amount=data.amount}}}
local decoded=tq.file_namespace('decoded')
Item:from(source,function(read)
  local raw=read.with_namespace(source.columns)
  local out=read.with_namespace(decoded)
  out.id=raw.id;out.amount=raw.amount
  return out
end,{identity='id'})
if data.marker then ns.Marker=tq.String end
ns.query=function() return Item.with_namespace(ns:only{'amount'}) end
return ns
"#;
    let entry = "return require('demo.provider').query()";
    let make = |data| {
        Model::new(&[
            ("demo/model.lua", entry),
            ("demo/provider.lua", provider),
            ("demo/data.lua", data),
        ])
    };
    let left = make("return {amount=5,marker=true}");
    let right = make("return {amount=2}");
    for (model, marker, amount) in [(&left, true, 5), (&right, false, 2), (&left, true, 5)] {
        let report = model.rebuild();
        assert_eq!(report["errors"], json!([]), "{report}");
        assert_eq!(report["attempt"]["barriers"], 0, "{report}");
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

fn assert_seven_bot_columns(population: &str) {
    let declarations = r#"
local tq=require('typeql')
local core=tq.use('core')
local bots=tq.use('bots')
core.User=tq.dimension(tq.Number)
core.Bot=tq.dimension(tq.Number,{parent=core.User})
local User,Bot=core.User,core.Bot
local user,bot=User.with_namespace(core),Bot.with_namespace(bots)
user:declare('id',tq.Number,{inverse=true})
user:declare('name',tq.String)
user:declare('email',tq.String|nil)
user:declare('registration_date',tq.Date|nil)
user:declare('kind',tq.String)
user:declare('confirmed',tq.Bool|nil)
user.upper_name=user.name:upper()
bot:declare('id',tq.Number,{inverse=true})
bot:declare('name',tq.String)
"#;
    let source = format!("{declarations}\ncore.OnlyBots={population}\nreturn core.OnlyBots");
    let model = Model::new(&[("demo/model.lua", &source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(report["attempt"]["barriers"], 0, "{report}");
    let view = display(&model, "demo/model.lua");
    for name in ["id", "name"] {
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
            ("id", "bots", "full"),
            ("kind", "core", "full"),
            ("name", "bots", "full"),
            ("registration_date", "core", "full"),
            ("upper_name", "core", "full"),
        ]
    );
}

#[test]
fn declared_bot_subtype_keeps_five_inherited_and_two_specific_bindings() {
    assert_seven_bot_columns("Bot");
}

#[test]
fn membership_filter_keeps_five_inherited_and_two_specific_bindings() {
    assert_seven_bot_columns("User:filter(User:is(Bot))");
}

#[test]
fn saved_filters_with_published_or_conjoined_predicates_keep_the_broad_type() {
    let source = r#"
local tq=require('typeql')
local ns=tq.use('filter_types')
ns.User=tq.dimension(tq.Number)
ns.Bot=tq.dimension(tq.Number,{parent=ns.User})
local User,Bot=ns.User.with_namespace(ns),ns.Bot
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
    assert_eq!(set_type("Alias"), set_type("User"));
    assert_eq!(set_type("Conjoined"), set_type("User"));
}
