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
fn named_projection_uses_the_computed_group_key() {
    let source = r#"
local tq=require('typeql')
local Deal=require('demo.deals')
local key=Deal.buyer:lower()
local revenue=Deal.amount:sum{by=key}
local sales=tq.defined(revenue).with_namespace(tq.namespace('lower_sales')):keys{email=1}
sales.revenue=revenue;sales.deals=Deal:count{by=key}
local alternate=Deal.amount:sum{by=Deal.buyer:upper()}
tq.defined(alternate).with_namespace(tq.namespace('upper_sales')):keys{email=1}
local observed=sales.with_namespace(tq.file_namespace('observed'))
observed.email=sales.email;observed.revenue=sales.revenue;observed.deals=sales.deals
return observed
"#;
    let model = Model::new(&[("demo/deals.lua", DEALS), ("demo/model.lua", source)]);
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
local by=tq.pair(Deal.country,Deal.buyer)
local total=Deal.amount:sum{by=by}
local buyers=tq.defined(total).with_namespace(tq.file_namespace('buyers')):keys{country=1,buyer=2}
buyers.total=total
local mean=buyers.total:avg{by=buyers.country}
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
            .contains("metric call has been removed"),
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
local out=tq.Unit.with_namespace(tq.file_namespace('out'))
out.low_sales=low.amount:sum()
out.high_sales=high.amount:sum()
return out
"#;
    let model = Model::new(&[("demo/deals.lua", DEALS), ("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let query = aggregate_sql(&model, "demo/model.lua");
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
            "parameters":query["parameters"],"expected":[{"low_sales":35,"high_sales":220}]}]
    });
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn parameters_in_exact_source_predicates_are_collected() {
    let prefix = r#"
local tq=require('typeql')
local Deal=require('demo.deals')
local ns=tq.namespace('metric_sql')
local min_amt=tq.Number:parameter('min_amt','Minimum deal amount')
local large=Deal:filter(Deal.amount:gt(min_amt)).with_namespace(ns)
local out=tq.file_namespace('output')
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
            "local total=large.amount:sum{by=large.buyer}; local rows=tq.defined(total).with_namespace(out); rows:keys{buyer=1}; rows.total=total; return rows",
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
local RuDeals=Deal:filter(Deal.country:eq('RU')).with_namespace(tq.namespace('metric_sql'))
local RuKeys=tq.defined(RuDeals:count{by=RuDeals.country})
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
