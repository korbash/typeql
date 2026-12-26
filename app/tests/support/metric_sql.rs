const DEALS: &str = r#"

local ns=tq.use('metric_sql')
ns.Deal=tq.dimension{key=tq.Number}
local Deal=ns.Deal:with_namespace(ns)

Deal:declare('country',tq.String|nil)
Deal:declare('buyer',tq.String|nil)
Deal:declare('amount',tq.Number|nil)
local stored=ns.Deal:materialized_as{database='main',table='deals'}
stored.id=Deal.id.key[1];stored.country=Deal.country;stored.buyer=Deal.buyer;stored.amount=Deal.amount
local tables=tq.namespace('metric_sql_tables')
tables.DEALS=stored
Deal:require_storage{from={tables.DEALS}}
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

local Deal=tq.namespace('metric_sql').Deal:with_namespace(tq.namespace('metric_sql'))
local ns=tq.namespace('countries')
tq.set_default_namespace(tq.file_namespace('group_keys'))
ns.Country=tq.dimension{key=tq.String}
local Country=ns.Country:with_namespace(ns)
Country.identifier=Country.id.key[1]
local catalog=tq.catalog{schema=ns.Country,rows={{id='FR'},{id='RU'}}}
catalog.id=Country.id.key[1]
local tables=tq.namespace('country_tables')
tables.COUNTRIES=catalog
Country:with_namespace(ns:only{'identifier'}):require_storage{from={tables.COUNTRIES}}
local key=Country.id.key[1]:inverse(Deal.country)
local revenue=Deal.amount:sum{by=key}
Country.revenue=revenue
local views=tq.namespace('country_fixture_views')
views.catalog=ns.Country
views.populated=revenue:defined()
return Country
"#;
    let model = Model::new(&[
        (
            "demo/model.lua",
            "return true",
        ),
        ("demo/deals.lua", DEALS),
        ("demo/countries.lua", shared),
        (
            "demo/catalog.lua",
            "return tq.namespace('country_fixture_views').catalog:with_namespace(tq.namespace('countries'))",
        ),
        (
            "demo/populated.lua",
            "return tq.namespace('country_fixture_views').populated:with_namespace(tq.namespace('countries'))",
        ),
    ]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let catalog = aggregate_sql(&model, "demo/catalog.lua");
    let populated = aggregate_sql(&model, "demo/populated.lua");
    let fixture = json!({
        "tables":[deal_table(json!([{"id":1,"country":"RU","amount":10}]))],
        "queries":[
            {"name":"country catalog","sql":catalog["sql"],"parameters":catalog["parameters"],
             "expected":[{"identifier":"FR","revenue":null},{"identifier":"RU","revenue":10}]},
            {"name":"defined revenue","sql":populated["sql"],"parameters":populated["parameters"],
             "expected":[{"identifier":"RU","revenue":10}]}
        ]
    });
    assert_eq!(sql_execution::check(&fixture, false), 2);
}

#[test]
fn named_projection_uses_the_computed_group_key() {
    let source = r#"

local Deal=tq.namespace('metric_sql').Deal:with_namespace(tq.namespace('metric_sql'))
local lower=tq.namespace('lower_sales');tq.set_default_namespace(lower)
local key=Deal.buyer:lower()
local sales=key:image{'email'}
sales.revenue=Deal.amount:sum{by=key}
sales.deals=Deal:count{by=key}
lower.Sales=sales

return lower.Sales:with_namespace(lower)
"#;
    let alternate = r#"

local Deal=tq.namespace('metric_sql').Deal:with_namespace(tq.namespace('metric_sql'))
local upper=tq.namespace('upper_sales');tq.set_default_namespace(upper)
local sales=Deal.buyer:upper():image{'email'}
upper.Sales=sales
return upper.Sales:with_namespace(upper)
"#;
    let model = Model::new(&[
        ("demo/deals.lua", DEALS),
        ("demo/model.lua", source),
        ("demo/alternate.lua", alternate),
    ]);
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

local Deal=tq.namespace('metric_sql').Deal:with_namespace(tq.namespace('metric_sql'))
local groups=tq.file_namespace('buyers');tq.set_default_namespace(groups)
local observations=Deal:filter(Deal.buyer:is_not()):with_namespace(tq.namespace('metric_sql'))
local key=tq.tuple{country=observations.country,buyer=observations.buyer}
local total=observations.amount:sum{by=key}
local buyers=total:defined()
buyers.total=total
local mean=buyers.total:avg{by=buyers.country}
local out=tq.Unit:with_namespace(tq.file_namespace('out'))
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
    let shape = sql_execution::profile(sql);
    assert_eq!(shape.occurrences("function:SUM"), 1, "{sql}");
    assert_eq!(shape.occurrences("function:AVG"), 1, "{sql}");
    let uses = |dependent: &str, dependency: &str| {
        let stage = |operation: &str| {
            sql.strip_prefix("WITH\n")
                .unwrap()
                .split("\n\n")
                .find(|section| section.contains(operation))
                .unwrap()
        };
        let name = stage(dependency).split_once(" AS (").unwrap().0;
        stage(dependent).contains(&format!("FROM {name}"))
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

local Deal=tq.namespace('metric_sql').Deal:with_namespace(tq.namespace('metric_sql'))
local groups=tq.file_namespace('buyers');tq.set_default_namespace(groups)
local ns=tq.namespace('metric_sql')
local observations=Deal:filter(Deal.buyer:is_not()):with_namespace(ns)
local key=tq.tuple{buyer=observations.buyer,country=observations.country}
local buyers=key:image()
local big=observations:filter(observations.amount:gte(10)):with_namespace(ns)
local big_key=tq.tuple{buyer=big.buyer,country=big.country}
buyers.total=big.amount:sum{by=big_key}
buyers.deals=observations:count{by=key}
local countries=buyers.country:image{'country'}
countries.mean=(buyers.total+buyers.deals):avg{by=buyers.country}
countries.mean_deals=buyers.deals:avg{by=buyers.country}
local summary=tq.Unit:with_namespace(tq.namespace('metric_sql_summary'))
summary.largest=(countries.mean+countries.mean_deals):max()
local queries=tq.namespace('metric_sql_queries')
queries:with_fields_in(queries).countries=countries
queries.summary=tq.Unit
return countries
"#;
    let model = Model::new(&[
        ("demo/deals.lua", DEALS),
        ("demo/reports.lua", source),
        (
            "demo/model.lua",
            " local ns=tq.namespace('metric_sql_queries');return ns.countries:with_namespace(ns)",
        ),
        ("demo/summary.lua", "return tq.namespace('metric_sql_queries').summary:with_namespace(tq.namespace('metric_sql_summary'))"),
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

local Deal=tq.namespace('metric_sql').Deal:with_namespace(tq.namespace('metric_sql'))
local groups=tq.file_namespace('buyers');tq.set_default_namespace(groups)
local big=Deal:filter(Deal.amount:gte(10)):with_namespace(tq.namespace('metric_sql'))
local total=big.amount:sum{by=big.buyer}
local buyers=total:defined()
buyers.total=total
buyers.deals=big:count{by=big.buyer}
local out=tq.Unit:with_namespace(tq.file_namespace('out'))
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

local ns=tq.use('facts')
ns.Row=tq.dimension{key=tq.Integer}
local row=ns.Row:with_namespace(ns)
row:declare('fact',tq.String)
local out=ns.Row:with_namespace(tq.file_namespace('out'))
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
        has_error(&report, "no method fact for receiver"),
        "{report}"
    );
}

#[test]
fn totals_with_different_filters_keep_independent_populations() {
    let source = r#"

local Deal=tq.namespace('metric_sql').Deal:with_namespace(tq.namespace('metric_sql'))
local ns=tq.namespace('metric_sql')
local low=Deal:filter(Deal.amount:lt(20)):with_namespace(ns)
local high=Deal:filter(Deal.amount:gte(20)):with_namespace(ns)
local low_total=low.amount:sum()
local high_total=high.amount:sum()
local out=tq.Unit:with_namespace(tq.file_namespace('out'))
out.low_sales=low_total
out.high_sales=high_total


return out
"#;
    let separate = source
        .replace("", "")
        .replace("", "");
    let empty = separate
        .replace("Deal.amount:lt(20)", "Deal.amount:lt(0)")
        .replace(
            "tq.Unit:with_namespace(tq.file_namespace('out'))",
            "low_total:defined()",
        );
    let filtered = separate.replace(
        "return out",
        "return tq.Unit:filter(out.low_sales:lt(0)):with_namespace(tq.file_namespace('out'))",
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

local Deal=tq.namespace('metric_sql').Deal:with_namespace(tq.namespace('metric_sql'))
local ns=tq.namespace('metric_sql')
local min_amt=tq.Number:parameter('min_amt','Minimum deal amount')
local Large=Deal:filter(Deal.amount:gt(min_amt))
local large=Large:with_namespace(ns)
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
            "Large.identifier=large.id.key[1]; return Large",
            json!([{"identifier":2},{"identifier":3}]),
        ),
        (
            "grouped",
            "local rows=large.buyer:image{'buyer'}; rows.total=large.amount:sum{by=large.buyer}; return rows",
            json!([{"buyer":"b","total":50}]),
        ),
        (
            "membership",
            "local rows=Deal:with_namespace(out); rows.identifier=Deal.id.key[1]; rows.large=Deal:is(large); return rows",
            json!([{"identifier":1,"large":false},{"identifier":2,"large":true},{"identifier":3,"large":true},
                   {"identifier":4,"large":false},{"identifier":5,"large":false}]),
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

local Deal=tq.namespace('metric_sql').Deal:with_namespace(tq.namespace('metric_sql'))
tq.set_default_namespace(tq.file_namespace('group_keys'))
local RuDeals=Deal:filter(Deal.country:eq('RU')):with_namespace(tq.namespace('metric_sql'))
local RuKeys=RuDeals.country:image()
local out=Deal:with_namespace(tq.file_namespace('output'))
out.country=Deal.country:as_type(RuKeys)
return out
"#;
    let model = Model::new(&[("demo/deals.lua", DEALS), ("demo/model.lua", source)]);
    let report = model.rebuild();
    assert!(
        has_error(
            &report,
            "as_type cannot prove \"RU\"; use a conversion or rounding operation"
        ),
        "{}",
        report["errors"]
    );
}

/// An invalid temporal literal names the declared unit, not its carrier.
#[test]
fn invalid_day_literal_names_the_day() {
    let source = r#"

local ns=tq.file_namespace('typed_days')
ns.Event=tq.dimension{key=tq.Integer}
local Event=ns.Event:with_namespace(ns)
Event.day=tq.value(tq.Day,'2026-02-30')
return Event
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert!(
        has_error(&report, "invalid literal for Day: '2026-02-30'"),
        "{}",
        report["errors"]
    );
}

/// The message names the target dimension, not its carrier or a placeholder.
#[test]
fn as_type_names_the_unproved_temporal_target() {
    let source = r#"

local ns=tq.file_namespace('typed_casts')
ns.Event=tq.dimension{key=tq.Integer}
local Event=ns.Event:with_namespace(ns)
Event:declare('at',tq.Time)
Event.hour=Event.at:as_type(tq.Hour)
return Event
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert!(
        has_error(
            &report,
            "as_type cannot prove Hour; use a conversion or rounding operation"
        ),
        "{}",
        report["errors"]
    );
}

#[test]
fn two_reports_share_a_key_name_on_disjoint_domains_in_one_namespace() {
    let source = r#"

local Deal=tq.namespace('metric_sql').Deal:with_namespace(tq.namespace('metric_sql'))
local keys=tq.namespace('report_keys')
tq.set_default_namespace(keys)
tq.use(keys)
local internal=Deal.amount:literal('sales@internal.test')
local external=Deal.amount:literal('sales@external.test')
keys.Internal=internal:image{'email'}
keys.External=external:image{'email'}
local internal_sales=keys.Internal
local external_sales=keys.External
local out=tq.Unit:with_namespace(tq.file_namespace('output'))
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
                && row[1]
                    .as_str()
                    .is_some_and(|key| key.starts_with("email\0")))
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
