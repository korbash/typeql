const DEALS: &str = r#"
local tq=require('typeql')
local ns=tq.use('metric_sql')
ns.Deal=tq.dimension(tq.Number)
local Deal=ns.Deal.with_namespace(ns)
Deal:declare('id',tq.Number,{inverse=true})
Deal:declare('country',tq.String|nil)
Deal:declare('buyer',tq.String|nil)
Deal:declare('amount',tq.Number|nil)
local stored=Deal:materialized_as{database='main',table='deals'}
local decoded=tq.file_namespace('decoded')
Deal:from(stored,function(read)
  local raw=read.with_namespace(stored.columns)
  local out=read.with_namespace(decoded)
  out.id=raw.id;out.country=raw.country;out.buyer=raw.buyer;out.amount=raw.amount
  return out
end,{identity='id'})
return Deal
"#;

fn deal_table(rows: Value) -> Value {
    json!({
        "database":"main","name":"deals",
        "fields":[{"name":"id","kind":"number"},{"name":"country","kind":"string"},
                  {"name":"buyer","kind":"string"},{"name":"amount","kind":"number"}],
        "rows":rows
    })
}

#[test]
fn catalog_keeps_country_without_deals_while_defined_revenue_drops_it() {
    let shared = r#"
local tq=require('typeql')
local Deal=require('demo.deals')
local ns=tq.namespace('countries')
tq.set_default_namespace(tq.file_namespace('group_keys'))
ns.Country=tq.dimension(tq.String)
local Country=ns.Country.with_namespace(ns)
Country:declare('id',tq.String,{inverse=true})
local identity=Country.with_namespace(ns:only{'id'})
local catalog=tq.catalog{schema=identity,rows={{id='FR'},{id='RU'}}}
local decoded=tq.file_namespace('decoded_countries')
identity:from(catalog,function(read)
  local raw=read.with_namespace(catalog.columns)
  local out=read.with_namespace(decoded)
  out.id=raw.id
  return out
end,{identity='id'})
local key=Country.id:inverse(Deal.country)
local revenue=Deal.amount:sum{by={country=key}}
Country.revenue=revenue
return {catalog=Country,populated=revenue:defined().with_namespace(ns)}
"#;
    let model = Model::new(&[
        ("demo/model.lua", "require('demo.catalog');require('demo.populated');return true"),
        ("demo/deals.lua", DEALS),
        ("demo/countries.lua", shared),
        ("demo/catalog.lua", "return require('demo.countries').catalog"),
        ("demo/populated.lua", "return require('demo.countries').populated"),
    ]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let catalog = aggregate_sql(&model, "demo/catalog.lua");
    let populated = aggregate_sql(&model, "demo/populated.lua");
    let fixture = json!({
        "tables":[deal_table(json!([{"id":1,"country":"RU","amount":10}]))],
        "queries":[
            {"name":"country catalog","sql":catalog["sql"],"parameters":catalog["parameters"],
             "expected":[{"id":"FR","revenue":null},{"id":"RU","revenue":10}]},
            {"name":"defined revenue","sql":populated["sql"],"parameters":populated["parameters"],
             "expected":[{"id":"RU","revenue":10}]}
        ]
    });
    assert_eq!(sql_execution::check(&fixture, false), 2);
}

#[test]
fn named_projection_uses_the_computed_group_key() {
    let source = r#"
local tq=require('typeql')
local Deal=require('demo.deals')
local lower=tq.namespace('lower_sales');tq.set_default_namespace(lower)
local key={email=Deal.buyer:lower()}
local revenue=Deal.amount:sum{by=key}
local sales=revenue:defined().with_namespace(lower)
sales.revenue=revenue;sales.deals=Deal:count{by=key}
require('demo.alternate')
local observed=sales.with_namespace(tq.file_namespace('observed'))
observed.email=sales.email;observed.revenue=sales.revenue;observed.deals=sales.deals
return observed
"#;
    let alternate = r#"
local tq=require('typeql')
local Deal=require('demo.deals')
local upper=tq.namespace('upper_sales');tq.set_default_namespace(upper)
local total=Deal.amount:sum{by={email=Deal.buyer:upper()}}
return total:defined().with_namespace(upper)
"#;
    let model = Model::new(&[("demo/deals.lua", DEALS), ("demo/model.lua", source), ("demo/alternate.lua",alternate)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let domain_key = |space| {
        report["names"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| {
                row[0] == space
                    && row[1]
                        .as_str()
                        .is_some_and(|key| key.starts_with("email\0"))
            })
            .unwrap()[1]
            .as_str()
            .unwrap()
    };
    assert_ne!(domain_key("lower_sales"), domain_key("upper_sales"));
    let view = display(&model, "demo/model.lua");
    assert_eq!(column_names(&view), vec!["deals", "email", "revenue"]);
    let query = aggregate_sql(&model, "demo/model.lua");
    let rows = json!([
        {"id":1,"buyer":"A@Example.test","amount":5},
        {"id":2,"buyer":"a@example.test","amount":5},
        {"id":3,"buyer":"b@example.test","amount":10},
        {"id":4,"amount":100}
    ]);
    let fixture = json!({
        "tables":[deal_table(rows)],
        "queries":[{"name":"computed group email","sql":query["sql"],
            "parameters":query["parameters"],"expected":[
              {"email":"a@example.test","revenue":10,"deals":2},
              {"email":"b@example.test","revenue":10,"deals":1}]}]
    });
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn three_aggregate_stages_share_buyer_and_country_relations() {
    let source = r#"
local tq=require('typeql')
local Deal=require('demo.deals')
local groups=tq.file_namespace('buyers');tq.set_default_namespace(groups)
local by={country=Deal.country,buyer=Deal.buyer}
local total=Deal.amount:sum{by=by}
local buyers=total:defined().with_namespace(groups)
buyers.total=total
local mean=buyers.total:avg{by={average_country=buyers.country}}
local out=tq.Unit.with_namespace(tq.file_namespace('out'))
out.largest=mean:max()
out.smallest=mean:min()
out.facts=Deal:count()
return out
"#;
    let model = Model::new(&[("demo/deals.lua", DEALS), ("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let query = aggregate_sql(&model, "demo/model.lua");
    let sql = query["sql"].as_str().unwrap_or_else(|| panic!("{query}"));
    assert_eq!(sql.matches("SUM(").count(), 1, "{sql}");
    assert_eq!(sql.matches("AVG(").count(), 1, "{sql}");
    let uses = |dependent: &str, dependency: &str| {
        let stage = |operation: &str| {
            sql.strip_prefix("WITH\n")
                .unwrap()
                .split("\n\n")
                .find(|section| section.contains(operation))
                .unwrap()
        };
        let name = stage(dependency).split_once(" AS (").unwrap().0;
        stage(dependent).contains(&format!("FROM {name} "))
    };
    assert!(uses("AVG(", "SUM("), "{sql}");
    assert!(uses("MAX(", "AVG(") && uses("MIN(", "AVG("), "{sql}");
    for (rows, expected) in [
        (
            json!([
                {"id":1,"country":"RU","buyer":"a","amount":10},
                {"id":2,"country":"RU","buyer":"a","amount":20},
                {"id":3,"country":"RU","buyer":"b","amount":10},
                {"id":4,"country":"KZ","buyer":"c","amount":15},
                {"id":5,"country":"RU","amount":200},
                {"id":6,"country":"FR","buyer":"f"}
            ]),
            json!([{"largest":20,"smallest":15,"facts":6}]),
        ),
        (
            json!([]),
            json!([{"largest":null,"smallest":null,"facts":null}]),
        ),
    ] {
        let fixture = json!({
            "tables":[deal_table(rows)],
            "queries":[{"name":"three stages","sql":sql,"parameters":query["parameters"],"expected":expected}]
        });
        assert_eq!(sql_execution::check(&fixture, false), 1);
    }
}

#[test]
fn grouped_branches_feed_country_means_from_the_same_buyer_population() {
    let source = r#"
local tq=require('typeql')
local Deal=require('demo.deals')
local groups=tq.file_namespace('buyers');tq.set_default_namespace(groups)
local by={buyer=Deal.buyer,country=Deal.country}
local count=Deal:count{by=by}
local buyers=count:defined().with_namespace(groups)
local big=Deal:filter(Deal.amount:gte(10)).with_namespace(tq.namespace('metric_sql'))
buyers.total=big.amount:sum{by={big_buyer=big.buyer,big_country=big.country}}
buyers.deals=count
local means=(buyers.total+buyers.deals):avg{by={mean_country=buyers.country}}
local counts=buyers.deals:avg{by={mean_country=buyers.country}}
local countries=counts:defined().with_namespace(tq.file_namespace('countries'))
countries.country=counts:defined().with_namespace(groups).mean_country
countries.mean=means
countries.mean_deals=counts
local summary=tq.Unit.with_namespace(tq.file_namespace('summary'))
summary.largest=(countries.mean+countries.mean_deals):max()
return {countries=countries,summary=summary}
"#;
    let model = Model::new(&[
        ("demo/deals.lua", DEALS),
        ("demo/reports.lua", source),
        (
            "demo/model.lua",
            "require('demo.summary'); return require('demo.reports').countries",
        ),
        ("demo/summary.lua", "return require('demo.reports').summary"),
    ]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]));
    let query = aggregate_sql(&model, "demo/model.lua");
    let sql = query["sql"].as_str().unwrap_or_else(|| panic!("{query}"));
    let summary = aggregate_sql(&model, "demo/summary.lua");
    let rows = json!([
        {"id":1,"country":"RU","buyer":"a","amount":10},
        {"id":2,"country":"RU","buyer":"a","amount":20},
        {"id":3,"country":"RU","buyer":"b","amount":10},
        {"id":4,"country":"RU","buyer":"b","amount":5},
        {"id":5,"country":"RU","buyer":"c","amount":5},
        {"id":6,"country":"KZ","buyer":"a","amount":15},
        {"id":7,"country":"RU","amount":200},
        {"id":8,"country":"FR","buyer":"f"}
    ]);
    let fixture = json!({
        "tables":[deal_table(rows)],
        "queries":[{"name":"two lower branches per buyer","sql":sql,
            "parameters":query["parameters"],"expected":[
                {"country":"RU","mean":22,"mean_deals":5.0/3.0},
                {"country":"KZ","mean":16,"mean_deals":1},
                {"country":"FR","mean":null,"mean_deals":1}
            ]},
            {"name":"upper aggregate over the joined groups","sql":summary["sql"],
             "parameters":summary["parameters"],"expected":[{"largest":22.0+5.0/3.0}]}]
    });
    assert_eq!(sql_execution::check(&fixture, false), 2);
}

#[test]
fn aggregates_on_one_filtered_population_share_a_grouped_cte() {
    let source = r#"
local tq=require('typeql')
local Deal=require('demo.deals')
local groups=tq.file_namespace('buyers');tq.set_default_namespace(groups)
local big=Deal:filter(Deal.amount:gte(10)).with_namespace(tq.namespace('metric_sql'))
local total=big.amount:sum{by={buyer=big.buyer}}
local buyers=total:defined().with_namespace(groups)
buyers.total=total
buyers.deals=big:count{by={buyer=big.buyer}}
local out=tq.Unit.with_namespace(tq.file_namespace('out'))
out.total=(buyers.total+buyers.deals):sum()
return out
"#;
    let model = Model::new(&[("demo/deals.lua", DEALS), ("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let query = aggregate_sql(&model, "demo/model.lua");
    let sql = query["sql"].as_str().unwrap_or_else(|| panic!("{query}"));
    assert_eq!(grouped_cte_count(sql), 1, "{sql}");
}

#[test]
fn fact_is_an_ordinary_metric_name_and_the_old_call_is_rejected() {
    let source = r#"
local tq=require('typeql')
local ns=tq.use('facts')
ns.Row=tq.dimension(tq.Number)
local row=ns.Row.with_namespace(ns)
row:declare('fact',tq.String)
local out=ns.Row.with_namespace(tq.file_namespace('out'))
out.shown=ns.Row.fact
return out
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let view = display(&model, "demo/model.lua");
    assert_eq!(column_names(&view), vec!["shown"]);
    let report = model.save(
        "demo/model.lua",
        &source.replace("ns.Row.fact", "ns.Row:fact()"),
    );
    assert!(
        report["errors"]
            .to_string()
            .contains("no method fact"),
        "{report}"
    );
}

#[test]
fn totals_with_different_filters_keep_independent_populations() {
    let source = r#"
local tq=require('typeql')
local Deal=require('demo.deals')
local ns=tq.namespace('metric_sql')
local low=Deal:filter(Deal.amount:lt(20)).with_namespace(ns)
local high=Deal:filter(Deal.amount:gte(20)).with_namespace(ns)
local low_total=low.amount:sum()
local high_total=high.amount:sum()
local out=tq.Unit.with_namespace(tq.file_namespace('out'))
out.low_sales=low_total
out.high_sales=high_total
require('demo.empty')
require('demo.filtered')
return out
"#;
    let separate = source
        .replace("require('demo.empty')", "")
        .replace("require('demo.filtered')", "");
    let empty = separate
        .replace("Deal.amount:lt(20)", "Deal.amount:lt(0)")
        .replace(
            "tq.Unit.with_namespace",
            "low_total:defined().with_namespace",
        );
    let filtered = separate.replace(
        "return out",
        "return tq.Unit:filter(out.low_sales:lt(0)).with_namespace(tq.file_namespace('out'))",
    );
    let model = Model::new(&[
        ("demo/deals.lua", DEALS),
        ("demo/model.lua", source),
        ("demo/empty.lua", &empty),
        ("demo/filtered.lua", &filtered),
    ]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let query = aggregate_sql(&model, "demo/model.lua");
    let empty = aggregate_sql(&model, "demo/empty.lua");
    assert!(empty["sql"].is_string(), "{empty}");
    let filtered = aggregate_sql(&model, "demo/filtered.lua");
    let rows = json!([
        {"id":1,"country":"RU","buyer":"a","amount":10},
        {"id":2,"country":"RU","buyer":"a","amount":20},
        {"id":3,"country":"RU","buyer":"b","amount":10},
        {"id":4,"country":"KZ","buyer":"c","amount":15},
        {"id":5,"country":"RU","amount":200},
        {"id":6,"country":"FR","buyer":"f"}
    ]);
    let fixture = json!({
        "tables":[deal_table(rows)],
        "queries":[{"name":"independently filtered totals","sql":query["sql"],
            "parameters":query["parameters"],"expected":[{"low_sales":35,"high_sales":220}]},
            {"name":"empty result population","sql":empty["sql"],"parameters":empty["parameters"],
             "expected":[]},
            {"name":"filtered Unit result population","sql":filtered["sql"],"parameters":filtered["parameters"],
             "expected":[]}]
    });
    assert_eq!(sql_execution::check(&fixture, false), 3);
}

#[test]
fn parameters_in_exact_source_predicates_are_collected() {
    let prefix = r#"
local tq=require('typeql')
local Deal=require('demo.deals')
local ns=tq.namespace('metric_sql')
local min_amt=tq.Number:parameter('min_amt','Minimum deal amount')
local large=Deal:filter(Deal.amount:gt(min_amt)).with_namespace(ns)
local out=tq.file_namespace('output');tq.set_default_namespace(out)
"#;
    let rows = json!([
        {"id":1,"buyer":"a","amount":5},
        {"id":2,"buyer":"b","amount":20},
        {"id":3,"buyer":"b","amount":30},
        {"id":4,"buyer":"b","amount":10},
        {"id":5,"buyer":"b","amount":null}
    ]);
    let mut queries = Vec::new();
    for (name, source, expected) in [
        (
            "ordinary",
            "local rows=large.with_namespace(out); rows.id=large.id; return rows",
            json!([{"id":2},{"id":3}]),
        ),
        (
            "grouped",
            "local total=large.amount:sum{by={buyer=large.buyer}}; local rows=total:defined().with_namespace(out); rows.total=total; return rows",
            json!([{"buyer":"b","total":50}]),
        ),
        (
            "membership",
            "local rows=Deal.with_namespace(out); rows.id=Deal.id; rows.large=Deal:is(large); return rows",
            json!([{"id":1,"large":false},{"id":2,"large":true},{"id":3,"large":true},
                   {"id":4,"large":false},{"id":5,"large":false}]),
        ),
    ] {
        let source = format!("{prefix}{source}");
        let model = Model::new(&[("demo/deals.lua", DEALS), ("demo/model.lua", &source)]);
        let report = model.rebuild();
        assert_eq!(report["errors"], json!([]), "{name}: {report}");
        let query = aggregate_sql(&model, "demo/model.lua");
        assert_eq!(query["parameters"].as_array().unwrap().len(), 1, "{name}: {query}");
        assert_eq!(query["parameters"][0]["name"], "min_amt", "{name}: {query}");
        assert_eq!(query["parameters"][0]["role"], "value", "{name}: {query}");
        queries.push(json!({"name":name,"sql":query["sql"],"parameters":query["parameters"],"expected":expected}));
    }
    let fixture = json!({
        "tables":[deal_table(rows)],
        "bindings":{"min_amt":10},
        "queries":queries
    });
    assert_eq!(sql_execution::check(&fixture, false), 3);
}

#[test]
fn as_type_requires_containment_in_the_exact_target_set() {
    let source = r#"
local tq=require('typeql')
local Deal=require('demo.deals')
tq.set_default_namespace(tq.file_namespace('group_keys'))
local RuDeals=Deal:filter(Deal.country:eq('RU')).with_namespace(tq.namespace('metric_sql'))
local RuKeys=RuDeals:count{by={country=RuDeals.country}}:defined()
local out=Deal.with_namespace(tq.file_namespace('output'))
out.country=Deal.country:as_type(RuKeys)
return out
"#;
    let model = Model::new(&[("demo/deals.lua", DEALS), ("demo/model.lua", source)]);
    let report = model.rebuild();
    assert!(
        report["errors"]
            .to_string()
            .contains("as_type cannot prove"),
        "{}",
        report["errors"]
    );
}

#[test]
fn two_reports_share_a_key_name_on_disjoint_domains_in_one_namespace() {
    let source = r#"
local tq=require('typeql')
local Deal=require('demo.deals')
local keys=tq.namespace('report_keys')
tq.set_default_namespace(keys)
tq.use(keys)
local internal=Deal.amount:sum{by={email=Deal.amount:literal('sales@internal.test')}}
local external=Deal.amount:sum{by={email=Deal.amount:literal('sales@external.test')}}
local internal_sales=internal:defined()
local external_sales=external:defined()
local out=tq.Unit.with_namespace(tq.file_namespace('output'))
out.internal=internal_sales.email:min()
out.external=external_sales.email:min()
return out
"#;
    let model = Model::new(&[("demo/deals.lua", DEALS), ("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{}", report["errors"]);
    assert_eq!(
        report["names"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row[0] == "report_keys"
                && row[1].as_str().is_some_and(|key| key.starts_with("email\0")))
            .count(),
        2
    );
    let query = aggregate_sql(&model, "demo/model.lua");
    let fixture = json!({
        "tables":[deal_table(json!([{"id":1,"buyer":"a","amount":5}]))],
        "queries":[{"name":"same named key on disjoint reports",
            "sql":query["sql"],"parameters":query["parameters"],
            "expected":[{"internal":"sales@internal.test","external":"sales@external.test"}]}]
    });
    assert_eq!(sql_execution::check(&fixture, false), 1);
}
