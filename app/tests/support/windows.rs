const WINDOW_READINGS: &str = r#"

local schema=tq.namespace('readings')
schema.Reading=tq.dimension{key=tq.Integer}
local Reading=schema.Reading:with_namespace(schema)
Reading.key=Reading.id.key[1]
Reading:declare('identifier',tq.Integer)
Reading:declare('sensor',tq.String|nil)
Reading:declare('site',tq.String|nil)
Reading:declare('day',tq.Day)
Reading:declare('value',tq.Number)
Reading:declare('optional_value',tq.Number|nil)
local source=schema.Reading:materialized_as{database='main',table='readings'}
source.key=Reading.id.key[1]
source.id=Reading.identifier
for _,field in ipairs{'sensor','site','day','value','optional_value'} do
  source[field]=Reading[field]
end
local tables=tq.namespace('reading_tables')
tables.READINGS=source
Reading:require_storage{from={tables.READINGS}}
tq.namespace('readings_fixture').schema=function() return schema end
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

local Reading=tq.namespace('readings').Reading:with_namespace(tq.namespace('readings'))
local ns=tq.file_namespace('output')
local ranked=Reading:with_namespace(ns)
local order={Reading.day,Reading.identifier,Reading.key}
ranked.identifier=Reading.identifier
ranked.position=Reading.optional_value:row_number{partition_by=Reading.sensor,order_by=order}
ranked.previous=Reading.optional_value:lag{partition_by=Reading.sensor,order_by=order}
ranked.two_back=Reading.optional_value:lag{partition_by=Reading.sensor,order_by=order,offset=2}
return ranked
"#;
const WINDOW_PLAIN_GROUP: &str = r#"

local Reading=tq.namespace('readings').Reading:with_namespace(tq.namespace('readings'))
local all=Reading.value:sum{by=Reading.day}
local out=all:defined()
local day=Reading.day:image{'day'}
local large=Reading:filter(Reading.value:gte(10)):with_namespace(tq.namespace('readings'))
out.day=day.day
out.value=large.value:sum{by=large.day}
return out
"#;

const WINDOW_GROUP_MODEL: &str = r#"

local Reading=tq.namespace('readings').Reading:with_namespace(tq.namespace('readings'))
local total=Reading.value:sum{by=Reading.day}
local out=total:defined()
local day=Reading.day:image{'day'}
out.day=day.day
out.value=total
out.previous=total:lag{order_by=Reading.day}
out.scoped_previous=out.value:lag{order_by=out.day}
local keys=tq.Day:with_namespace(tq.namespace('window_keys'))
keys.position=total:row_number{order_by=Reading.day}
return out
"#;
const WINDOW_CUBE_MODEL: &str = r#"

local schema=tq.use('readings_fixture').schema()
local Reading=schema.Reading:with_namespace(schema)
local factory=tq.use('probe_cube').build
local out=factory(Reading,tq.namespace('readings'),
  function(input) return {day=input.day,site=input.site} end,
  {'day','site'}, {{'day'},{'day','site'}},
  {value=function(input,key) return input.value:sum{by=key} end})
out.previous=out.value:lag{partition_by=out.site,order_by=out.day}
return out
"#;

#[test]
fn saved_row_windows_keep_grain_under_display_and_predicate_filters() {
    let filtered = WINDOW_ROW_MODEL.replace(
        "return ranked",
        "return Reading:filter(Reading.identifier:eq(2)):with_namespace(ns)",
    );
    let count = WINDOW_ROW_MODEL.replace(
        "return ranked",
        r#"
local prior_day=Reading.day:lag{partition_by=Reading.sensor,order_by=order}
local rows=Reading:filter(prior_day:is_not())
local count=tq.Unit:with_namespace(tq.file_namespace('count'))
count.value=rows:count()
return count
"#,
    );
    let entry = WINDOW_ROW_MODEL.replace(
        "return ranked",
        "\n\nreturn ranked",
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
    let shape = sql_execution::profile(sql);
    assert!(shape.occurrences("partition:ROW_NUMBER") > 0, "{sql}");
    assert!(
        shape.occurrences("function:LAG") > 0 && shape.occurrences("lag_offset:2") > 0,
        "{sql}"
    );
    let fixture = json!({"tables":window_tables(),"queries":[
        {"name":"nullable and offset windows","sql":all["sql"],"parameters":all["parameters"],"expected":[
            {"identifier":1,"position":1,"previous":null,"two_back":null},
            {"identifier":1,"position":2,"previous":10,"two_back":null},
            {"identifier":2,"position":3,"previous":null,"two_back":10},
            {"identifier":3,"position":1,"previous":null,"two_back":null},
            {"identifier":4,"position":1,"previous":null,"two_back":null},
            {"identifier":5,"position":null,"previous":null,"two_back":null}
        ]},
        {"name":"filter after window","sql":only["sql"],"parameters":only["parameters"],"expected":[
            {"identifier":2,"position":3,"previous":null,"two_back":10}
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

#[test]
fn saved_group_and_cube_windows_order_population_keys() {
    let group_entry = WINDOW_GROUP_MODEL.replace(
        "return out",
        "\n\nreturn out",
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
    assert!(
        sql_execution::profile(grouped_sql).occurrences("function:LAG") > 0,
        "{grouped_sql}"
    );
    let grouped_sql = plain["sql"].as_str().unwrap();
    // The query groups: the check of its grouped projections is not vacuous.
    assert!(grouped_sql.contains("GROUP BY"), "{grouped_sql}");
    sql_execution::validate_grouped_projections(grouped_sql);
    let cube = aggregate_sql(&model, "demo/cube.lua");
    let sql = cube["sql"].as_str().unwrap();
    let shape = sql_execution::profile(sql);
    assert!(
        shape.occurrences("function:LAG") > 0 && shape.occurrences("partition:LAG") > 0,
        "{sql}"
    );
    let cube_rows = [
        ("2026-01-01", Some("north"), 20, None),
        ("2026-01-02", Some("north"), 20, Some(20)),
        ("2026-01-01", Some("south"), 7, None),
        ("2026-01-01", None, 27, None),
        ("2026-01-02", None, 20, Some(27)),
    ]
    .map(|(day, site, value, previous)| {
        let level = if site.is_some() { "day,site" } else { "day" };
        json!({
            "day":day,"site":site.unwrap_or("all"),"value":value,"previous":previous,"level":level,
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
