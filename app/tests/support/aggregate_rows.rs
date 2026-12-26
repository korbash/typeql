const AGGREGATE_SOURCE: &str = r#"

local schema=tq.namespace('observations')
schema.Group=tq.dimension{key=tq.Number}
schema.Observation=tq.dimension{key=tq.Number}
local Group=schema.Group:with_namespace(schema)
local Observation=schema.Observation:with_namespace(schema)


Observation:declare('group',schema.Group|nil)
Observation:declare('amount',tq.Number|nil)
Observation:declare('flag',tq.Bool|nil)
Observation:declare('note',tq.String|nil)
Observation:declare('day',tq.Date|nil)
local tables=tq.namespace('observation_tables')
local groups=schema.Group:materialized_as{database='main',table='groups'}
groups.id=Group.id.key[1]
tables.GROUPS=groups
Group:require_storage{from={tables.GROUPS}}
local observations=schema.Observation:materialized_as{database='main',table='observations'}
observations.id=Observation.id.key[1]
observations.group=Observation.group:with_namespace(schema).id.key[1]
for _,name in ipairs{'amount','flag','note','day'} do observations[name]=Observation[name] end
tables.OBSERVATIONS=observations
Observation:require_storage{from={tables.OBSERVATIONS}}
tq.namespace('observation_fixture').schema=function() return schema end
return schema
"#;

const AGGREGATE_QUERY: &str = r#"


local schema=tq.namespace('observations')
local Observation=schema.Observation:with_namespace(schema)
local out=schema.Group:with_namespace(tq.file_namespace('totals'))
out.identifier=schema.Group:with_namespace(schema).id.key[1]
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




return out
"#;

const POPULATED_GROUPS: &str = r#"

tq.set_default_namespace(tq.file_namespace('group_keys'))
local schema=tq.use('observations')
local observed=schema.Observation:with_namespace(schema)
local total=observed.amount:sum{by=observed.group}
local out=total:defined()
out.identifier=schema.Group:with_namespace(schema).id.key[1]
out.total=total
return out
"#;

fn aggregate_unit_query(group: u8) -> String {
    format!(
        r#"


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
            1 => "observations.id.key[1]:lt(12)",
            2 => "observations.id.key[1]:eq(12)",
            3 => "observations.id.key[1]:lt(0)",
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

local ns=tq.namespace('sums')
ns.Row=tq.dimension{key=tq.Integer}
ns.Small=tq.dimension(tq.Integer)
local Row=ns.Row:with_namespace(ns)

Row:declare('small',ns.Small)
local rows=ns.Row:materialized_as{database='main',table='integer_observations'}
rows.id=Row.id.key[1]
rows.small=Row.small
local tables=tq.namespace('sum_tables')
tables.ROWS=rows
Row:require_storage{from={tables.ROWS}}
local computed=ns.Row:with_namespace(tq.namespace('computed_sums'))
computed.one=computed:case{{true,1}}
return Row
"#;
    let filtered = r#"

local source=tq.namespace('sums').Row;local one=source:with_namespace(tq.namespace('computed_sums')).one
local total=one:sum()
local out=tq.Unit:filter(total:is(2))
out.total=total
return out
"#;
    let model = Model::new(&[
        ("demo/source.lua", source),
        (
            "demo/model.lua",
            r#"

local source=tq.namespace('sums').Row;local one=source:with_namespace(tq.namespace('computed_sums')).one


local out=tq.Unit:with_namespace(tq.file_namespace('result'))
out.total=one:sum()
out.subset=source:with_namespace(tq.namespace('sums')).small:sum()
out.minimum=one:min()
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

local ns=tq.namespace('options')
ns.Row=tq.dimension{key=tq.Integer}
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
        "row:require_storage{identiy='amount'}",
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
            vec!["unknown require_storage option identiy"],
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
        {"identifier":1,"total":0,"amounts":2,"distinct_amounts":1,"mean":0,"low":0,"high":0,"facts":2,
         "earliest":"2026-02-03","latest":"2026-02-03","month":"2026-02-01","latest_day":"2026-02-03",
         "flags":1,"flag_values":1,"notes":1,"note_min":""},
        {"identifier":2,"total":null,"amounts":null,"distinct_amounts":null,"mean":null,"low":null,"high":null,
         "facts":1,"earliest":null,"latest":null,"month":null,"latest_day":null,
         "flags":null,"flag_values":null,"notes":null,"note_min":null},
        {"identifier":3,"total":null,"amounts":null,"distinct_amounts":null,"mean":null,"low":null,"high":null,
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
        ("demo/populated.lua", json!([{"identifier":1,"total":0}])),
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
    let provider = fs::read_to_string(sdk.join("spec/asof_sql_model.lua")).unwrap();
    let lookup = "return tq.namespace('rates_reports').lookup:with_namespace(tq.namespace('rates_lookup'))";
    let model = Model::new(&[
        ("demo/rates.lua", &provider),
        ("demo/model.lua", lookup),
        ("demo/renamed.lua", "local ns=tq.namespace('rates_reports');return ns.renamed:with_namespace(ns)"),
        ("demo/total.lua", "return tq.namespace('rates_reports').aggregate:with_namespace(tq.namespace('rates_aggregate'))"),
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
            &["identifier", "day", "previous", "filled", "exact", "empty"][..],
        ),
        ("renamed", &["identifier", "rate"][..]),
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
        "local ns=tq.namespace('historical_rates');local Rate=ns.Rate:with_namespace(ns);local mapping=Rate.value:min{by=Rate.day};local invalid=mapping:asof(ns.Event:with_namespace(ns).day,{fallback='nearest'});return tq.namespace('rates_reports').lookup:with_namespace(tq.namespace('rates_lookup'))");
    assert!(
        has_error(&invalid, "asof fallback must be 'next' or 'none'"),
        "{}",
        invalid["errors"]
    );
}

#[test]
fn declared_inverse_navigates_identity_and_returns_null_for_a_missing_key() {
    let query = r#"


local schema=tq.namespace('observations')
tq.use(schema,{only={'note'}})
local Observation=schema.Observation:with_namespace(schema)
local out=schema.Observation:with_namespace(tq.file_namespace('inverse'))
out.identifier=Observation.id.key[1]
out.label=Observation.id.key[1]:inverse(Observation.id.key[1]).note
out.next_label=Observation.id.key[1]:inverse(Observation.id.key[1]+1).note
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
        "expected":[{"identifier":10,"label":"","next_label":"next"},{"identifier":11,"label":"next","next_label":null},
                    {"identifier":13,"label":null,"next_label":null}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn empty_sql_cube_total_preserves_the_fact_and_has_null_observations() {
    let query = r#"

tq.set_default_namespace(tq.file_namespace('group_keys'))
local schema=tq.use('observation_fixture').schema()
local rows=schema.Observation:with_namespace(schema)
local factory=tq.use('probe_cube').build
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

local schema=tq.namespace('actors')
local User=tq.dimension{key=tq.Number}
schema.User=User
local Bot=tq.dimension(User)
local Deal=tq.dimension{key=tq.Number}
schema.Bot=Bot;schema.Deal=Deal
local user,deal=User:with_namespace(schema),Deal:with_namespace(schema)
user.identifier=user.id.key[1]
user:declare('is_bot',tq.Bool)

deal:declare('buyer',User|nil)
deal:declare('amount',tq.Number|nil)
local tables=tq.namespace('actor_tables')
local users=User:materialized_as{database='main',table='users'}
users.id=user.id.key[1]
users.is_bot=user.is_bot
tables.USERS=users
user:require_storage{from={tables.USERS}}
local bot_view=Bot:with_namespace(schema)
local bots=Bot:materialized_as{database='main',table='users'}
bots.id=bot_view.id.key[1]
bots.is_bot=bot_view.is_bot
bots:with_inverse(function(rows) return rows:filter(rows.is_bot:eq(true)) end)
tables.BOTS=bots
Bot:with_namespace(schema:only{'identifier'}):require_storage{from={tables.BOTS}}
local deals=Deal:materialized_as{database='main',table='deals'}
deals.id=deal.id.key[1]
deals.buyer=deal.buyer:with_namespace(schema).id.key[1]
deals.amount=deal.amount
tables.DEALS=deals
deal:require_storage{from={tables.DEALS}}
local output=tq.file_namespace('metrics')
local bot=Bot:with_namespace(output)
tq.set_default_namespace(tq.file_namespace('group_keys'))
local key={by=deal.buyer}
bot.deal_count=Deal:count(key)
bot.deal_min=deal.amount:min(key)
local users_out=User:with_namespace(output)
users_out.identifier=user.id.key[1]
return users_out
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{}", report["errors"]);
    let shown = display(&model, "demo/model.lua");
    assert_eq!(column_names(&shown), vec!["deal_count", "deal_min", "identifier"]);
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
        {"identifier":1,"deal_count":2,"deal_min":0},{"identifier":2,"deal_count":null,"deal_min":null},
        {"identifier":3,"deal_count":null,"deal_min":null},{"identifier":4,"deal_count":null,"deal_min":null}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn asof_uses_calendar_date_buckets_with_date_keys() {
    let source = r#"

tq.set_default_namespace(tq.file_namespace('group_keys'))
local schema=tq.namespace('calendar')
local Rate,Event=tq.dimension{key=tq.Date},tq.dimension{key=tq.Number}
schema.Rate=Rate;schema.Event=Event
local rate,event=Rate:with_namespace(schema),Event:with_namespace(schema)

rate:declare('value',tq.Number)

event:declare('timestamp',tq.Time|nil)
local tables=tq.namespace('calendar_tables')
local function bind(target,view,name,field)
  local stored=target:materialized_as{database='main',table=name}
  stored.id=view.id.key[1]
  stored[field]=view[field]
  tables[name]=stored
  view:require_storage{from={tables[name]}}
end
bind(Rate,rate,'rates','value')
bind(Event,event,'events','timestamp')
local mapping=rate.value:min{by=rate.id.key[1]}
local out=Event:with_namespace(tq.file_namespace('asof'))
out.identifier=event.id.key[1]
out.hour=event.timestamp:to_hour()
for _,name in ipairs{'to_day','to_date','to_week','to_month','to_quarter','to_year'} do
  local timestamp=event.timestamp
  out[name]=mapping:asof(timestamp[name](timestamp))
end
out.__key=event.id.key[1]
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
        {"identifier":1,"hour":"2026-01-08T12:00:00Z","to_day":80,"to_date":80,"to_week":50,"to_month":10,"to_quarter":10,"to_year":10,
         "__key":1,"__value":80,"__row":"row","__position":10},
        {"identifier":2,"hour":null,"to_day":null,"to_date":null,"to_week":null,"to_month":null,"to_quarter":null,"to_year":null,
         "__key":2,"__value":null,"__row":"row","__position":null}
    ]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}
