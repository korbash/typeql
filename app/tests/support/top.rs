const TOP_KEYS: &str = r#"
local tq=require('typeql')
local Reading=require('demo.readings')
local out=Reading.with_namespace(tq.namespace('reading_buckets'))
out.bucket=Reading.sensor:top{by=Reading.value,limit=1,other='Other'}
out.leading_only=Reading.sensor:top{by=Reading.value,limit=1}
return tq.namespace('readings').Reading
"#;

const TOP_GROUPS: &str = r#"
local tq=require('typeql')
local Reading=require('demo.buckets')
tq.use('readings',{only={'value'}})
tq.use('reading_buckets')
local ns=tq.file_namespace('output');tq.set_default_namespace(ns)
local total=Reading.value:sum{by={bucket=Reading.bucket}}
local out=total:defined().with_namespace(ns)
out.value=total
require('demo.row_keys')
require('demo.cube')
require('demo.no_bucket')
require('demo.filtered_input')
require('demo.grouped_input')
return out
"#;

const TOP_ROW_KEYS: &str = r#"
local tq=require('typeql')
local Reading=require('demo.buckets')
tq.use('readings',{only={'key'}})
tq.use('reading_buckets',{only={'bucket'}})
local out=Reading.with_namespace(tq.file_namespace('output'))
out.key=Reading.key
out.bucket=Reading.bucket
return out
"#;

const TOP_FILTERED_INPUT: &str = r#"
local tq=require('typeql')
local Reading=require('demo.readings')
local Selected=Reading:filter(Reading.key:gte(13)).with_namespace(tq.namespace('readings'))
local out=Selected.with_namespace(tq.file_namespace('output'))
out.key=Selected.key
out.bucket=Selected.sensor:top{by=Selected.value,limit=1,other='Other'}
return out
"#;

const TOP_GROUPED_INPUT: &str = r#"
local tq=require('typeql')
local Reading=require('demo.readings')
local ns=tq.file_namespace('output');tq.set_default_namespace(ns)
local score=Reading.value:sum{by={category=Reading.sensor}}
local out=score:defined().with_namespace(ns)
out.score=score
out.bucket=out.category:top{by=out.score,limit=1,other='Other'}
return out
"#;

const TOP_CUBE: &str = r#"
local tq=require('typeql')
tq.set_default_namespace(tq.file_namespace('group_keys'))
local Reading=require('demo.buckets')
tq.use('readings',{only={'value'}})
tq.use('reading_buckets')
local ns=tq.file_namespace('output')
local by={bucket=Reading.bucket:cube()}
local Rows=tq.cube{namespace=ns,by=by,metrics={value=Reading.value:sum{by=by}}}
return Rows.with_namespace(ns)
"#;

#[test]
fn saved_top_ranks_summed_categories_and_labels_every_original_row() {
    let no_bucket = TOP_CUBE.replace("Reading.bucket", "Reading.leading_only");
    let model = Model::new(&[
        ("demo/model.lua", TOP_GROUPS),
        ("demo/readings.lua", WINDOW_READINGS),
        ("demo/buckets.lua", TOP_KEYS),
        ("demo/row_keys.lua", TOP_ROW_KEYS),
        ("demo/cube.lua", TOP_CUBE),
        ("demo/no_bucket.lua", &no_bucket),
        ("demo/filtered_input.lua", TOP_FILTERED_INPUT),
        ("demo/grouped_input.lua", TOP_GROUPED_INPUT),
    ]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let grouped = aggregate_sql(&model, "demo/model.lua");
    let output = model.command(&["sql", "--json"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let cli: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(cli["sql"], grouped["sql"]);
    assert_eq!(cli["parameters"], grouped["parameters"]);
    let rows = aggregate_sql(&model, "demo/row_keys.lua");
    let cube = aggregate_sql(&model, "demo/cube.lua");
    let no_bucket = aggregate_sql(&model, "demo/no_bucket.lua");
    let filtered_input = aggregate_sql(&model, "demo/filtered_input.lua");
    let grouped_input = aggregate_sql(&model, "demo/grouped_input.lua");
    assert_sql_groups_projected_lookups(grouped["sql"].as_str().unwrap());
    assert_sql_groups_projected_lookups(grouped_input["sql"].as_str().unwrap());
    let ranking = rows["sql"].as_str().unwrap();
    assert!(
        ranking.contains("ORDER BY SUM(") && ranking.contains("DESC NULLS LAST,"),
        "{ranking}"
    );
    assert!(
        cube["sql"].as_str().unwrap().contains("GROUPING("),
        "{cube}"
    );
    let group = |bucket: &str, value: u32| json!({"bucket":bucket,"value":value});
    let rollup = |bucket: Option<&str>, value: u32| {
        json!({
            "bucket":bucket,"value":value,
            "__typeql_axis_1":bucket.map(|key| json!(key).to_string()),
            "__typeql_grouping_1":usize::from(bucket.is_none()),
            "level":if bucket.is_some() { "[\"bucket\"]" } else { "[]" }
        })
    };
    let query = |name: &str, compiled: &Value, expected: Value| json!({"name":name,"sql":compiled["sql"],"parameters":compiled["parameters"],"expected":expected});
    let fixture = json!({"tables":window_tables(),"queries":[
        query("sensor buckets", &grouped, json!([group("s1",40),group("Other",15)])),
        query("sensor cube", &cube, json!([rollup(Some("s1"),40),rollup(Some("Other"),15),rollup(None,55)])),
        query("missing category keys leave the cube", &no_bucket, json!([rollup(Some("s1"),40),rollup(None,40)])),
        query("rank on filtered input", &filtered_input, json!([
            {"key":13,"bucket":"s2"},{"key":14,"bucket":"Other"},{"key":15,"bucket":"Other"}
        ])),
        query("rank on grouped input", &grouped_input, json!([
            {"category":"s1","score":40,"bucket":"s1"},{"category":"s2","score":7,"bucket":"Other"},
            {"category":"s3","score":3,"bucket":"Other"}
        ]))
    ]});
    assert_eq!(sql_execution::check(&fixture, false), 5);

    let mut purchases = window_tables();
    purchases[0]["rows"] = json!([
        {"key":1,"id":1,"day":"2026-01-01","sensor":"A","value":60},
        {"key":2,"id":2,"day":"2026-01-01","sensor":"A","value":60},
        {"key":3,"id":3,"day":"2026-01-01","sensor":"B","value":100}
    ]);
    let example = json!({"tables":purchases,"queries":[
        query("purchase row labels", &rows, json!([
            {"key":1,"bucket":"A"},{"key":2,"bucket":"A"},{"key":3,"bucket":"Other"}
        ])),
        query("purchase categories", &grouped, json!([group("A",120),group("Other",100)])),
        query("purchase cube", &cube, json!([rollup(Some("A"),120),rollup(Some("Other"),100),rollup(None,220)]))
    ]});
    assert_eq!(sql_execution::check(&example, false), 3);

    // The storage order is B first, but equal scores are ordered by key.
    purchases[0]["rows"] = json!([
        {"key":3,"id":3,"day":"2026-01-01","sensor":"B","value":120},
        {"key":1,"id":1,"day":"2026-01-01","sensor":"A","value":60},
        {"key":2,"id":2,"day":"2026-01-01","sensor":"A","value":60},
        {"key":4,"id":4,"day":"2026-01-01","sensor":null,"value":500}
    ]);
    let tie = json!({"tables":purchases,"queries":[
        query("category tie and null key", &rows, json!([
            {"key":1,"bucket":"A"},{"key":2,"bucket":"A"},
            {"key":3,"bucket":"Other"},{"key":4,"bucket":"Other"}
        ]))
    ]});
    assert_eq!(sql_execution::check(&tie, false), 1);
}

const NOMINAL_TOP: &str = r#"
local tq=require('typeql')
local ns=tq.namespace('rank_fixture')
ns.Sensor=tq.dimension(tq.String)
ns.Reading=tq.dimension(tq.Integer)
local Reading=ns.Reading.with_namespace(ns)
Reading:declare('key',tq.Integer,{inverse=true})
Reading:declare('sensor',ns.Sensor|nil)
Reading:declare('fallback',ns.Sensor)
Reading:declare('value',tq.Number)
local storage=Reading:materialized_as{database='main',table='readings'}
local decoder=tq.file_namespace('decoder')
Reading:from(storage,function(read)
  local raw=read.with_namespace(storage.columns)
  local out=read.with_namespace(decoder)
  for _,field in ipairs{'key','sensor','fallback','value'} do out[field]=raw[field] end
  return out
end,{identity='key'})
local out=Reading.with_namespace(tq.file_namespace('result'))
out.key=Reading.key
out.bucket=Reading.sensor:top{by=Reading.value,limit=1,other=Reading.fallback}
return out
"#;

#[test]
fn saved_top_requires_a_compatible_fallback_and_positive_limit() {
    let model = Model::new(&[("demo/model.lua", NOMINAL_TOP)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let shown = display(&model, "demo/model.lua");
    let bucket = &shown["columns"][0];
    assert_eq!(bucket["name"], "bucket");
    assert_eq!(bucket["value"]["kind"], "reference");
    assert_eq!(bucket["nullable"], false);
    let compiled = aggregate_sql(&model, "demo/model.lua");
    let fixture = json!({
        "tables":[{"database":"main","name":"readings","fields":[
            {"name":"key","kind":"number"},{"name":"value","kind":"number"},
            {"name":"sensor","kind":"string"},{"name":"fallback","kind":"string"}],
            "rows":[{"key":1,"sensor":"A","value":12,"fallback":"F"},{"key":2,"sensor":"B","value":11,"fallback":"F"}]}],
        "queries":[{"name":"declared nominal fallback","sql":compiled["sql"],"parameters":compiled["parameters"],
                    "expected":[{"key":1,"bucket":"A"},{"key":2,"bucket":"F"}]}]
    });
    assert_eq!(sql_execution::check(&fixture, false), 1);

    for (original, replacement, error) in [
        (
            "other=Reading.fallback",
            "other='Other'",
            "top other must belong to the receiver category type",
        ),
        ("limit=1", "limit=0", "top limit must be a positive integer"),
        (
            "limit=1",
            "limit=1.5",
            "top limit must be a positive integer",
        ),
        ("by=Reading.value", "by='bad'", "top by is not available"),
    ] {
        let report = model.save(
            "demo/model.lua",
            &NOMINAL_TOP.replace(original, replacement),
        );
        assert!(report["errors"].to_string().contains(error), "{report}");
    }
}
