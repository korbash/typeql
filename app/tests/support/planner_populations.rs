//! Path-sensitive conditions and exact enumeration of stored image populations.
use super::{aggregate_sql, assert_errors, json, sql_execution, Model, Value};

#[test]
fn d5_country_constraints_stay_on_the_selected_reference() {
    let source = r#"
local n, w = tq.namespace('shop'), tq.namespace('storage')
tq.use(n)
tq.set_default_namespace(n)
n.Person = tq.dimension{key=tq.Integer}
local Person = n.Person

Person:declare('country', tq.String | nil)
local people = Person:materialized_as{database='fixture',table='PEOPLE'}
people.ID = Person.id.key[1]
people.COUNTRY = Person.country
w.People = people

n.Deal = tq.dimension{key=tq.Integer}
local Deal = n.Deal

Deal:declare('buyer', Person | nil)
Deal:declare('seller', Person | nil)
local deals = Deal:materialized_as{database='fixture',table='DEALS'}
deals.ID = Deal.id.key[1]
deals.BUYER_ID = Deal.buyer.id.key[1]
deals.SELLER_ID = Deal.seller.id.key[1]
w.Deals = deals

local b, s = Deal.buyer.country, Deal.seller.country
local out = Deal:with_namespace(tq.file_namespace('output'))
out.identifier = Deal.id.key[1]
out.buyer_country = b
out.seller_country = s
out.same_country = b:eq(s)
out.missing = Deal:case{
    {b:eq('DE'):and_(s:is()), 'seller'},
    {s:eq('DE'):and_(b:is()), 'buyer'}
}
return out
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let query = aggregate_sql(&model, "demo/model.lua");
    let sql = query["sql"].as_str().unwrap();
    let profile = sql_execution::profile(sql);
    assert_eq!(
        profile.occurrences(r#"table:"fixture"."DEALS""#),
        1,
        "{sql}"
    );
    assert_eq!(
        profile.occurrences(r#"table:"fixture"."PEOPLE""#),
        1,
        "{sql}"
    );
    assert_eq!(query["parameters"], json!([]));
    assert_eq!(
        query["result_columns"],
        json!([
            {"name":"buyer_country","type":"String","nullable":true},
            {"name":"identifier","type":"Integer","nullable":false},
            {"name":"missing","type":"String","nullable":true},
            {"name":"same_country","type":"Bool","nullable":true},
            {"name":"seller_country","type":"String","nullable":true}
        ])
    );
    // Both an absent person and a person without a country must pass the
    // country-absence test. The empty string is a present country.
    let fixture = json!({
        "tables":[
            {"database":"fixture","name":"PEOPLE","fields":[
                {"name":"ID","kind":"integer"},{"name":"COUNTRY","kind":"string"}],
             "rows":[{"ID":1,"COUNTRY":"DE"},{"ID":2,"COUNTRY":null},{"ID":3,"COUNTRY":""}]},
            {"database":"fixture","name":"DEALS","fields":[
                {"name":"ID","kind":"integer"},{"name":"BUYER_ID","kind":"integer"},{"name":"SELLER_ID","kind":"integer"}],
             "rows":[
                {"ID":10,"BUYER_ID":1,"SELLER_ID":2},
                {"ID":11,"BUYER_ID":2,"SELLER_ID":1},
                {"ID":12,"BUYER_ID":1,"SELLER_ID":null},
                {"ID":13,"BUYER_ID":null,"SELLER_ID":1},
                {"ID":14,"BUYER_ID":1,"SELLER_ID":3},
                {"ID":15,"BUYER_ID":1,"SELLER_ID":1},
                {"ID":16,"BUYER_ID":null,"SELLER_ID":null}
            ]}
        ],
        "queries":[{"name":"same metric on different references","selector":true,
            "sql":sql,"parameters":query["parameters"],"expected":[
                {"identifier":10,"buyer_country":"DE","seller_country":null,"same_country":null,"missing":"seller"},
                {"identifier":11,"buyer_country":null,"seller_country":"DE","same_country":null,"missing":"buyer"},
                {"identifier":12,"buyer_country":"DE","seller_country":null,"same_country":null,"missing":"seller"},
                {"identifier":13,"buyer_country":null,"seller_country":"DE","same_country":null,"missing":"buyer"},
                {"identifier":14,"buyer_country":"DE","seller_country":"","same_country":false,"missing":null},
                {"identifier":15,"buyer_country":"DE","seller_country":"DE","same_country":true,"missing":null},
                {"identifier":16,"buyer_country":null,"seller_country":null,"same_country":null,"missing":null}
            ]}]
    });
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn d5_stored_images_of_the_same_type_keep_their_own_population() {
    // There is no physical Deal source. The two tables have identical
    // shapes and share one key, yet neither enumerates the other image.
    let model = Model::new(&[
        (
            "demo/schema.lua",
            r#"
local n, w = tq.namespace('shop'), tq.namespace('storage')
tq.use(n)
tq.set_default_namespace(n)
n.Deal = tq.dimension{key=tq.Integer}
local Deal = n.Deal
Deal:declare('state', tq.String)
Deal:declare('day', tq.Integer)
Deal:declare('country', tq.String | nil)

local function store(state, name, table_name)
    local fields = tq.namespace(state)
    local selected = Deal:filter(Deal.state:eq(state)):with_namespace(n)
    local image = tq.tuple{day=selected.day,country=selected.country}:image()
    n:with_fields_in(fields)[name] = image
    local view = n[name]:with_namespace(fields)
    local t = n[name]:materialized_as{database='fixture',table=table_name}
    t.DAY = view.day
    t.COUNTRY = view.country
    w[name] = t
end
store('paid','Paid','PAID_DAYS')
store('failed','Failed','FAILED_DAYS')
"#,
        ),
        (
            "demo/paid.lua",
            "return tq.namespace('shop').Paid:with_namespace(tq.namespace('paid'))",
        ),
        (
            "demo/failed.lua",
            "return tq.namespace('shop').Failed:with_namespace(tq.namespace('failed'))",
        ),
        (
            "demo/labels.lua",
            "local d=tq.namespace('shop').Paid;local view=d:with_namespace(tq.namespace('paid'));local out=d:with_namespace(tq.file_namespace('labels'));out.caption=d:case{{view.country:is_not(),'shown'}};return out",
        ),
    ]);
    assert_errors(&model.rebuild(), &[]);
    let table = |name: &str, rows: Value| {
        json!({"database":"fixture","name":name,
        "fields":[{"name":"DAY","kind":"integer"},{"name":"COUNTRY","kind":"string"}],"rows":rows})
    };
    let tables = [
        table(
            "PAID_DAYS",
            json!([{"DAY":1,"COUNTRY":"DE"},{"DAY":1,"COUNTRY":null},{"DAY":2,"COUNTRY":""}]),
        ),
        table(
            "FAILED_DAYS",
            json!([{"DAY":1,"COUNTRY":"DE"},{"DAY":3,"COUNTRY":null}]),
        ),
    ];
    let schema = json!([
        {"name":"country","type":"String","nullable":true},
        {"name":"day","type":"Integer","nullable":false}
    ]);
    let mut queries = vec![];
    let mut population_types = std::collections::BTreeMap::new();
    for (path, source, columns, expected) in [
        (
            "demo/paid.lua",
            "PAID_DAYS",
            schema.clone(),
            json!([
                {"day":1,"country":"DE"},{"day":1,"country":null},{"day":2,"country":""}
            ]),
        ),
        (
            "demo/failed.lua",
            "FAILED_DAYS",
            schema,
            json!([
                {"day":1,"country":"DE"},{"day":3,"country":null}
            ]),
        ),
        // Rendering can erase a difference between two keys, never their multiplicity.
        (
            "demo/labels.lua",
            "PAID_DAYS",
            json!([{"name":"caption","type":"String","nullable":true}]),
            json!([{"caption":"shown"},{"caption":null},{"caption":"shown"}]),
        ),
    ] {
        let query = aggregate_sql(&model, path);
        let domain = &query["inspection"]["dimension"];
        let key = domain["type"]["key"].as_str().expect("static type key");
        let cell = domain["cell"].as_str().expect("population cell");
        if path != "demo/labels.lua" {
            population_types.insert(cell.to_owned(), key.to_owned());
        }
        assert_eq!(query["parameters"], json!([]), "{path}");
        assert_eq!(query["result_columns"], columns, "{path}");
        let sql = query["sql"].as_str().unwrap();
        let profile = sql_execution::profile(sql);
        assert_eq!(profile.table_reads().len(), 1, "{path}: {sql}");
        assert_eq!(
            profile.occurrences(&format!(r#"table:"fixture"."{source}""#)),
            1,
            "{path}: {sql}"
        );
        queries.push(json!({"name":path,"selector":true,"sql":sql,
            "parameters":query["parameters"],"expected":expected}));
    }
    assert_eq!(population_types.len(), 2, "different image cells");
    assert_eq!(
        population_types
            .values()
            .collect::<std::collections::BTreeSet<_>>()
            .len(),
        1,
        "same static type"
    );
    assert_eq!(
        sql_execution::check(&json!({"tables":tables,"queries":queries}), false),
        3
    );
}
