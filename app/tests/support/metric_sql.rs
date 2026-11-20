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
