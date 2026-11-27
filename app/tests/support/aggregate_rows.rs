const AGGREGATE_SOURCE: &str = r#"
local tq=require('typeql')
local schema=tq.namespace('observations')
schema.Group=tq.dimension()
schema.Observation=tq.dimension()
local Group=schema.Group:with_namespace(schema)
local Observation=schema.Observation:with_namespace(schema)
Group:declare('id',tq.Number,{inverse=true})
Observation:declare('id',tq.Number,{inverse=true})
Observation:declare('group',schema.Group|nil)
Observation:declare('amount',tq.Number|nil)
Observation:declare('flag',tq.Bool|nil)
Observation:declare('note',tq.String|nil)
Observation:declare('day',tq.Date|nil)
local tables=tq.namespace('observation_tables')
local groups=schema.Group:materialized_as{database='main',table='groups'}
groups.id=Group.id
tables.GROUPS=groups
Group:from{tables.GROUPS}
local observations=schema.Observation:materialized_as{database='main',table='observations'}
observations.id=Observation.id
observations.group=Observation.group:with_namespace(schema).id
for _,name in ipairs{'amount','flag','note','day'} do observations[name]=Observation[name] end
tables.OBSERVATIONS=observations
Observation:from{tables.OBSERVATIONS}
return schema
"#;

const AGGREGATE_QUERY: &str = r#"
local tq=require('typeql')
require('demo.observations')
local schema=tq.namespace('observations')
local Observation=schema.Observation:with_namespace(schema)
local out=schema.Group:with_namespace(tq.file_namespace('totals'))
out.id=schema.Group:with_namespace(schema).id
tq.set_default_namespace(tq.file_namespace('group_keys'))
local key={by=Observation.group}
out.total=Observation.amount:sum(key)
out.amounts=Observation.amount:count(key)
out.distinct_amounts=Observation.amount:uniq(key)
out.mean=Observation.amount:avg(key)
out.low=Observation.amount:min(key)
out.high=Observation.amount:max(key)
out.facts=Observation:count(key)
out.earliest=Observation.day:min(key)
out.latest=Observation.day:max(key)
out.month=out.earliest:to_month()
out.latest_day=out.latest:to_day()
out.flags=Observation.flag:count(key)
out.flag_values=Observation.flag:uniq(key)
out.notes=Observation.note:count(key)
out.note_min=Observation.note:min(key)
require('demo.total_zero')
require('demo.total_all_null')
require('demo.total_no_facts')
require('demo.populated')
return out
"#;

const POPULATED_GROUPS: &str = r#"
local tq=require('typeql')
tq.set_default_namespace(tq.file_namespace('group_keys'))
local schema=require('demo.observations')
local observed=schema.Observation:with_namespace(schema)
local total=observed.amount:sum{by=observed.group}
local out=total:defined()
out.id=schema.Group:with_namespace(schema).id
out.total=total
return out
"#;

fn aggregate_unit_query(group: u8) -> String {
    format!(
        r#"
local tq=require('typeql')
require('demo.observations')
local schema=tq.namespace('observations')
local observations=schema.Observation:with_namespace(schema)
local selected=observations:filter({selection}):with_namespace(schema)
local out=tq.Unit:with_namespace(tq.file_namespace('totals'))
out.total=selected.amount:sum()
out.amounts=selected.amount:count()
out.distinct_amounts=selected.amount:uniq()
out.mean=selected.amount:avg()
out.low=selected.amount:min()
out.high=selected.amount:max()
out.facts=selected:count()
return out
"#,
        selection = match group {
            1 => "observations.id:lt(12)",
            2 => "observations.id:eq(12)",
            3 => "observations.id:lt(0)",
            _ => unreachable!(),
        }
    )
}

fn aggregate_sql(model: &Model, file: &str) -> Value {
    model.rpc(
        "typeql/explorer",
        json!({"args":["--compile",json!({
        "selector":{"path":model.0.join(file)}
    }).to_string()]}),
    )
}

#[test]
fn sums_generalize_integer_subtypes_and_use_the_result_in_filters() {
    let source = r#"
local tq=require('typeql')
local ns=tq.namespace('sums')
ns.Row=tq.dimension()
ns.Small=tq.dimension(tq.Integer)
local Row=ns.Row:with_namespace(ns)
Row:declare('id',tq.Integer,{inverse=true})
Row:declare('small',ns.Small)
local rows=ns.Row:materialized_as{database='main',table='integer_observations'}
rows.id=Row.id
rows.small=Row.small
local tables=tq.namespace('sum_tables')
tables.ROWS=rows
Row:from{tables.ROWS}
local computed=ns.Row:with_namespace(tq.file_namespace('computed'))
computed.one=computed:case{{true,1}}
return {row=Row,one=computed.one}
"#;
    let filtered = r#"
local tq=require('typeql')
local source=require('demo.source')
local total=source.one:sum()
local out=tq.Unit:filter(total:is(2))
out.total=total
return out
"#;
    let model = Model::new(&[
        ("demo/source.lua", source),
        (
            "demo/model.lua",
            r#"
local tq=require('typeql')
local source=require('demo.source')
require('demo.filtered')
require('demo.rejected')
local out=tq.Unit:with_namespace(tq.file_namespace('result'))
out.total=source.one:sum()
out.subset=source.row.small:sum()
out.minimum=source.one:min()
return out
"#,
        ),
        ("demo/filtered.lua", filtered),
        ("demo/rejected.lua", &filtered.replace(":is(2)", ":is(3)")),
    ]);
    assert_errors(&model.rebuild(), &[]);
    let columns = display(&model, "demo/model.lua")["columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|column| {
            (
                column["name"].as_str().unwrap().to_owned(),
                column["type"]["name"].as_str().unwrap().to_owned(),
            )
        })
        .collect::<std::collections::BTreeMap<_, _>>();
    assert_eq!(
        columns,
        [
            ("subset".into(), "Integer | Null".into()),
            ("minimum".into(), "1 | Null".into()),
            ("total".into(), "Integer | Null".into()),
        ]
        .into()
    );
    let mut queries = Vec::new();
    for (file, expected) in [
        (
            "demo/model.lua",
            json!([{"total":2,"subset":2,"minimum":1}]),
        ),
        ("demo/filtered.lua", json!([{"total":2}])),
        ("demo/rejected.lua", json!([])),
    ] {
        let sql = aggregate_sql(&model, file);
        queries.push(json!({"name":file,"sql":sql["sql"],"parameters":sql["parameters"],"expected":expected}));
    }
    let fixture = json!({"tables":[{
        "database":"main","name":"integer_observations",
        "fields":[{"name":"id","kind":"any"},{"name":"small","kind":"any"}],
        "rows":[{"id":1,"small":1},{"id":2,"small":1}]
    }],"queries":queries});
    assert_eq!(sql_execution::check(&fixture, false), 3);
}

#[test]
fn builder_option_typos_have_exact_diagnostics() {
    let setup = r#"
local tq=require('typeql')
local ns=tq.namespace('options')
ns.Row=tq.dimension()
local row=ns.Row:with_namespace(ns)
row:declare('amount',tq.Integer)
row:declare('buyer',tq.String)
row:declare('stamp',tq.Time)
"#;
    let actual: Vec<_> = [
        "row.amount:sum{buy=row.buyer}",
        "row.amount:lag{['partition_bу']=row.buyer,order_by=row.amount}",
        "row.amount:row_number{partiton_by=row.buyer,order_by=row.amount}",
        "row.buyer:top{by=row.amount,limt=2}",
        "row.amount:image{collumn='amount'}",
        "row.amount:to_datetime{unit='second',unt='second'}",
        "row.buyer:to_date{fomat='YYYY-MM-DD'}",
        "row.stamp:diff(row.stamp,{unt='hour'})",
        "row.amount:sum{by=row.stamp}:asof(row.stamp,{fallback='next',falback='none'})",
        "row:case{{true,1},defualt=0}",
        "(function() local t=ns.Row:materialized_as{database='main',table='rows',key={'AMOUNT'},tabel='rows'} t.AMOUNT=row.amount ns.ROWS=t end)()",
        "row:from({},{identiy='amount'})",
        "(function() local t=tq.catalog{schema=ns.Row,rows={},nmae='rows'} t.AMOUNT=row.amount ns.ROWS=t end)()",
        "tq.use(ns,{onyl={'amount'}})",
    ]
    .into_iter()
    .map(|formula| {
        let source = format!("{setup}local value={formula}\nreturn true\n");
        let model = Model::new(&[("demo/model.lua", &source)]);
        messages(&model.rebuild()["errors"])
            .map(str::to_owned)
            .collect::<Vec<_>>()
    })
    .collect();
    assert_eq!(
        actual,
        [
            vec!["unknown sum option buy"],
            vec!["unknown lag option partition_bу"],
            vec!["unknown row_number option partiton_by"],
            vec!["unknown top option limt"],
            vec!["unknown image option collumn"],
            vec!["unknown to_datetime option unt"],
            vec!["unknown to_date option fomat"],
            vec!["unknown diff option unt"],
            vec!["unknown asof option falback"],
            vec!["unknown case option defualt"],
            vec!["unknown materialized_as option tabel"],
            vec!["from принимает только список опубликованных таблиц; builder и опции не поддерживаются"],
            vec!["unknown catalog option nmae"],
            vec!["unknown namespace view option onyl"],
        ]
    );
}

#[test]
fn e1_e3_aggregate_observations_keep_zero_null_temporal_types_and_unit() {
    let model = Model::new(&[
        ("demo/observations.lua", AGGREGATE_SOURCE),
        ("demo/model.lua", AGGREGATE_QUERY),
        ("demo/total_zero.lua", &aggregate_unit_query(1)),
        ("demo/total_all_null.lua", &aggregate_unit_query(2)),
        ("demo/total_no_facts.lua", &aggregate_unit_query(3)),
        ("demo/populated.lua", POPULATED_GROUPS),
    ]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let shown = display(&model, "demo/model.lua");
    for name in [
        "total",
        "amounts",
        "distinct_amounts",
        "mean",
        "low",
        "high",
        "facts",
        "earliest",
        "latest",
        "month",
        "latest_day",
        "flags",
        "flag_values",
        "notes",
        "note_min",
    ] {
        let column = shown["columns"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .unwrap();
        assert_eq!(column["nullable"], true, "{name}: {column}");
        if matches!(name, "earliest" | "latest") {
            assert!(
                matches!(
                    column["type"]["name"].as_str(),
                    Some("Date | Null" | "Day | Null")
                ),
                "{column}"
            );
        }
    }
    let grouped = json!([
        {"id":1,"total":0,"amounts":2,"distinct_amounts":1,"mean":0,"low":0,"high":0,"facts":2,
         "earliest":"2026-02-03","latest":"2026-02-03","month":"2026-02-01","latest_day":"2026-02-03",
         "flags":1,"flag_values":1,"notes":1,"note_min":""},
        {"id":2,"total":null,"amounts":null,"distinct_amounts":null,"mean":null,"low":null,"high":null,
         "facts":1,"earliest":null,"latest":null,"month":null,"latest_day":null,
         "flags":null,"flag_values":null,"notes":null,"note_min":null},
        {"id":3,"total":null,"amounts":null,"distinct_amounts":null,"mean":null,"low":null,"high":null,
         "facts":null,"earliest":null,"latest":null,"month":null,"latest_day":null,
         "flags":null,"flag_values":null,"notes":null,"note_min":null}
    ]);
    let mut queries = Vec::new();
    for (file, expected) in [
        ("demo/model.lua", grouped),
        (
            "demo/total_zero.lua",
            json!([{"total":0,"amounts":2,"distinct_amounts":1,"mean":0,"low":0,"high":0,"facts":2}]),
        ),
        (
            "demo/total_all_null.lua",
            json!([{"total":null,"amounts":null,"distinct_amounts":null,"mean":null,"low":null,"high":null,"facts":1}]),
        ),
        (
            "demo/total_no_facts.lua",
            json!([{"total":null,"amounts":null,"distinct_amounts":null,"mean":null,"low":null,"high":null,"facts":null}]),
        ),
        ("demo/populated.lua", json!([{"id":1,"total":0}])),
    ] {
        let query = aggregate_sql(&model, file);
        queries.push(json!({"name":file,"sql":query["sql"],"parameters":query["parameters"],"expected":expected}));
    }
    let fixture = json!({"tables":[
        {"database":"main","name":"groups","fields":[{"name":"id","kind":"number"}],
         "rows":[{"id":1},{"id":2},{"id":3}]},
        {"database":"main","name":"observations","fields":[{"name":"id","kind":"number"},{"name":"group","kind":"number"},
         {"name":"amount","kind":"number"},{"name":"flag","kind":"boolean"},{"name":"note","kind":"string"},{"name":"day","kind":"date"}],
         "rows":[{"id":10,"group":1,"amount":0,"flag":false,"note":"","day":"2026-02-03"},
          {"id":11,"group":1,"amount":0},{"id":12,"group":2},{"id":13,"amount":100,"flag":true,"note":"ungrouped","day":"2026-05-01"}]}
    ],"queries":queries});
    assert_eq!(sql_execution::check(&fixture, true), 5);
}

#[test]
fn durable_restart_rebinds_saved_asof_and_preserves_original_rows() {
    let sdk = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    let fixture_source = fs::read_to_string(sdk.join("spec/asof_sql_fixtures.lua")).unwrap();
    let (definitions, _) = fixture_source
        .split_once("\nreturn {\n  model=model,")
        .unwrap();
    let provider = format!("{definitions}\nreturn model()");
    let model = Model::new(&[
        ("demo/rates.lua", &provider),
        ("demo/model.lua", "local q=require('demo.rates').queries;require('demo.renamed');require('demo.total');return q.lookup"),
        ("demo/renamed.lua", "return require('demo.rates').queries.renamed"),
        ("demo/total.lua", "return require('demo.rates').queries.aggregate"),
    ]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]), "{}", first["errors"]);
    let shown = display(&model, "demo/model.lua");
    let filled = shown["columns"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "filled")
        .unwrap();
    assert_eq!(filled["nullable"], true, "{filled}");
    assert_eq!(filled["type"]["name"], "Null | Number", "{filled}");
    let paths = ["demo/model.lua", "demo/renamed.lua", "demo/total.lua"];
    let compiled = paths.map(|file| aggregate_sql(&model, file));
    let sql = compiled[0]["sql"].as_str().unwrap();
    assert!(
        sql_execution::sql_metrics(sql)["computed_join_keys"] == 0
            && sql_execution::sql_metrics(sql)["windows"] > 0
            && sql_execution::profile(sql).occurrences("predicate:is_not_null") > 0,
        "{sql}"
    );
    let stop = model.command(&["owner", "stop"]);
    assert!(
        stop.status.success(),
        "{}",
        String::from_utf8_lossy(&stop.stderr)
    );
    assert_eq!(paths.map(|file| aggregate_sql(&model, file)), compiled);
    let second = model.rebuild();
    assert_eq!(second["errors"], json!([]), "{}", second["errors"]);
    assert_eq!(second["names"], first["names"]);

    let data = model.raw("local fixture=require('spec.asof_sql_fixtures');print(require('typeql.json').encode({rows=fixture.rows,expected=fixture.expected}))");
    assert!(
        data.status.success(),
        "{}",
        String::from_utf8_lossy(&data.stderr)
    );
    let data: Value = serde_json::from_slice(&data.stdout).unwrap();
    let queries = [
        (
            "lookup",
            &["id", "day", "previous", "filled", "exact", "empty"][..],
        ),
        ("renamed", &["id", "rate"][..]),
        ("aggregate", &["total"][..]),
    ]
    .into_iter()
    .zip(compiled)
    .map(|((name, columns), query)| {
        let expected = data["expected"][name]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                let row = row.as_array().unwrap();
                assert_eq!(row.len(), columns.len());
                Value::Object(
                    columns
                        .iter()
                        .map(|name| (*name).into())
                        .zip(row.iter().cloned())
                        .collect(),
                )
            })
            .collect::<Vec<_>>();
        json!({"name":name,"sql":query["sql"],"parameters":query["parameters"],"expected":expected})
    })
    .collect::<Vec<_>>();
    let fixture = json!({"tables":[
        {"database":"main","name":"RateHistory","fields":[{"name":"day","kind":"number"},{"name":"value","kind":"number"}],"rows":data["rows"]["rates"]},
        {"database":"main","name":"RateEvents","fields":[{"name":"id","kind":"number"},{"name":"day","kind":"number"}],"rows":data["rows"]["events"]}
    ],"queries":queries});
    assert_eq!(sql_execution::check(&fixture, false), 3);

    let invalid = model.save("demo/model.lua",
        "local f=require('demo.rates');local invalid=f.mapping:asof(f.event.day,{fallback='nearest'});return f.queries.lookup");
    assert!(
        has_error(&invalid, "asof fallback must be 'next' or 'none'"),
        "{}",
        invalid["errors"]
    );
}

#[test]
fn declared_inverse_navigates_identity_and_returns_null_for_a_missing_key() {
    let query = r#"
local tq=require('typeql')
require('demo.observations')
local schema=tq.namespace('observations')
tq.use(schema,{only={'note'}})
local Observation=schema.Observation:with_namespace(schema)
local out=schema.Observation:with_namespace(tq.file_namespace('inverse'))
out.id=Observation.id
out.label=Observation.id:inverse(Observation.id).note
out.next_label=Observation.id:inverse(Observation.id+1).note
return out
"#;
    let model = Model::new(&[
        ("demo/observations.lua", AGGREGATE_SOURCE),
        ("demo/model.lua", query),
    ]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{}", report["errors"]);
    let query = aggregate_sql(&model, "demo/model.lua");
    let fixture = json!({"tables":[
        {"database":"main","name":"observations","fields":[{"name":"id","kind":"number"},{"name":"group","kind":"number"},
         {"name":"amount","kind":"number"},{"name":"flag","kind":"boolean"},{"name":"note","kind":"string"},{"name":"day","kind":"date"}],
         "rows":[{"id":10,"note":""},{"id":11,"note":"next"},{"id":13,"note":null}]}
    ],"queries":[{"name":"inverse","sql":query["sql"],"parameters":query["parameters"],
        "expected":[{"id":10,"label":"","next_label":"next"},{"id":11,"label":"next","next_label":null},
                    {"id":13,"label":null,"next_label":null}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn empty_sql_cube_total_preserves_the_fact_and_has_null_observations() {
    let query = r#"
local tq=require('typeql')
tq.set_default_namespace(tq.file_namespace('group_keys'))
local schema=require('demo.observations')
local rows=schema.Observation:with_namespace(schema)
local factory=require('spec.grouped_report')
local measures={}
for _,name in ipairs{'sum','count','uniq','avg','min','max'} do
  measures[name]=function(input,key)
    local amount=input.amount
    return ({
      sum=function() return amount:sum{by=key} end,
      count=function() return amount:count{by=key} end,
      uniq=function() return amount:uniq{by=key} end,
      avg=function() return amount:avg{by=key} end,
      min=function() return amount:min{by=key} end,
      max=function() return amount:max{by=key} end,
    })[name]()
  end
end
return factory(rows,schema,function(input) return {key=input.note} end,
  {'key'}, {{},{'key'}}, measures)
"#;
    let model = Model::new(&[
        ("demo/observations.lua", AGGREGATE_SOURCE),
        ("demo/model.lua", query),
    ]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let result = aggregate_sql(&model, "demo/model.lua");
    let fixture = json!({"tables":[{"database":"main","name":"observations",
        "fields":[{"name":"id","kind":"number"},{"name":"note","kind":"string"},{"name":"amount","kind":"number"},
            {"name":"group","kind":"number"},{"name":"flag","kind":"boolean"},{"name":"day","kind":"date"}],
        "rows":[{"id":1,"note":null,"amount":100}]}],
        "queries":[{"name":"empty cube total","sql":result["sql"],
        "parameters":result["parameters"],"expected":[{"key":"all","sum":null,"count":null,"uniq":null,
        "avg":null,"min":null,"max":null,"level":""}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn e2_aggregates_published_on_bots_preserve_their_exact_domain() {
    let source = r#"
local tq=require('typeql')
local schema=tq.namespace('actors')
local User=tq.dimension()
schema.User=User
local Bot=tq.dimension(User)
local Deal=tq.dimension()
schema.Bot=Bot;schema.Deal=Deal
local user,deal=User:with_namespace(schema),Deal:with_namespace(schema)
user:declare('id',tq.Number,{inverse=true})
user:declare('is_bot',tq.Bool)
deal:declare('id',tq.Number,{inverse=true})
deal:declare('buyer',User|nil)
deal:declare('amount',tq.Number|nil)
local tables=tq.namespace('actor_tables')
local users=User:materialized_as{database='main',table='users'}
users.id=user.id
users.is_bot=user.is_bot
tables.USERS=users
user:from{tables.USERS}
local bot_view=Bot:with_namespace(schema)
local bots=Bot:materialized_as{database='main',table='users'}
bots.id=bot_view.id
bots.is_bot=bot_view.is_bot
bots:with_inverse(function(rows) return rows:filter(rows.is_bot:eq(true)) end)
tables.BOTS=bots
Bot:with_namespace(schema:only{'id'}):from{tables.BOTS}
local deals=Deal:materialized_as{database='main',table='deals'}
deals.id=deal.id
deals.buyer=deal.buyer:with_namespace(schema).id
deals.amount=deal.amount
tables.DEALS=deals
deal:from{tables.DEALS}
local output=tq.file_namespace('metrics')
local bot=Bot:with_namespace(output)
tq.set_default_namespace(tq.file_namespace('group_keys'))
local key={by=deal.buyer}
bot.deal_count=Deal:count(key)
bot.deal_min=deal.amount:min(key)
local users_out=User:with_namespace(output)
users_out.id=user.id
return users_out
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{}", report["errors"]);
    let shown = display(&model, "demo/model.lua");
    assert_eq!(column_names(&shown), vec!["deal_count", "deal_min", "id"]);
    for column in &shown["columns"].as_array().unwrap()[..2] {
        assert_eq!(column["applicability"], "partial");
        assert_eq!(column["nullable"], true);
    }
    let query = aggregate_sql(&model, "demo/model.lua");
    let fixture = json!({"tables":[
        {"database":"main","name":"users","fields":[{"name":"id","kind":"number"},{"name":"is_bot","kind":"boolean"}],
         "rows":[{"id":1,"is_bot":true},{"id":2,"is_bot":true},{"id":3,"is_bot":false},{"id":4,"is_bot":false}]},
        {"database":"main","name":"deals","fields":[{"name":"id","kind":"number"},{"name":"buyer","kind":"number"},{"name":"amount","kind":"number"}],
         "rows":[{"id":100,"buyer":1,"amount":0},{"id":101,"buyer":1},{"id":102,"buyer":3,"amount":99}]}
    ],"queries":[{"name":"Bot on User","sql":query["sql"],"parameters":query["parameters"],"expected":[
        {"id":1,"deal_count":2,"deal_min":0},{"id":2,"deal_count":null,"deal_min":null},
        {"id":3,"deal_count":null,"deal_min":null},{"id":4,"deal_count":null,"deal_min":null}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn asof_uses_calendar_date_buckets_with_date_keys() {
    let source = r#"
local tq=require('typeql')
tq.set_default_namespace(tq.file_namespace('group_keys'))
local schema=tq.namespace('calendar')
local Rate,Event=tq.dimension(),tq.dimension()
schema.Rate=Rate;schema.Event=Event
local rate,event=Rate:with_namespace(schema),Event:with_namespace(schema)
rate:declare('id',tq.Date,{inverse=true})
rate:declare('value',tq.Number)
event:declare('id',tq.Number,{inverse=true})
event:declare('timestamp',tq.Time|nil)
local tables=tq.namespace('calendar_tables')
local function bind(target,view,name,field)
  local stored=target:materialized_as{database='main',table=name}
  stored.id=view.id
  stored[field]=view[field]
  tables[name]=stored
  view:from{tables[name]}
end
bind(Rate,rate,'rates','value')
bind(Event,event,'events','timestamp')
local mapping=rate.value:min{by=rate.id}
local out=Event:with_namespace(tq.file_namespace('asof'))
out.id=event.id
out.hour=event.timestamp:to_hour()
for _,name in ipairs{'to_day','to_date','to_week','to_month','to_quarter','to_year'} do
  local timestamp=event.timestamp
  out[name]=mapping:asof(timestamp[name](timestamp))
end
out.__key=event.id
out.__value=mapping:asof(event.timestamp:to_day())
out.__row='row'
out.__position=mapping:asof(event.timestamp:to_year(),{fallback='next'})
return out
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{}", report["errors"]);
    let query = aggregate_sql(&model, "demo/model.lua");
    let sql = query["sql"].as_str().unwrap();
    let shape = sql_execution::profile(sql);
    assert!(
        sql_execution::sql_metrics(sql)["computed_join_keys"] == 0
            && sql_execution::sql_metrics(sql)["windows"] > 0
            && shape.occurrences("cast_input:DATE:DATEADD") > 0
            && shape.occurrences("cast:DATE") > 0,
        "{sql}"
    );
    let fixture = json!({"tables":[
        {"database":"main","name":"rates","fields":[{"name":"id","kind":"date"},{"name":"value","kind":"number"}],
         "rows":[{"id":"2025-12-31","value":-1},{"id":"2026-01-01","value":10},{"id":"2026-01-05","value":50},{"id":"2026-01-08","value":80}]},
        {"database":"main","name":"events","fields":[{"name":"id","kind":"number"},{"name":"timestamp","kind":"datetime"}],
         "rows":[{"id":1,"timestamp":"2026-01-08T12:34:56Z"},{"id":2,"timestamp":null}]}
    ],"queries":[{"name":"calendar buckets","sql":sql,"parameters":query["parameters"],"expected":[
        {"id":1,"hour":"2026-01-08T12:00:00Z","to_day":80,"to_date":80,"to_week":50,"to_month":10,"to_quarter":10,"to_year":10,
         "__key":1,"__value":80,"__row":"row","__position":10},
        {"id":2,"hour":null,"to_day":null,"to_date":null,"to_week":null,"to_month":null,"to_quarter":null,"to_year":null,
         "__key":2,"__value":null,"__row":"row","__position":null}
    ]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}
