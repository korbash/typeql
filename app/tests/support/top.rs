const TOP_KEYS: &str = r#"

local Reading=tq.namespace('readings').Reading:with_namespace(tq.namespace('readings'))
local out=Reading:with_namespace(tq.namespace('reading_buckets'))
out.bucket=Reading.sensor:top{by=Reading.value,limit=1,other='Other'}
out.leading_only=Reading.sensor:top{by=Reading.value,limit=1}
return tq.namespace('readings').Reading
"#;

const TOP_GROUPS: &str = r#"

local Reading=tq.namespace('readings').Reading
tq.use('readings',{only={'value'}})
tq.use('reading_buckets')
local ns=tq.file_namespace('output');tq.set_default_namespace(ns)
local total=Reading.value:sum{by=Reading.bucket}
local out=total:defined()
local key=Reading.bucket:image{'bucket'}
out.bucket=key.bucket
out.value=total





return out
"#;

const TOP_ROW_KEYS: &str = r#"

local Reading=tq.namespace('readings').Reading
tq.use('readings',{only={'key'}})
tq.use('reading_buckets',{only={'bucket'}})
local out=Reading:with_namespace(tq.file_namespace('output'))
out.key=Reading.key
out.bucket=Reading.bucket
return out
"#;

const TOP_FILTERED_INPUT: &str = r#"

local Reading=tq.namespace('readings').Reading:with_namespace(tq.namespace('readings'))
local out=Reading:filter(Reading.key:gte(13))
local Selected=out:with_namespace(tq.namespace('readings'))
out.key=Selected.key
out.bucket=Selected.sensor:top{by=Selected.value,limit=1,other='Other'}
return out
"#;

const TOP_GROUPED_INPUT: &str = r#"

local Reading=tq.namespace('readings').Reading:with_namespace(tq.namespace('readings'))
local ns=tq.file_namespace('output');tq.set_default_namespace(ns)
local score=Reading.value:sum{by=Reading.sensor}
local out=score:defined()
local key=Reading.sensor:image{'category'}
out.category=key.category
out.score=score
out.bucket=out.category:top{by=out.score,limit=1,other='Other'}
return out
"#;

const TOP_CUBE: &str = r#"

tq.set_default_namespace(tq.file_namespace('group_keys'))
local Reading=tq.use('readings_fixture').schema().Reading
tq.use('readings',{only={'value'}})
tq.use('reading_buckets')
local ns=tq.file_namespace('output')
local factory=tq.use('probe_cube').build
return factory(Reading,nil,function(input) return {bucket=input.bucket} end,
  {'bucket'}, {{},{'bucket'}},
  {value=function(input,key) return input.value:sum{by=key} end})
"#;

#[test]
fn saved_top_ranks_summed_categories_and_labels_every_original_row() {
    let no_bucket = TOP_CUBE.replace("input.bucket", "input.leading_only");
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
    let output = model.command(&["sql", "demo/model.lua", "--json"]);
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
    let grouped_sql = grouped["sql"].as_str().unwrap();
    // The query groups: the check of its grouped projections is not vacuous.
    assert!(grouped_sql.contains("GROUP BY"), "{grouped_sql}");
    sql_execution::validate_grouped_projections(grouped_sql);
    let grouped_sql = grouped_input["sql"].as_str().unwrap();
    // The query groups: the check of its grouped projections is not vacuous.
    assert!(grouped_sql.contains("GROUP BY"), "{grouped_sql}");
    sql_execution::validate_grouped_projections(grouped_sql);
    let ranking = rows["sql"].as_str().unwrap();
    assert!(
        ranking.contains("ORDER BY SUM(") && ranking.contains("DESC NULLS LAST,"),
        "{ranking}"
    );
    let group = |bucket: &str, value: u32| json!({"bucket":bucket,"value":value});
    let rollup = |bucket: Option<&str>, value: u32| {
        json!({
            "bucket":bucket.unwrap_or("all"),"value":value,
            "level":if bucket.is_some() { "bucket" } else { "" }
        })
    };
    let query = |name: &str, compiled: &Value, expected: Value| json!({"name":name,"sql":compiled["sql"],"parameters":compiled["parameters"],"expected":expected});
    let fixture = json!({"tables":window_tables(),"queries":[
        // A reading without a sensor keeps a null bucket (strict top) and leaves the groups.
        query("sensor buckets", &grouped, json!([group("s1",40),group("Other",10)])),
        query("sensor cube", &cube, json!([rollup(Some("s1"),40),rollup(Some("Other"),10),rollup(None,50)])),
        query("missing category keys leave the cube", &no_bucket, json!([rollup(Some("s1"),40),rollup(None,40)])),
        query("rank on filtered input", &filtered_input, json!([
            {"key":13,"bucket":"s2"},{"key":14,"bucket":"Other"},{"key":15,"bucket":null}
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
            {"key":3,"bucket":"Other"},{"key":4,"bucket":null}
        ]))
    ]});
    assert_eq!(sql_execution::check(&tie, false), 1);
}

const NOMINAL_TOP: &str = r#"

local ns=tq.namespace('rank_fixture')
tq.use(ns, {only={'identifier'}})
ns.Sensor=tq.dimension{key=tq.String}
ns.Reading=tq.dimension{key=tq.Integer}
ns.Sensor:with_namespace(ns).identifier=ns.Sensor:with_namespace(ns).id.key[1]
local Reading=ns.Reading:with_namespace(ns)
Reading.key=Reading.id.key[1]
Reading:declare('sensor',ns.Sensor|nil)
Reading:declare('fallback',ns.Sensor)
Reading:declare('value',tq.Number)
local tables=tq.namespace('rank_tables')
local sensors=ns.Sensor:materialized_as{database='main',table='sensors'}
sensors.id=ns.Sensor:with_namespace(ns).id.key[1]
tables.SENSORS=sensors
ns.Sensor:with_namespace(ns):require_storage{from={tables.SENSORS}}
local storage=ns.Reading:materialized_as{database='main',table='readings'}
storage.key=Reading.id.key[1]
storage.sensor=Reading.sensor:with_namespace(ns).id.key[1]
storage.fallback=Reading.fallback:with_namespace(ns).id.key[1]
storage.value=Reading.value
tables.READINGS=storage
Reading:require_storage{from={tables.READINGS}}
local out=Reading:with_namespace(tq.file_namespace('result'))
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
    // A reading without a sensor keeps a null bucket (strict top).
    assert_eq!(bucket["nullable"], true);
    let compiled = aggregate_sql(&model, "demo/model.lua");
    let fixture = json!({
        "tables":[{"database":"main","name":"readings","fields":[
            {"name":"key","kind":"number"},{"name":"value","kind":"number"},
            {"name":"sensor","kind":"string"},{"name":"fallback","kind":"string"}],
            "rows":[{"key":1,"sensor":"A","value":12,"fallback":"F"},{"key":2,"sensor":"B","value":11,"fallback":"F"}]},
            {"database":"main","name":"sensors","fields":[{"name":"id","kind":"string"}],
            "rows":[{"id":"A"},{"id":"B"},{"id":"F"}]}],
        "queries":[{"name":"declared nominal fallback","sql":compiled["sql"],"parameters":compiled["parameters"],
                    "expected":[{"key":1,"bucket":r#"{"type":{"@base":["rank_fixture","Sensor"]},"key":["A"]}"#},
                                {"key":2,"bucket":r#"{"type":{"@base":["rank_fixture","Sensor"]},"key":["F"]}"#}]}]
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
        (
            "by=Reading.value",
            "by='bad'",
            "top by is not available for metric type String",
        ),
    ] {
        let report = model.save(
            "demo/model.lua",
            &NOMINAL_TOP.replace(original, replacement),
        );
        assert!(has_error(&report, error), "{report}");
    }
}
