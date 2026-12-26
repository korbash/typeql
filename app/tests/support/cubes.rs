const CUBE_SOURCE: &str = r#"

local schema=tq.namespace('trading')
schema.User=tq.dimension{key=tq.Number}
schema.Deal=tq.dimension{key=tq.Number}
local User=schema.User:with_namespace(schema)
local Deal=schema.Deal:with_namespace(schema)
User:declare('label',tq.String)
Deal:declare('buyer',schema.User|nil)
Deal:declare('seller',schema.User|nil)
Deal:declare('amount',tq.Number|nil)
local tables=tq.namespace('trading_tables')
local count=0
local function bind(target, table_name, fields, references)
  local view=target:with_namespace(schema)
  local stored=target:materialized_as{database='main',table=table_name}
  stored.id=view.id.key[1]
  for _,name in ipairs(fields) do stored[name]=view[name] end
  for _,name in ipairs(references or {}) do stored[name]=view[name]:with_namespace(schema).id.key[1] end
  count=count+1
  local published='T'..count
  tables[published]=stored
  view:require_storage{from={tables[published]}}
end
bind(schema.User,'users',{'label'})
bind(schema.Deal,'deals',{'amount'},{'buyer','seller'})
tq.namespace('trading_fixture').schema=function() return schema end
return schema
"#;

fn user_id(key: &str) -> String {
    format!(r#"{{"type":{{"@base":["trading","User"]}},"key":[{key}]}}"#)
}

fn cube_tables() -> Value {
    json!([
        {"database":"main","name":"users","fields":[{"name":"id","kind":"number"},{"name":"label","kind":"string"}],
            "rows":[{"id":1,"label":"Ivan"},{"id":2,"label":"Peter"}]},
        {"database":"main","name":"deals","fields":[{"name":"id","kind":"number"},{"name":"buyer","kind":"number"},
            {"name":"seller","kind":"number"},{"name":"amount","kind":"number"}],"rows":[
                {"id":10,"buyer":1,"seller":1,"amount":10},
                {"id":11,"buyer":1,"seller":2,"amount":10},
                {"id":12,"buyer":1,"seller":2,"amount":30},
                {"id":13,"buyer":2,"seller":1,"amount":50},
                {"id":14,"buyer":null,"seller":1,"amount":999},
                {"id":15,"buyer":1,"seller":null,"amount":999}
            ]}
    ])
}

#[test]
fn computed_cube_axis_reads_and_groups_its_input_once() {
    let query = r#"

tq.set_default_namespace(tq.file_namespace('group_keys'))
local schema=tq.use('trading_fixture').schema()
tq.use(schema)
local Deal=schema.Deal:with_namespace(schema)
local report=tq.use('probe_cube').build
local function axes(input) return {half=input.amount/2} end
return report(Deal:filter(Deal.id.key[1]:lt(14)),schema,axes,{'half'},{{},{'half'}},{
  n=function(input,key) return input:count{by=key} end,
})
"#;
    let model = Model::new(&[("demo/trading.lua", CUBE_SOURCE), ("demo/model.lua", query)]);
    for (empty, expected) in [
        (
            false,
            json!([
                {"half":"all","level":"","n":4},{"half":"5","level":"half","n":2},
                {"half":"15","level":"half","n":1},{"half":"25","level":"half","n":1}
            ]),
        ),
        (true, json!([{"half":"all","level":"","n":null}])),
    ] {
        if empty {
            assert_eq!(
                model.save("demo/model.lua", &query.replace("lt(14)", "lt(0)"))["errors"],
                json!([])
            );
        } else {
            assert_eq!(model.rebuild()["errors"], json!([]));
        }
        let compiled = aggregate_sql(&model, "demo/model.lua");
        let sql = compiled["sql"].as_str().unwrap();
        assert_eq!(sql.matches("GROUP BY GROUPING SETS").count(), 1, "{sql}");
        assert_eq!(sql.matches("FROM \"main\".\"deals\"").count(), 1, "{sql}");
        assert_eq!(sql.matches("COUNT(").count(), 1, "{sql}");
        assert_eq!(
            sql_execution::check(
                &json!({"tables":cube_tables(),"queries":[{
                    "name":"computed cube","sql":sql,"parameters":compiled["parameters"], "expected":expected
                }]}),
                false
            ),
            1
        );
    }
}

#[test]
fn filtered_cube_constant_axis_shares_grouping_but_only_the_total_survives_empty_input() {
    let query = r#"
tq.set_default_namespace(tq.file_namespace('group_keys'))
local schema=tq.use('observation_fixture').schema()
tq.use(schema)
local O=schema.Observation:with_namespace(schema)
local report=tq.use('probe_cube').build
local function axes(rows) return {bucket=rows.flag:is_not():choose('all','none')} end
return report(O:filter(O.flag),schema,axes,{'bucket'},{{},{'bucket'}},{
  n=function(rows,key) return rows:count{by=key} end,
  sm=function(rows,key) return rows.amount:sum{by=key} end,
})
"#;
    let model = Model::new(&[
        ("demo/observations.lua", AGGREGATE_SOURCE),
        ("demo/model.lua", query),
    ]);
    assert_errors(&model.rebuild(), &[]);
    let compiled = aggregate_sql(&model, "demo/model.lua");
    let sql = compiled["sql"].as_str().unwrap();
    assert_eq!(sql.matches("GROUP BY GROUPING SETS").count(), 1, "{sql}");
    assert_eq!(
        sql.matches("FROM \"main\".\"observations\"").count(),
        1,
        "{sql}"
    );
    assert_eq!(sql.matches("COUNT(").count(), 1, "{sql}");
    assert_eq!(sql.matches("SUM(").count(), 1, "{sql}");

    let check = |sql: &Value, rows: Value, expected: Value| {
        assert_eq!(
            sql_execution::check(
                &json!({"tables":[{"database":"main","name":"observations","fields":[
                    {"name":"id","kind":"number"},{"name":"amount","kind":"number"},
                    {"name":"flag","kind":"boolean"}
                ],"rows":rows}],"queries":[{
                    "name":"constant filtered cube","sql":sql["sql"],
                    "parameters":sql["parameters"],"expected":expected
                }]}),
                false
            ),
            1
        );
    };
    let rows = json!([
        {"id":1,"flag":true,"amount":7},{"id":2,"flag":true,"amount":11},
        {"id":3,"flag":false,"amount":30},{"id":4,"flag":null,"amount":40}
    ]);
    check(
        &compiled,
        rows.clone(),
        json!([
            {"bucket":"all","level":"","n":2,"sm":18},
            {"bucket":"all","level":"bucket","n":2,"sm":18}
        ]),
    );
    for empty in [json!([rows[2], rows[3]]), json!([])] {
        check(
            &compiled,
            empty,
            json!([{"bucket":"all","level":"","n":null,"sm":null}]),
        );
    }

    // IS NOT NULL admits both truth values. Grouping by the flag itself
    // would split a single detail level into two groups.
    let changed = query.replace("filter(O.flag)", "filter(O.flag:is_not())");
    assert_eq!(model.save("demo/model.lua", &changed)["errors"], json!([]));
    let compiled = aggregate_sql(&model, "demo/model.lua");
    check(
        &compiled,
        rows,
        json!([
            {"bucket":"all","level":"","n":3,"sm":48},
            {"bucket":"all","level":"bucket","n":3,"sm":48}
        ]),
    );
}

#[test]
fn saved_cube_sql_counts_original_rows_and_keeps_equal_user_keys_in_distinct_roles() {
    let query = r#"

tq.set_default_namespace(tq.file_namespace('group_keys'))

local schema=tq.namespace('trading')
tq.use(schema)
local Deal=schema.Deal:with_namespace(schema)
local factory=tq.use('probe_cube').build
local function axes(input) return {buyer=input.buyer,seller=input.seller} end
local paid=tq.use('fixture_paid').measure
local Rows=factory(Deal,schema,axes,{'buyer','seller'},
  {{},{'buyer'},{'seller'},{'buyer','seller'}},{
    a_paid=paid,
    total=function(input,key) return input.amount:sum{by=key} end,
    mean=function(input,key) return input.amount:avg{by=key} end,
    distinct=function(input,key) return input.amount:uniq{by=key} end,
  })
Rows.buyer_label=Rows.buyer.label
return Rows
"#;
    let paid = r#"

tq.namespace('fixture_paid').measure=function(input,key,key_at)
  local Paid=input:filter(input.id.key[1]:lt(12)):with_namespace(tq.namespace('trading'))
  return Paid.amount:sum{by=key and key_at(Paid)}
end
"#;
    let model = Model::new(&[
        ("demo/trading.lua", CUBE_SOURCE),
        ("demo/model.lua", query),
        ("demo/paid.lua", paid),
    ]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]));
    let show = display(&model, "demo/model.lua");
    let compiled = aggregate_sql(&model, "demo/model.lua");
    for role in ["buyer", "seller"] {
        let axis = show["columns"]
            .as_array()
            .unwrap()
            .iter()
            .find(|column| column["name"] == role)
            .unwrap();
        assert!(axis["type"]["name"].as_str().unwrap().contains("User"));
        assert!(axis["type"]["name"].as_str().unwrap().contains("Unit"));
        assert_eq!(axis["value"]["kind"], "reference");
    }
    let level = show["columns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|column| column["name"] == "level")
        .unwrap();
    assert_eq!(level["nullable"], false);
    let expected = [
        (Some("1"), Some("1"), 10, 10.0, 1, Some(10)),
        (Some("1"), Some("2"), 40, 20.0, 2, Some(10)),
        (Some("2"), Some("1"), 50, 50.0, 1, None),
        (Some("1"), None, 50, 50.0 / 3.0, 2, Some(20)),
        (Some("2"), None, 50, 50.0, 1, None),
        (None, Some("1"), 60, 30.0, 2, Some(10)),
        (None, Some("2"), 40, 20.0, 2, Some(10)),
        (None, None, 100, 25.0, 3, Some(20)),
    ]
    .map(|(buyer, seller, total, mean, distinct, paid)| {
        let roles = [("buyer", buyer), ("seller", seller)]
            .into_iter()
            .filter_map(|(role, value)| value.map(|_| role))
            .collect::<Vec<_>>();
        let key = |value: Option<&str>| value.map(user_id).unwrap_or_else(|| "all".into());
        json!({
            "buyer":key(buyer),"seller":key(seller),
            "buyer_label":buyer.map(|v| if v=="1" {"Ivan"}else{"Peter"}),
            "level":roles.join(","),
            "total":total,"mean":mean,"distinct":distinct,"a_paid":paid
        })
    });
    let fixture = json!({"tables":cube_tables(),"queries":[{"name":"ordered cube rows",
        "sql":compiled["sql"],"parameters":compiled["parameters"],"expected":expected}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
    let reordered = query.replace(
        "buyer=input.buyer,seller=input.seller",
        "seller=input.seller,buyer=input.buyer",
    );
    assert_eq!(
        model.save("demo/model.lua", &reordered)["errors"],
        json!([])
    );
    assert_eq!(
        display(&model, "demo/model.lua")["dimension"],
        show["dimension"]
    );
    let reordered = aggregate_sql(&model, "demo/model.lua");
    assert_eq!(reordered["sql"], compiled["sql"]);
    assert!(model.command(&["owner", "stop"]).status.success());
    assert_eq!(
        display(&model, "demo/model.lua")["dimension"],
        show["dimension"]
    );
    let reopened = aggregate_sql(&model, "demo/model.lua");
    assert_eq!(reopened["sql"], compiled["sql"]);
    let exported = query.replace("return Rows", "local ns=tq.use('cube_output')\nns:with_fields_in(ns).Rows=Rows\nreturn ns.Rows:with_namespace(ns)");
    let report = model.save("demo/model.lua", &exported);
    assert_eq!(report["errors"], json!([]));
    let named = report["names"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry[0] == "cube_output" && entry[1] == "Rows")
        .unwrap();
    let selector = json!({"method":"open","selector":{"saved":{
        "cell":named[2]["cell"],"namespace":"cube_output","name":"Rows"
    }}});
    let document = model.rpc(
        "typeql/explorer",
        json!({"args":["--explorer",selector.to_string()]}),
    );
    let metrics = document["document"]["metrics"].as_array().unwrap();
    let buyer = metrics.iter().find(|m| m["name"] == "buyer").unwrap();
    let seller = metrics.iter().find(|m| m["name"] == "seller").unwrap();
    assert_ne!(buyer["semanticId"], seller["semanticId"]);
    assert_eq!(buyer["typeLabel"], seller["typeLabel"]);
    assert!(metrics.iter().any(|m| m["name"] == "level"));
    let empty = query.replace("local function axes", "Deal=Deal:filter(Deal.id.key[1]:lt(0)):with_namespace(schema)\nlocal function axes")
        .replace("a_paid=paid,", "a_paid=paid,\n  observations=function(input,key) return input.amount:count{by=key} end,\n  low=function(input,key) return input.amount:min{by=key} end,\n  high=function(input,key) return input.amount:max{by=key} end,");
    assert_eq!(model.save("demo/model.lua", &empty)["errors"], json!([]));
    let empty = aggregate_sql(&model, "demo/model.lua");
    let fixture = json!({"tables":cube_tables(),"queries":[{"name":"empty cube population",
    "sql":empty["sql"],"parameters":empty["parameters"],"expected":[{
        "buyer":"all","seller":"all","buyer_label":null,"level":"","total":null,"mean":null,
            "distinct":null,"observations":null,"low":null,"high":null,"a_paid":null
    }]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn partial_cube_keeps_fixed_axis_and_rename_keeps_grouping_identity() {
    let query = r#"

tq.set_default_namespace(tq.file_namespace('group_keys'))

local schema=tq.use('trading_fixture').schema()
local Deal=schema.Deal:with_namespace(schema)
local factory=tq.use('probe_cube').build
local output=tq.file_namespace('partial')
local Rows=factory(Deal,schema,
  function(input) return {buyer=input.buyer,seller=input.seller} end,
  {'buyer','seller'}, {{'buyer'},{'buyer','seller'}},
  {total=function(input,key) return input.amount:sum{by=key} end})
output:with_fields_in(output).Rows=Rows
Rows=output.Rows
return Rows:with_namespace(output)
"#;
    let model = Model::new(&[("demo/trading.lua", CUBE_SOURCE), ("demo/model.lua", query)]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let ordinary = display(&model, "demo/model.lua");
    let renamed_query = query.replace(
        "return Rows:with_namespace(output)",
        "return Rows:with_namespace(output:rename{buyer='customer',total='turnover'})",
    );
    assert_eq!(
        model.save("demo/model.lua", &renamed_query)["errors"],
        json!([])
    );
    let renamed = display(&model, "demo/model.lua");
    assert_eq!(renamed["dimension"], ordinary["dimension"]);
    assert_eq!(renamed["columns"][0]["name"], "customer");
    assert!(renamed["columns"]
        .as_array()
        .unwrap()
        .iter()
        .any(|c| c["name"] == "turnover"));
    let renamed = aggregate_sql(&model, "demo/model.lua");
    let expected = [
        ("1", Some("1"), 10),
        ("1", Some("2"), 40),
        ("2", Some("1"), 50),
        ("1", None, 50),
        ("2", None, 50),
    ]
    .map(|(buyer, seller, turnover)| {
        json!({
            "customer":user_id(buyer),"seller":seller.map(user_id).unwrap_or_else(|| "all".into()),
            "level":if seller.is_some() {"buyer,seller"} else {"buyer"},
            "turnover":turnover
        })
    });
    let fixture = json!({"tables":cube_tables(),"queries":[{"name":"partial cube, renamed projection",
        "sql":renamed["sql"],"parameters":renamed["parameters"],"expected":expected}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn nested_cube_counts_seller_groups_at_the_selected_subtotal() {
    let body = r#"

tq.set_default_namespace(tq.file_namespace('group_keys'))

local schema=tq.use('trading_fixture').schema()
local Deal=schema.Deal:with_namespace(schema)
local factory=tq.use('probe_cube').build
local ns=tq.file_namespace('seller_groups')
local Rows=factory(Deal,schema,
  function(input) return {buyer=input.buyer,seller=input.seller} end,
  {'buyer','seller'}, {{'seller'},{'buyer','seller'}},
  {readings=function(input,key) return input:count{by=key} end})
ns:with_fields_in(ns).Rows=Rows
Rows=ns.Rows
local groups=Rows:with_namespace(ns)
"#;
    let totals = format!(
        r#"{body}
local selected=Rows:filter(groups.level:eq('seller')):with_namespace(ns)
local out=tq.Unit:with_namespace(tq.file_namespace('output'))
out.sellers=selected:count()
local repeated=selected:filter(selected.readings:gte(2))
out.repeats=repeated:count()
return out
"#
    );
    let details = format!(
        r#"{body}
local selected=Rows:filter(groups.level:eq('buyer,seller')):with_namespace(ns)
local buyer=selected.buyer
local out=schema.User:with_namespace(tq.file_namespace('output'))
out.identifier=schema.User:with_namespace(schema).id.key[1]
out.sellers=selected:count{{by=buyer}}
local repeated=selected:filter(selected.readings:gte(2)):with_namespace(ns)
out.repeats=repeated:count{{by=repeated.buyer}}
return out
"#
    );
    let model = Model::new(&[
        ("demo/trading.lua", CUBE_SOURCE),
        ("demo/model.lua", &totals),
    ]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let sql = aggregate_sql(&model, "demo/model.lua");
    let fixture = json!({"tables":cube_tables(),"queries":[{"name":"seller groups at subtotal",
        "sql":sql["sql"],"parameters":sql["parameters"],
        "expected":[{"sellers":2,"repeats":2}]
    }]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
    let model = Model::new(&[
        ("demo/trading.lua", CUBE_SOURCE),
        ("demo/model.lua", &details),
    ]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let sql = aggregate_sql(&model, "demo/model.lua");
    let fixture = json!({"tables":cube_tables(),"queries":[{"name":"seller groups at detail",
        "sql":sql["sql"],"parameters":sql["parameters"],
        "expected":[{"identifier":1,"sellers":2,"repeats":1},{"identifier":2,"sellers":1,"repeats":null}]
    }]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn metrics_and_builder_methods_can_share_filter_and_count() {
    let query = r#"

local schema=tq.use('trading_fixture').schema()
local methods=tq.file_namespace('metrics')
tq.set_default_namespace(methods)
tq.use(methods,{only={'count'}})
local deal=schema.Deal:with_namespace(schema)
local D=schema.Deal:with_namespace(methods)
D.filter=7
schema.User:with_namespace(methods).count=99
local out=D:filter(deal.id.key[1]:lt(12))
out.identifier=deal.id.key[1]
out.x=D.filter
out.named_count=deal.buyer.count
out.group_count=deal.buyer:count{by=deal.seller}:at(deal.seller)
return out
"#;
    let model = Model::new(&[("demo/trading.lua", CUBE_SOURCE), ("demo/model.lua", query)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let query = aggregate_sql(&model, "demo/model.lua");
    let fixture = json!({"tables":cube_tables(),"queries":[{
        "name":"metric names shared with methods",
        "sql":query["sql"],"parameters":query["parameters"],"expected":[
            {"identifier":10,"x":7,"named_count":99,"group_count":2},
            {"identifier":11,"x":7,"named_count":99,"group_count":2}
        ]
    }]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn named_group_roles_keep_projected_nominal_facts_under_reordering() {
    let query = r#"

local schema=tq.use('trading_fixture').schema()
tq.use(schema)
local Deal=schema.Deal:with_namespace(schema)
local keys=tq.namespace('sales_keys')
tq.set_default_namespace(keys)
local bought=Deal:filter(Deal.buyer:is_not()):with_namespace(schema)
local rows=bought:filter(bought.seller.label:lower():is_not()):with_namespace(schema)
local key=tq.tuple{email=rows.seller.label:lower(),buyer=rows.buyer}
local sales=key:image()
sales.buyer_id=sales.buyer.id.key[1]
sales.amount=rows.amount:sum{by=key}
keys:with_fields_in(keys).Sales=sales
return keys.Sales:with_namespace(keys:hide{'buyer'})
"#;
    let model = Model::new(&[("demo/trading.lua", CUBE_SOURCE), ("demo/model.lua", query)]);
    let initial = model.rebuild();
    assert_eq!(initial["errors"], json!([]), "{initial}");
    let original = aggregate_sql(&model, "demo/model.lua");
    let reordered = model.save(
        "demo/model.lua",
        &query.replace(
            "email=rows.seller.label:lower(),buyer=rows.buyer",
            "buyer=rows.buyer,email=rows.seller.label:lower()",
        ),
    );
    assert_eq!(reordered["errors"], json!([]), "{reordered}");
    for name in ["buyer", "email"] {
        assert_eq!(
            metric(&initial, "sales_keys", name),
            metric(&reordered, "sales_keys", name)
        );
    }
    let compiled = aggregate_sql(&model, "demo/model.lua");
    assert_same_recompiled_query(original, &initial, &compiled, &reordered);
    let fixture = json!({"tables":cube_tables(),"queries":[{
        "name":"named ordinary group with a nominal buyer and a computed key",
        "sql":compiled["sql"],"parameters":compiled["parameters"],"expected":[
            {"email":"ivan","buyer_id":1,"amount":10},
            {"email":"peter","buyer_id":1,"amount":40},
            {"email":"ivan","buyer_id":2,"amount":50}
        ]
    }]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn reference_display_uses_a_label_without_changing_nominal_group_keys() {
    let source = r#"

local schema = tq.use('trading_fixture').schema()
local User = schema.User
local Deal = schema.Deal:with_namespace(schema)
local People = Deal.buyer:image{'actor'}
People.orders = Deal:count{by=Deal.buyer}
People.person = People.actor:literal('same')
local result=tq.file_namespace('groups')
result:with_fields_in(result).Rows=People
return result.Rows:with_namespace(result:only{'orders','person'})
"#;
    let model = Model::new(&[
        ("demo/model.lua", source),
        ("demo/trading.lua", CUBE_SOURCE),
    ]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(
        column_names(&display(&model, "demo/model.lua")),
        ["orders", "person"]
    );
    let query = aggregate_sql(&model, "demo/model.lua");
    let aggregated = source.replace("People.actor:literal('same')", "People.orders");
    assert_eq!(
        model.save("demo/model.lua", &aggregated)["errors"],
        json!([])
    );
    let aggregate = aggregate_sql(&model, "demo/model.lua");
    let fixture = json!({
        "tables":cube_tables(),
        "queries":[{"name":"same label for different people","sql":query["sql"],
                    "parameters":query["parameters"],
                    "expected":[{"orders":4,"person":"same"},{"orders":1,"person":"same"}]},
                   {"name":"aggregate label","sql":aggregate["sql"],
                    "parameters":aggregate["parameters"],
                    "expected":[{"orders":4,"person":4},{"orders":1,"person":1}]}]
    });
    assert_eq!(sql_execution::check(&fixture, false), 2);
}

#[test]
fn explicit_report_inherits_a_bound_parent_label_and_rejects_old_settings() {
    let schema = CUBE_SOURCE
        .replace(
            "Deal:declare('seller',schema.User|nil)",
            "schema.Member=tq.dimension(schema.User)\nDeal:declare('seller',schema.Member|nil)",
        )
        .replace(
            "bind(schema.User,'users',{'label'})",
            "bind(schema.User,'users',{'label'})\nbind(schema.Member,'users',{'label'})",
        );
    let source = r#"

local schema=tq.use('trading')
local User=schema.User:with_namespace(schema)
local Deal=schema.Deal:with_namespace(schema)
local out=Deal:with_namespace(tq.namespace('out'))
out.seller=Deal.seller:with_namespace(schema).label
out.row=Deal.id.key[1]
return out
"#;
    let model = Model::new(&[("demo/model.lua", source), ("demo/trading.lua", &schema)]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let query = aggregate_sql(&model, "demo/model.lua");
    let fixture = json!({
        "tables":cube_tables(),
        "queries":[{"name":"inherited bound label","sql":query["sql"],
                    "parameters":query["parameters"],
                    "expected":[{"row":10,"seller":"Ivan"},{"row":11,"seller":"Peter"},
                                {"row":12,"seller":"Peter"},{"row":13,"seller":"Ivan"},
                                {"row":14,"seller":"Ivan"},{"row":15,"seller":null}]}]
    });
    assert_eq!(sql_execution::check(&fixture, false), 1);
    for label in ["User.id.key[1]:inverse(User.id.key[1])", "tq.tuple(User.label, User.id.key[1])"] {
        let invalid = source.replace(
            "local out=",
            &format!("schema.User._value={label}\nlocal out="),
        );
        let report = model.save("demo/model.lua", &invalid);
        let errors = report["errors"].as_array().unwrap();
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert_eq!(
            errors[0]["message"],
            "_value has been removed. Select id or an explicit metric in the report"
        );
    }
    let mixed = source.replace(
        "out.seller=Deal.seller:with_namespace(schema).label",
        "local seller=Deal.seller:with_namespace(schema)\nout.seller=Deal:case{{seller.id.key[1]:eq(1), seller.label}, default=seller.id.key[1]}",
    );
    assert_eq!(model.save("demo/model.lua", &mixed)["errors"], json!([]));
    let query = aggregate_sql(&model, "demo/model.lua");
    let fixture = json!({
        "tables":cube_tables(),
        "queries":[{"name":"mixed inherited label","sql":query["sql"],
                    "parameters":query["parameters"],
                    "expected":[{"row":10,"seller":"Ivan"},{"row":11,"seller":"2"},
                                {"row":12,"seller":"2"},{"row":13,"seller":"Ivan"},
                                {"row":14,"seller":"Ivan"},{"row":15,"seller":null}]}]
    });
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn display_label_does_not_merge_independent_roots_with_equal_ids() {
    let schema = CUBE_SOURCE
        .replace("schema.Deal=tq.dimension{key=tq.Number}", "schema.Deal=tq.dimension{key=tq.Number}\nschema.Bot=tq.dimension{key=tq.Number}")
        .replace(
            "Deal:declare('seller',schema.User|nil)",
            "local Bot=schema.Bot:with_namespace(schema)\nBot:declare('label',tq.String)\nDeal:declare('seller',schema.Bot|nil)",
        )
        .replace(
            "bind(schema.User,'users',{'label'})",
            "bind(schema.User,'users',{'label'})\nbind(schema.Bot,'users',{'label'})",
        );
    let source = r#"
local schema=tq.use('trading_fixture').schema()
local User=schema.User:with_namespace(schema)
local Bot=schema.Bot:with_namespace(schema)
local Deal=schema.Deal:with_namespace(schema)
local ref=Deal:case{{Deal.id.key[1]:lt(12),Deal.buyer},default=Deal.seller}
local People=ref:image{'actor'}
People.orders=Deal:count{by=ref}
local actor=People.actor:with_namespace(schema)
People.person=actor.label
local result=tq.file_namespace('groups')
result:with_fields_in(result).Rows=People
return result.Rows:with_namespace(result:only{'orders','person'})
"#;
    let model = Model::new(&[("demo/model.lua", source), ("demo/trading.lua", &schema)]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let query = aggregate_sql(&model, "demo/model.lua");
    let different_types = source.replace("People.person=actor.label", "People.person=People:case{{actor:is(schema.User),actor.label},default=actor.id.key[1]}");
    assert_eq!(
        model.save("demo/model.lua", &different_types)["errors"],
        json!([])
    );
    let mixed = aggregate_sql(&model, "demo/model.lua");
    let corrected = source.replace("People.person=actor.label", "People.person=actor:literal('same')");
    assert_eq!(
        model.save("demo/model.lua", &corrected)["errors"],
        json!([])
    );
    let explicit = aggregate_sql(&model, "demo/model.lua");
    let fixture = json!({
        "tables":cube_tables(),
        "queries":[{"name":"two bases with the same ID and label","sql":query["sql"],
                    "parameters":query["parameters"],
                    "expected":[{"person":"Ivan","orders":2},{"person":"Ivan","orders":2},
                                {"person":"Peter","orders":1}]},
                   {"name":"different label types yield text","sql":mixed["sql"],
                    "parameters":mixed["parameters"],
                    "expected":[{"person":"Ivan","orders":2},{"person":"1","orders":2},
                                {"person":"2","orders":1}]},
                   {"name":"explicit common scalar rule","sql":explicit["sql"],
                    "parameters":explicit["parameters"],
                    "expected":[{"person":"same","orders":2},{"person":"same","orders":2},
                                {"person":"same","orders":1}]}]
    });
    assert_eq!(sql_execution::check(&fixture, false), 3);
}

#[test]
fn report_selects_a_common_parent_label_or_an_explicit_union_label() {
    let schema = CUBE_SOURCE
        .replace(
            "Deal:declare('buyer',schema.User|nil)",
            "schema.Guest=tq.dimension(schema.User)\nDeal:declare('buyer',schema.Guest|nil)",
        )
        .replace(
            "Deal:declare('seller',schema.User|nil)",
            "schema.Member=tq.dimension(schema.User)\nDeal:declare('seller',schema.Member|nil)",
        )
        .replace(
            "bind(schema.User,'users',{'label'})",
            "bind(schema.User,'users',{'label'})\nbind(schema.Guest,'users',{'label'})\nbind(schema.Member,'users',{'label'})",
        );
    let source = r#"

local schema=tq.use('trading')
local User=schema.User:with_namespace(schema)
local Deal=schema.Deal:with_namespace(schema)
local out=Deal:with_namespace(tq.namespace('out'))
local person=Deal:case{{Deal.id.key[1]:lt(12),Deal.buyer},default=Deal.seller}
out.person=person:with_namespace(schema).label
out.seller=Deal:case{{Deal.seller:is_not(),'member'}}
out.row=Deal.id.key[1]
return out
"#;
    let model = Model::new(&[("demo/model.lua", source), ("demo/trading.lua", &schema)]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let previous = display(&model, "demo/model.lua");
    let inherited = aggregate_sql(&model, "demo/model.lua");
    let configured = source.replace("person:with_namespace(schema).label", "Deal:case{{person:is_not(),'shared'}}");
    assert_eq!(
        model.save("demo/model.lua", &configured)["errors"],
        json!([])
    );
    assert_eq!(column_names(&display(&model, "demo/model.lua")), column_names(&previous));
    let exact = aggregate_sql(&model, "demo/model.lua");
    let expected = [
        (10, Some("Ivan"), Some("member")),
        (11, Some("Ivan"), Some("member")),
        (12, Some("Peter"), Some("member")),
        (13, Some("Ivan"), Some("member")),
        (14, Some("Ivan"), Some("member")),
        (15, None, None),
    ];
    let expected_rows = |explicit| {
        expected.map(|(row, person, seller)| {
            json!({"row":row,"person":person.map(|name| if explicit {"shared"} else {name}),
               "seller":seller})
        })
    };
    let fixture = json!({
        "tables":cube_tables(),
        "queries":[
            {"name":"label of the common parent","sql":inherited["sql"],
             "parameters":inherited["parameters"],"expected":expected_rows(false)},
            {"name":"label of the exact union","sql":exact["sql"],
             "parameters":exact["parameters"],"expected":expected_rows(true)}
        ]
    });
    assert_eq!(sql_execution::check(&fixture, false), 2);
}
