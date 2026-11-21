const CUBE_SOURCE: &str = r#"
local tq=require('typeql')
local schema=tq.namespace('trading')
schema.User=tq.dimension(tq.Number)
schema.Deal=tq.dimension(tq.Number)
local User=schema.User.with_namespace(schema)
local Deal=schema.Deal.with_namespace(schema)
User:declare('id',tq.Number,{inverse=true})
User:declare('label',tq.String)
Deal:declare('id',tq.Number,{inverse=true})
Deal:declare('buyer',schema.User|nil)
Deal:declare('seller',schema.User|nil)
Deal:declare('amount',tq.Number|nil)
local function bind(target, table_name, fields)
  local source=target:materialized_as{database='main',table=table_name}
  local decoder=tq.file_namespace(table_name)
  target:from(source,function(read)
    local raw=read.with_namespace(source.columns)
    local out=read.with_namespace(decoder)
    for _,name in ipairs(fields) do out[name]=raw[name] end
    return out
  end,{identity='id'})
end
bind(User,'users',{'id','label'})
bind(Deal,'deals',{'id','buyer','seller','amount'})
return schema
"#;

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
fn saved_cube_sql_counts_original_rows_and_keeps_equal_user_keys_in_distinct_roles() {
    let query = r#"
local tq=require('typeql')
tq.set_default_namespace(tq.file_namespace('group_keys'))
require('demo.trading')
local schema=tq.namespace('trading')
tq.use(schema)
local Deal=schema.Deal.with_namespace(schema)
local keys={by={buyer=Deal.buyer:cube(),seller=Deal.seller:cube()}}
local paid=require('demo.paid')(Deal,schema)
local ns=tq.file_namespace('output')
local Rows=tq.cube{by=keys.by, namespace=ns, metrics={
  a_paid=paid,total=Deal.amount:sum(keys),mean=Deal.amount:avg(keys),
  distinct=Deal.amount:uniq(keys)}}
local out=Rows.with_namespace(ns)
out.buyer_label=out.buyer.label
return out
"#;
    let paid = r#"
local tq=require('typeql')
tq.set_default_namespace(tq.file_namespace('paid_keys'))
return function(Deal,schema)
  local Paid=Deal:filter(Deal.id:lt(12)).with_namespace(schema)
  return Paid.amount:sum{by={buyer=Paid.buyer:cube(),seller=Paid.seller:cube()}}
end
"#;
    let model = Model::new(&[("demo/trading.lua", CUBE_SOURCE), ("demo/model.lua", query), ("demo/paid.lua", paid)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]));
    let show = display(&model, "demo/model.lua");
    assert!(
        show["dimension"]["type"]["name"]
            .as_str()
            .unwrap()
            .contains("CubeRow")
    );
    let compiled = aggregate_sql(&model, "demo/model.lua");
    for role in ["buyer", "seller"] {
        let axis = show["columns"]
            .as_array()
            .unwrap()
            .iter()
            .find(|column| column["name"] == role)
            .unwrap();
        assert!(axis["type"]["name"].as_str().unwrap().contains("User"));
        assert_eq!(axis["nullable"], true);
        assert_eq!(axis["value"]["kind"], "reference");
    }
    let level = show["columns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|column| column["name"] == "level")
        .unwrap();
    assert_eq!(level["type"]["name"], "CubeLevel");
    assert_eq!(level["nullable"], false);
    assert!(
        compiled["sql"].as_str().unwrap().contains("GROUPING("),
        "{compiled}"
    );
    let expected = [
        (Some("1.0"), Some("1.0"), 10, 10.0, 1, Some(10)),
        (Some("1.0"), Some("2.0"), 40, 20.0, 2, Some(10)),
        (Some("2.0"), Some("1.0"), 50, 50.0, 1, None),
        (Some("1.0"), None, 50, 50.0 / 3.0, 2, Some(20)),
        (Some("2.0"), None, 50, 50.0, 1, None),
        (None, Some("1.0"), 60, 30.0, 2, Some(10)),
        (None, Some("2.0"), 40, 20.0, 2, Some(10)),
        (None, None, 100, 25.0, 3, Some(20)),
    ].map(|(buyer, seller, total, mean, distinct, paid)| {
        let roles = [("buyer", buyer), ("seller", seller)].into_iter()
            .filter_map(|(role, value)| value.map(|_| role)).collect::<Vec<_>>();
        let key = |value: Option<&str>| value.map(|v| v.parse::<f64>().unwrap());
        json!({
            "__typeql_axis_1":buyer,"__typeql_axis_2":seller,
            "__typeql_grouping_1":usize::from(buyer.is_none()),"__typeql_grouping_2":usize::from(seller.is_none()),
            "buyer":key(buyer),"seller":key(seller),
            "buyer_label":buyer.map(|v| if v=="1.0" {"Ivan"}else{"Peter"}),
            "level":json!(roles).to_string(),
            "total":total,"mean":mean,"distinct":distinct,"a_paid":paid
        })
    });
    let fixture = json!({"tables":cube_tables(),"queries":[{"name":"ordered cube rows",
        "sql":compiled["sql"],"parameters":compiled["parameters"],"expected":expected}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
    let reordered = query.replace(
        "buyer=Deal.buyer:cube(),seller=Deal.seller:cube()",
        "seller=Deal.seller:cube(),buyer=Deal.buyer:cube()",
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
    assert_eq!(reordered["grouping"], compiled["grouping"]);
    assert_eq!(reordered["sql"], compiled["sql"]);
    assert!(model.command(&["owner", "stop"]).status.success());
    assert_eq!(
        display(&model, "demo/model.lua")["dimension"],
        show["dimension"]
    );
    let reopened = aggregate_sql(&model, "demo/model.lua");
    assert_eq!(reopened["grouping"], compiled["grouping"]);
    assert_eq!(reopened["sql"], compiled["sql"]);
    let exported = query
        .replace(
            "local ns=tq.file_namespace('output')",
            "local ns=tq.namespace('cube_output')\ntq.use(ns)",
        )
        .replace(
            "local out=Rows.with_namespace(ns)",
            "ns.Rows=Rows\nlocal out=Rows.with_namespace(ns)",
        );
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
    assert!(
        metrics
            .iter()
            .any(|m| m["name"] == "level" && m["typeLabel"] == "CubeLevel")
    );
    let empty = query.replace("local keys=", "Deal=Deal:filter(Deal.id:lt(0)).with_namespace(schema)\nlocal keys=")
        .replace("distinct=Deal.amount:uniq(keys)", "distinct=Deal.amount:uniq(keys), observations=Deal.amount:count(keys),\n  low=Deal.amount:min(keys), high=Deal.amount:max(keys)");
    assert_eq!(model.save("demo/model.lua", &empty)["errors"], json!([]));
    let empty = aggregate_sql(&model, "demo/model.lua");
    assert_eq!(empty["grouping"], compiled["grouping"]);
    let fixture = json!({"tables":cube_tables(),"queries":[{"name":"empty cube population",
    "sql":empty["sql"],"parameters":empty["parameters"],"expected":[{
        "buyer":null,"seller":null,"buyer_label":null,"level":"[]","total":null,"mean":null,
            "distinct":null,"observations":null,"low":null,"high":null,"a_paid":null,
        "__typeql_axis_1":null,"__typeql_axis_2":null,"__typeql_grouping_1":1,"__typeql_grouping_2":1
    }]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn partial_cube_keeps_fixed_axis_and_rename_keeps_grouping_identity() {
    let query = r#"
local tq=require('typeql')
tq.set_default_namespace(tq.file_namespace('group_keys'))
require('demo.trading')
local schema=tq.namespace('trading')
local Deal=schema.Deal.with_namespace(schema)
local by={buyer=Deal.buyer,seller=Deal.seller:cube()}
local output=tq.file_namespace('partial')
local Rows=tq.cube{by=by,namespace=output,metrics={total=Deal.amount:sum{by=by}}}
return Rows.with_namespace(output)
"#;
    let model = Model::new(&[("demo/trading.lua", CUBE_SOURCE), ("demo/model.lua", query)]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let ordinary = display(&model, "demo/model.lua");
    let compiled = aggregate_sql(&model, "demo/model.lua");
    assert_eq!(
        compiled["grouping"]["cube"]["axes"],
        json!([
            {"role":"buyer","key":"__typeql_axis_1","grouping":null},
            {"role":"seller","key":"__typeql_axis_2","grouping":"__typeql_grouping_2"},
        ])
    );
    let renamed_query = query.replace(
        "return Rows.with_namespace(output)",
        "return Rows.with_namespace(output:rename{buyer='customer',total='turnover'})",
    );
    assert_eq!(
        model.save("demo/model.lua", &renamed_query)["errors"],
        json!([])
    );
    let renamed = display(&model, "demo/model.lua");
    assert_eq!(renamed["dimension"], ordinary["dimension"]);
    assert_eq!(renamed["columns"][0]["name"], "customer");
    assert!(
        renamed["columns"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["name"] == "turnover")
    );
    let renamed = aggregate_sql(&model, "demo/model.lua");
    assert_eq!(renamed["grouping"], compiled["grouping"]);
    let expected = [
        ("1.0", Some("1.0"), 10),
        ("1.0", Some("2.0"), 40),
        ("2.0", Some("1.0"), 50),
        ("1.0", None, 50),
        ("2.0", None, 50),
    ]
    .map(|(buyer, seller, turnover)| {
        json!({
            "__typeql_axis_1":buyer,"__typeql_axis_2":seller,
            "customer":buyer.parse::<f64>().unwrap(),"seller":seller.map(|v|v.parse::<f64>().unwrap()),
            "level":if seller.is_some() {r#"["buyer","seller"]"#} else {r#"["buyer"]"#},
            "__typeql_grouping_2":usize::from(seller.is_none()),"turnover":turnover
        })
    });
    let fixture = json!({"tables":cube_tables(),"queries":[{"name":"partial cube, renamed projection",
        "sql":renamed["sql"],"parameters":renamed["parameters"],"expected":expected}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn nested_cube_counts_seller_groups_at_the_selected_subtotal() {
    let body = r#"
local tq=require('typeql')
tq.set_default_namespace(tq.file_namespace('group_keys'))
require('demo.trading')
local schema=tq.namespace('trading')
local Deal=schema.Deal.with_namespace(schema)
local by={buyer=Deal.buyer:cube(),seller=Deal.seller}
local ns=tq.file_namespace('seller_groups')
local Rows=tq.cube{namespace=ns,by=by,metrics={readings=Deal:count{by=by}}}
local groups=Rows.with_namespace(ns)
"#;
    let totals = format!(
        r#"{body}
local selected=Rows:filter(groups.buyer:is()).with_namespace(ns)
local out=tq.Unit.with_namespace(tq.file_namespace('output'))
out.sellers=selected:count()
out.repeats=selected.readings:gte(2):sum()
return out
"#
    );
    let details = format!(
        r#"{body}
local selected=Rows:filter(groups.buyer:is_not()).with_namespace(ns)
local out=schema.User.with_namespace(tq.file_namespace('output'))
out.id=schema.User.with_namespace(schema).id
out.sellers=selected:count{{by={{selected_buyer=selected.buyer}}}}
out.repeats=selected.readings:gte(2):sum{{by={{selected_buyer=selected.buyer}}}}
return out
"#
    );
    let model = Model::new(&[("demo/trading.lua", CUBE_SOURCE), ("demo/model.lua", &totals)]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let sql = aggregate_sql(&model, "demo/model.lua");
    let fixture = json!({"tables":cube_tables(),"queries":[{"name":"seller groups at subtotal",
        "sql":sql["sql"],"parameters":sql["parameters"],
        "expected":[{"sellers":2,"repeats":2}]
    }]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
    let model = Model::new(&[("demo/trading.lua", CUBE_SOURCE), ("demo/model.lua", &details)]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let sql = aggregate_sql(&model, "demo/model.lua");
    let fixture = json!({"tables":cube_tables(),"queries":[{"name":"seller groups at detail",
        "sql":sql["sql"],"parameters":sql["parameters"],
        "expected":[{"id":1,"sellers":2,"repeats":1},{"id":2,"sellers":1,"repeats":0}]
    }]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn metrics_and_builder_methods_can_share_filter_and_count() {
    let query = r#"
local tq=require('typeql')
local schema=require('demo.trading')
local methods=tq.file_namespace('metrics')
tq.set_default_namespace(methods)
tq.use(methods,{only={'count'}})
local deal=schema.Deal.with_namespace(schema)
local D=schema.Deal.with_namespace(methods)
D.filter=7
schema.User.with_namespace(methods).count=99
local selected=D:filter(deal.id:lt(12))
local out=selected.with_namespace(tq.file_namespace('output'))
out.id=deal.id
out.x=D.filter
out.named_count=deal.buyer.count
out.group_count=deal.buyer:count{by={seller=deal.seller}}:at(deal.seller)
return out
"#;
    let model = Model::new(&[("demo/trading.lua", CUBE_SOURCE), ("demo/model.lua", query)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let query = aggregate_sql(&model, "demo/model.lua");
    let fixture = json!({"tables":cube_tables(),"queries":[{
        "name":"metric names shared with methods",
        "sql":query["sql"],"parameters":query["parameters"],"expected":[
            {"id":10,"x":7,"named_count":99,"group_count":2},
            {"id":11,"x":7,"named_count":99,"group_count":2}
        ]
    }]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn named_group_roles_keep_projected_nominal_facts_under_reordering() {
    let query = r#"
local tq=require('typeql')
local schema=require('demo.trading')
tq.use(schema)
local Deal=schema.Deal.with_namespace(schema)
local keys=tq.namespace('sales_keys')
tq.set_default_namespace(keys)
local total=Deal.amount:sum{by={email=Deal.seller.label:lower(),buyer=Deal.buyer}}
local sales=total:defined().with_namespace(keys)
local out=sales.with_namespace(tq.file_namespace('output'))
out.email=sales.email
out.buyer_id=sales.buyer.id
out.amount=total
return out
"#;
    let model = Model::new(&[("demo/trading.lua", CUBE_SOURCE), ("demo/model.lua", query)]);
    let initial = model.rebuild();
    assert_eq!(initial["errors"], json!([]), "{initial}");
    let original = aggregate_sql(&model, "demo/model.lua");
    let reordered = model.save(
        "demo/model.lua",
        &query.replace(
            "email=Deal.seller.label:lower(),buyer=Deal.buyer",
            "buyer=Deal.buyer,email=Deal.seller.label:lower()",
        ),
    );
    assert_eq!(reordered["errors"], json!([]), "{reordered}");
    for name in ["buyer", "email"] {
        assert_eq!(metric(&initial, "sales_keys", name), metric(&reordered, "sales_keys", name));
    }
    let compiled = aggregate_sql(&model, "demo/model.lua");
    assert_eq!(original, compiled);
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
