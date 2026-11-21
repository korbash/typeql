const WINDOW_READINGS: &str = r#"
local tq=require('typeql')
local schema=tq.namespace('readings')
schema.Reading=tq.dimension(tq.Integer)
local Reading=schema.Reading.with_namespace(schema)
Reading:declare('key',tq.Integer,{inverse=true})
Reading:declare('id',tq.Integer)
Reading:declare('sensor',tq.String|nil)
Reading:declare('site',tq.String|nil)
Reading:declare('day',tq.Day)
Reading:declare('value',tq.Number)
Reading:declare('optional_value',tq.Number|nil)
local source=Reading:materialized_as{database='main',table='readings'}
local decoded=tq.file_namespace('decoded')
Reading:from(source,function(read)
  local raw=read.with_namespace(source.columns)
  local out=read.with_namespace(decoded)
  for _,field in ipairs{'key','id','sensor','site','day','value','optional_value'} do
    out[field]=raw[field]
  end
  return out
end,{identity='key'})
return Reading
"#;

fn window_tables() -> Value {
    let columns = [
        ("key", "number"),
        ("id", "number"),
        ("sensor", "string"),
        ("site", "string"),
        ("day", "string"),
        ("value", "number"),
        ("optional_value", "number"),
    ]
    .map(|(name, kind)| json!({"name":name,"kind":kind}));
    let rows = [
        (10, 1, Some("s1"), Some("north"), "2026-01-01", 10, Some(10)),
        (11, 1, Some("s1"), Some("north"), "2026-01-01", 10, None),
        (12, 2, Some("s1"), Some("north"), "2026-01-02", 20, Some(20)),
        (13, 3, Some("s2"), Some("south"), "2026-01-01", 7, Some(7)),
        (14, 4, Some("s3"), None, "2026-01-01", 3, Some(3)),
        (15, 5, None, None, "2026-01-01", 5, Some(5)),
    ]
    .map(|(key, id, sensor, site, day, value, optional_value)| {
        json!({
            "key":key,"id":id,"sensor":sensor,"site":site,"day":day,"value":value,
            "optional_value":optional_value
        })
    });
    json!([{"database":"main","name":"readings","fields":columns,"rows":rows}])
}

const WINDOW_ROW_MODEL: &str = r#"
local tq=require('typeql')
local Reading=require('demo.readings')
local ns=tq.file_namespace('output')
local ranked=Reading.with_namespace(ns)
local order={Reading.day,Reading.id,Reading.key}
ranked.id=Reading.id
ranked.position=Reading.optional_value:row_number{partition_by=Reading.sensor,order_by=order}
ranked.previous=Reading.optional_value:lag{partition_by=Reading.sensor,order_by=order}
ranked.two_back=Reading.optional_value:lag{partition_by=Reading.sensor,order_by=order,offset=2}
return ranked
"#;
const WINDOW_PLAIN_GROUP: &str = r#"
local tq=require('typeql')
local Reading=require('demo.readings')
local output=tq.file_namespace('output');tq.set_default_namespace(output)
local total=Reading.value:sum{by={day=Reading.day}}
local out=total:defined().with_namespace(output)
local large=Reading:filter(Reading.value:gte(10)).with_namespace(tq.namespace('readings'))
out.value=large.value:sum{by={large_day=large.day}}
return out.with_namespace(output:only{'day','value'})
"#;

const WINDOW_GROUP_MODEL: &str = r#"
local tq=require('typeql')
local Reading=require('demo.readings')
local output=tq.file_namespace('output');tq.set_default_namespace(output)
local total=Reading.value:sum{by={day=Reading.day}}
local out=total:defined().with_namespace(output)
out.value=total
out.previous=total:lag{order_by=Reading.day}
out.scoped_previous=out.value:lag{order_by=out.day}
local keys=tq.Day.with_namespace(tq.namespace('window_keys'))
keys.position=total:row_number{order_by=Reading.day}
return out
"#;
const WINDOW_CUBE_MODEL: &str = r#"
local tq=require('typeql')
tq.set_default_namespace(tq.file_namespace('group_keys'))
local Reading=require('demo.readings')
local axes={day=Reading.day,site=Reading.site:cube()}
local ns=tq.file_namespace('output')
local cube=tq.cube{namespace=ns,by=axes,metrics={value=Reading.value:sum{by=axes}}}
local out=cube.with_namespace(ns)
out.previous=out.value:lag{partition_by=out.site,order_by=out.day}
return out
"#;

#[test]
fn saved_row_windows_keep_grain_under_display_and_predicate_filters() {
    let filtered = WINDOW_ROW_MODEL.replace(
        "return ranked",
        "return Reading:filter(Reading.id:eq(2)).with_namespace(ns)",
    );
    let count = WINDOW_ROW_MODEL.replace(
        "return ranked",
        r#"
local prior_day=Reading.day:lag{partition_by=Reading.sensor,order_by=order}
local rows=Reading:filter(prior_day:is_not())
local count=tq.Unit.with_namespace(tq.file_namespace('count'))
count.value=rows:count()
return count
"#,
    );
    let entry = WINDOW_ROW_MODEL.replace(
        "return ranked",
        "require('demo.filtered')\nrequire('demo.count')\nreturn ranked",
    );
    let model = Model::new(&[
        ("demo/model.lua", &entry),
        ("demo/readings.lua", WINDOW_READINGS),
        ("demo/filtered.lua", &filtered),
        ("demo/count.lua", &count),
    ]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let all = aggregate_sql(&model, "demo/model.lua");
    let only = aggregate_sql(&model, "demo/filtered.lua");
    let count = aggregate_sql(&model, "demo/count.lua");
    let sql = only["sql"].as_str().unwrap();
    assert!(sql.contains("ROW_NUMBER() OVER (PARTITION BY"), "{sql}");
    assert!(sql.contains("LAG(") && sql.contains(", 2) OVER"), "{sql}");
    let fixture = json!({"tables":window_tables(),"queries":[
        {"name":"nullable and offset windows","sql":all["sql"],"parameters":all["parameters"],"expected":[
            {"id":1,"position":1,"previous":null,"two_back":null},
            {"id":1,"position":2,"previous":10,"two_back":null},
            {"id":2,"position":3,"previous":null,"two_back":10},
            {"id":3,"position":1,"previous":null,"two_back":null},
            {"id":4,"position":1,"previous":null,"two_back":null},
            {"id":5,"position":1,"previous":null,"two_back":null}
        ]},
        {"name":"filter after window","sql":only["sql"],"parameters":only["parameters"],"expected":[
            {"id":2,"position":3,"previous":null,"two_back":10}
        ]},
        {"name":"window as filter","sql":count["sql"],"parameters":count["parameters"],"expected":[{"value":2}]}
    ]});
    assert_eq!(sql_execution::check(&fixture, false), 3);
    let independent = Model::new(&[
        ("demo/model.lua", &filtered),
        ("demo/readings.lua", WINDOW_READINGS),
    ]);
    assert_eq!(
        aggregate_sql(&independent, "demo/model.lua")["sql"],
        only["sql"]
    );
}

fn grouped_cte_count(sql: &str) -> usize {
    use sqlparser::{
        ast::{GroupByExpr, SetExpr, Statement},
        dialect::SnowflakeDialect,
        parser::Parser,
    };
    let statements = Parser::parse_sql(&SnowflakeDialect {}, sql).unwrap();
    let [Statement::Query(query)] = &statements[..] else {
        panic!("expected a query: {sql}");
    };
    query
        .with
        .iter()
        .flat_map(|with| &with.cte_tables)
        .filter(|cte| {
            matches!(
                cte.query.body.as_ref(),
                SetExpr::Select(select) if matches!(
                    &select.group_by, GroupByExpr::Expressions(keys, _) if !keys.is_empty()
                )
            )
        })
        .count()
}

fn assert_sql_groups_projected_lookups(sql: &str) {
    use sqlparser::{
        ast::{Expr, GroupByExpr, Query, SelectItem, SetExpr, Statement},
        dialect::SnowflakeDialect,
        parser::Parser,
    };

    fn check(query: &Query, checked: &mut usize) {
        if let Some(with) = &query.with {
            for cte in &with.cte_tables {
                check(&cte.query, checked);
            }
        }
        let SetExpr::Select(select) = query.body.as_ref() else {
            return;
        };
        let GroupByExpr::Expressions(keys, _) = &select.group_by else {
            return;
        };
        if keys.is_empty() {
            return;
        }
        for item in &select.projection {
            let SelectItem::ExprWithAlias {
                expr: Expr::CompoundIdentifier(parts),
                ..
            } = item
            else {
                continue;
            };
            if parts.last().is_some_and(|part| part.value == "__value") {
                assert!(
                    keys.contains(&Expr::CompoundIdentifier(parts.clone())),
                    "{select}"
                );
                *checked += 1;
            }
        }
    }

    let mut statements = Parser::parse_sql(&SnowflakeDialect {}, sql).unwrap();
    let Statement::Query(query) = statements.pop().unwrap() else {
        panic!("expected a query")
    };
    let mut checked = 0;
    check(&query, &mut checked);
    assert!(
        checked > 0,
        "fixture must project a lookup in a grouped SQL block"
    );
}

#[test]
fn saved_group_and_cube_windows_order_population_keys() {
    let group_entry = WINDOW_GROUP_MODEL.replace(
        "return out",
        "require('demo.cube')\nrequire('demo.plain')\nreturn out",
    );
    let model = Model::new(&[
        ("demo/model.lua", &group_entry),
        ("demo/readings.lua", WINDOW_READINGS),
        ("demo/cube.lua", WINDOW_CUBE_MODEL),
        ("demo/plain.lua", WINDOW_PLAIN_GROUP),
    ]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let rank = model.rpc(
        "typeql/inspect",
        json!({"cell":metric(&report,"window_keys","position")}),
    );
    let result = &rank["result"]["type"]["Metric"]["result"];
    assert_eq!(result["Set"]["tag"], "union", "{rank}");
    let parts = result["Set"]["parts"].as_array().unwrap();
    assert!(
        parts.contains(&json!({"Base":{"Builtin":"Null"}})),
        "{rank}"
    );
    let shown = display(&model, "demo/model.lua");
    assert_eq!(
        column_names(&shown),
        ["day", "previous", "scoped_previous", "value"]
    );
    let columns = shown["columns"].as_array().unwrap();
    assert_eq!(columns[0]["type"]["name"], "Day");
    assert_eq!(columns[0]["nullable"], false);
    assert_eq!(columns[1]["nullable"], true);
    assert_eq!(columns[2]["nullable"], true);
    assert_eq!(columns[3]["nullable"], false);
    let grouped = aggregate_sql(&model, "demo/model.lua");
    let plain = aggregate_sql(&model, "demo/plain.lua");
    let grouped_sql = grouped["sql"].as_str().unwrap();
    assert!(grouped_cte_count(grouped_sql) > 0, "{grouped_sql}");
    assert!(grouped_sql.contains("LAG("), "{grouped_sql}");
    assert_sql_groups_projected_lookups(plain["sql"].as_str().unwrap());
    let cube = aggregate_sql(&model, "demo/cube.lua");
    let sql = cube["sql"].as_str().unwrap();
    assert!(sql.contains("GROUPING(") && sql.contains("LAG("), "{sql}");
    let cube_rows = [
        ("2026-01-01", Some("north"), 20, None),
        ("2026-01-02", Some("north"), 20, Some(20)),
        ("2026-01-01", Some("south"), 7, None),
        ("2026-01-01", None, 27, None),
        ("2026-01-02", None, 20, Some(27)),
    ].map(|(day, site, value, previous)| {
        let roles = if site.is_some() { json!(["day","site"]) } else { json!(["day"]) };
        json!({
            "__typeql_axis_1":json!(day).to_string(),
            "__typeql_axis_2":site.map(|value| json!(value).to_string()),
            "__typeql_grouping_2":usize::from(site.is_none()),
            "day":format!("{day}T00:00:00Z"),"site":site,"value":value,"previous":previous,"level":roles.to_string(),
        })
    });
    let fixture = json!({"tables":window_tables(),"queries":[
        {"name":"window over day groups","sql":grouped["sql"],"parameters":grouped["parameters"],"expected":[
            {"day":"2026-01-01","value":35,"previous":null,"scoped_previous":null},
            {"day":"2026-01-02","value":20,"previous":35,"scoped_previous":35}
        ]},
        {"name":"plain grouped projection","sql":plain["sql"],"parameters":plain["parameters"],"expected":[
            {"day":"2026-01-01","value":20},{"day":"2026-01-02","value":20}
        ]},
        {"name":"window over cube levels","sql":cube["sql"],"parameters":cube["parameters"],"expected":cube_rows}
    ]});
    assert_eq!(sql_execution::check(&fixture, false), 3);
}
