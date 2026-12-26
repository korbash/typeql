//! One path from Lua through the saved cells to executed SQL. The expected
//! rows come from the definitions in `reference`, not from the engine.
use super::reference::{fact, Compare, Metric, Reduction, Set, Value as Fact, World};
use super::*;

const MODEL: &str = r#"
local shop=tq.namespace('shop')
tq.set_default_namespace(shop)
tq.use(shop)
shop.User=tq.dimension{key=tq.Integer}
shop.Deal=tq.dimension{key=tq.Integer}
local User,Deal=shop.User,shop.Deal
Deal:declare('buyer',User|nil)
Deal:declare('amount',tq.Integer|nil)
shop.Large=Deal:filter(Deal.amount:gt(100))
User.total=shop.Large.amount:sum{by=shop.Large.buyer}
local db=tq.namespace('db')
local users=User:materialized_as{database='main',table='users'}
users.ID=User.id.key[1]
db.USERS=users
local deals=Deal:materialized_as{database='main',table='deals'}
deals.ID=Deal.id.key[1]
deals.BUYER=Deal.buyer.id.key[1]
deals.AMOUNT=Deal.amount
db.DEALS=deals
return true
"#;
const TOTALS: &str = "local shop=tq.use('shop')\nlocal out=shop.User:with_namespace(tq.file_namespace())\nout.number=shop.User.id.key[1]\nout.sum=shop.User.total\nreturn out\n";
const SELECTED: &str = "local shop=tq.use('shop')\nlocal out=shop.Large:with_namespace(tq.file_namespace())\nout.number=shop.Large.id.key[1]\nreturn out\n";

/// Buyer 1 loses one of two deals at the higher bound, buyer 2 loses all.
/// Deals 6 and 7 have no buyer or no amount, buyer 4 has no deals.
const DEALS: [(i64, Option<i64>, Option<i64>); 8] = [
    (1, Some(1), Some(150)),
    (2, Some(1), Some(250)),
    (3, Some(2), Some(150)),
    (4, Some(2), Some(100)),
    (5, Some(3), Some(250)),
    (6, None, Some(900)),
    (7, Some(3), None),
    (8, Some(3), Some(250)),
];

fn world() -> World {
    let mut world = World::default();
    for user in 1..=4 {
        world.insert(fact("User", user), &[]);
    }
    for (id, buyer, amount) in DEALS {
        world.insert(
            fact("Deal", id),
            &[
                ("buyer", buyer.map_or(Fact::Null, |id| fact("User", id))),
                ("amount", amount.map_or(Fact::Null, Fact::Int)),
            ],
        );
    }
    world
}

fn expected(bound: i64) -> [Value; 2] {
    let world = world();
    let large = Set::Filter(
        Box::new(Set::Carrier("Deal")),
        Box::new(Metric::Compare(
            Compare::Gt,
            Box::new(Metric::Field("amount")),
            Box::new(Metric::Constant(Fact::Int(bound))),
        )),
    );
    let total = Metric::Aggregate {
        reduction: Reduction::Sum,
        source: large.clone(),
        value: Box::new(Metric::Field("amount")),
        by: Box::new(Metric::Field("buyer")),
    };
    let number = |value: &Fact| match value {
        Fact::Null => Value::Null,
        Fact::Int(n) => json!(n),
        other => panic!("not a column: {other:?}"),
    };
    let rows = |set: &Set, names: &[&str], columns: &[Metric]| {
        world
            .rows(set, columns)
            .iter()
            .map(|row| names.iter().map(|n| n.to_string()).zip(row.iter().map(number)).collect::<serde_json::Map<_, _>>())
            .map(Value::Object)
            .collect::<Value>()
    };
    [
        rows(&Set::Carrier("User"), &["number", "sum"], &[Metric::KeyPart(1), total]),
        rows(&large, &["number"], &[Metric::KeyPart(1)]),
    ]
}

fn sql(model: &Model) -> [Value; 2] {
    ["totals.lua", "selected.lua"].map(|path| {
        model.rpc(
            "typeql/explorer",
            json!({"args":["--compile",json!({"selector":{"path":model.0.join(path)}}).to_string()]}),
        )
    })
}

fn execute(compiled: &[Value; 2], bound: i64) {
    let deals = DEALS.map(|(id, buyer, amount)| json!({"ID":id,"BUYER":buyer,"AMOUNT":amount}));
    let queries = compiled
        .iter()
        .zip(expected(bound))
        .map(|(query, rows)| json!({"name":format!("bound {bound}"),"sql":query["sql"],"parameters":query["parameters"],"expected":rows}))
        .collect::<Vec<_>>();
    let integer = |name: &str| json!({"name":name,"kind":"integer"});
    let fixture = json!({"tables":[
        {"database":"main","name":"users","fields":[integer("ID")],"rows":[{"ID":1},{"ID":2},{"ID":3},{"ID":4}]},
        {"database":"main","name":"deals","fields":[integer("ID"),integer("BUYER"),integer("AMOUNT")],"rows":deals}
    ],"queries":queries});
    assert_eq!(sql_execution::check(&fixture, false), 2);
}

#[test]
fn a_filtered_sum_keeps_its_type_and_rows_through_a_reopened_store() {
    let model = Model::new(&[("shop.lua", MODEL), ("totals.lua", TOTALS), ("selected.lua", SELECTED)]);
    assert_errors(&model.rebuild(), &[]);
    let cell = |model: &Model| {
        let cells = logical_cells(model, "");
        let (key, id) = cells.iter().find(|(key, _)| key.contains("total") && !key.contains("totals")).expect("published sum");
        let cell = model.rpc("typeql/inspect", json!({"cell":id}));
        (key.clone(), id.clone(), cell["result"]["type_hash"].clone())
    };
    let low = cell(&model);
    assert!(low.2.is_string(), "{low:?}");
    let compiled = sql(&model);
    execute(&compiled, 100);

    // A new owner decodes the saved cells and derives the same query.
    assert!(model.command(&["owner", "stop"]).status.success());
    assert_eq!(sql(&model), compiled);
    assert_eq!(cell(&model), low);

    let edited = model.save("shop.lua", &MODEL.replace("gt(100)", "gt(200)"));
    assert_errors(&edited, &[]);
    execute(&sql(&model), 200);
    let high = cell(&model);
    assert_eq!(high.0, low.0);
    assert_ne!(high.1, low.1, "another selection is another formula");
    assert_eq!(high.2, low.2, "the selection does not change User -> Number | Null");

    // Returning to the first text returns the first cell.
    assert_errors(&model.save("shop.lua", MODEL), &[]);
    assert_eq!(cell(&model), low);
}

const PARTNERS: &str = r#"
local shop=tq.namespace('shop')
tq.set_default_namespace(shop)
tq.use(shop)
shop.User=tq.dimension{key=tq.Integer}
shop.Deal=tq.dimension{key=tq.Integer}
local User,Deal=shop.User,shop.Deal
User:declare('country',tq.String)
shop.German=User:filter(User.country:eq('DE'))
shop.German.tax=User.id.key[1]*10
Deal:declare('partner',shop.German)
Deal:declare('helper',shop.German|nil)
Deal:declare('buyer',User)
Deal.partner_one=Deal.partner
Deal.partner_two=Deal.partner_one
Deal.helper_two=Deal.helper
local db=tq.namespace('db')
local users=User:materialized_as{database='main',table='users'}
users.ID=User.id.key[1]
users.COUNTRY=User.country
db.USERS=users
local deals=Deal:materialized_as{database='main',table='deals'}
deals.ID=Deal.id.key[1]
deals.PARTNER=Deal.partner.id.key[1]
deals.HELPER=Deal.helper.id.key[1]
deals.BUYER=Deal.buyer.id.key[1]
db.DEALS=deals
return true
"#;
const PARTNER_REPORT: &str = r#"
local shop=tq.use('shop')
local Deal=shop.Deal
local out=Deal:with_namespace(tq.file_namespace())
out.number=Deal.id.key[1]
out.country=Deal.partner_two.country
out.partner_tax=Deal.partner_two.tax
out.helper_tax=Deal.helper_two.tax
out.buyer_tax=Deal.buyer.tax
return out
"#;

/// The filter belongs to the type of the reference: two publications later
/// a metric of German users has no null in its type. A plain reference to a
/// user still does, although both have the same static bound. The type trusts
/// the declaration, the rows do not: partner 9 has no row, and partner 2 is
/// not German, so the column holds no fact of the declared set. Their metrics
/// are null rather than a computed number.
#[test]
fn a_reference_keeps_the_exact_set_of_its_target_through_publications() {
    let model = Model::new(&[("shop.lua", PARTNERS), ("report.lua", PARTNER_REPORT)]);
    assert_errors(&model.rebuild(), &[]);
    let shown = display(&model, "report.lua");
    let nullable = |name: &str| {
        let columns = shown["columns"].as_array().unwrap();
        columns.iter().find(|column| column["name"] == name).unwrap()["nullable"].clone()
    };
    assert_eq!(nullable("partner_tax"), false, "{shown}");
    assert_eq!(nullable("country"), false, "{shown}");
    assert_eq!(nullable("helper_tax"), true, "{shown}");
    assert_eq!(nullable("buyer_tax"), true, "{shown}");

    let users = [(1, "DE"), (2, "FR"), (3, "DE")];
    let deals = [
        (1, 1, Some(3), 2),
        (2, 3, None, 3),
        (3, 1, Some(1), 1),
        (4, 2, None, 2),
        (5, 9, None, 1),
    ];
    let mut world = World::default();
    for (id, country) in users {
        world.insert(fact("User", id), &[("country", super::reference::text(country))]);
    }
    for (id, partner, helper, buyer) in deals {
        let partner = if partner == 2 { Fact::Null } else { fact("User", partner) };
        world.insert(
            fact("Deal", id),
            &[
                ("partner", partner),
                ("helper", helper.map_or(Fact::Null, |id| fact("User", id))),
                ("buyer", fact("User", buyer)),
            ],
        );
    }
    fn boxed<T>(value: T) -> Box<T> {
        Box::new(value)
    }
    let german = Set::Filter(
        boxed(Set::Carrier("User")),
        boxed(Metric::Compare(
            Compare::Eq,
            boxed(Metric::Field("country")),
            boxed(Metric::Constant(super::reference::text("DE"))),
        )),
    );
    let tax = Metric::On(
        german,
        boxed(Metric::Multiply(boxed(Metric::KeyPart(1)), boxed(Metric::Constant(Fact::Int(10))))),
    );
    let through = |field, then: &Metric| Metric::Path(boxed(Metric::Field(field)), boxed(then.clone()));
    let columns = [
        ("number", Metric::KeyPart(1)),
        ("country", through("partner", &Metric::Field("country"))),
        ("partner_tax", through("partner", &tax)),
        ("helper_tax", through("helper", &tax)),
        ("buyer_tax", through("buyer", &tax)),
    ];
    let rows = world.rows(&Set::Carrier("Deal"), &columns.clone().map(|(_, metric)| metric));
    let expected = rows
        .iter()
        .map(|row| {
            let cells = columns.iter().zip(row).map(|((name, _), value)| {
                let value = match value {
                    Fact::Null => Value::Null,
                    Fact::Int(n) => json!(n),
                    Fact::Text(text) => json!(text),
                    other => panic!("not a column: {other:?}"),
                };
                (name.to_string(), value)
            });
            Value::Object(cells.collect())
        })
        .collect::<Vec<_>>();
    let query = aggregate_sql(&model, "report.lua");
    let field = |name: &str, kind: &str| json!({"name":name,"kind":kind});
    let users = users.map(|(id, country)| json!({"ID":id,"COUNTRY":country}));
    let deals = deals
        .map(|(id, partner, helper, buyer)| json!({"ID":id,"PARTNER":partner,"HELPER":helper,"BUYER":buyer}));
    let deal_fields = ["ID", "PARTNER", "HELPER", "BUYER"].map(|name| field(name, "integer"));
    let fixture = json!({"tables":[
        {"database":"main","name":"users","fields":[field("ID", "integer"), field("COUNTRY", "string")],"rows":users},
        {"database":"main","name":"deals","fields":deal_fields,"rows":deals}
    ],"queries":[{"name":"partners","sql":query["sql"],"parameters":query["parameters"],"expected":expected}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

const OVERLAPS: &str = r#"
local shop=tq.namespace('shop')
tq.set_default_namespace(shop)
tq.use(shop)
shop.User=tq.dimension{key=tq.Integer}
shop.Bot=tq.dimension{key=tq.Integer}
shop.Deal=tq.dimension{key=tq.Integer}
local User,Bot,Deal=shop.User,shop.Bot,shop.Deal
Deal:declare('buyer',User|nil)
Deal:declare('seller',User|nil)
Deal:declare('bot',Bot|nil)
Deal:declare('price',tq.Integer|nil)
Deal:declare('cost',tq.Integer|nil)
local deals=Deal:materialized_as{database='main',table='deals'}
deals.ID=Deal.id.key[1]
deals.BUYER=Deal.buyer.id.key[1]
deals.SELLER=Deal.seller.id.key[1]
deals.BOT=Deal.bot.id.key[1]
deals.PRICE=Deal.price
deals.COST=Deal.cost
tq.namespace('db').DEALS=deals
for name,D in pairs{users=User,bots=Bot} do
    local t=D:materialized_as{database='main',table=name}
    t.ID=D.id.key[1]
    tq.namespace('db')[name]=t
end
return true
"#;
const OVERLAP_REPORT: &str = r#"
local shop=tq.use('shop')
local D=shop.Deal
local out=tq.Unit:with_namespace(tq.file_namespace())
out.scalars=(D.price:image() | D.cost:image()):count()
out.three=(D.price:image() | D.cost:image() | D.id.key[1]:image()):count()
out.pairs=(tq.tuple(D.buyer,D.price):image() | tq.tuple(D.seller,D.price):image()):count()
out.owners=(tq.tuple(D.buyer:coalesce(D.bot),D.price):image() | tq.tuple(D.bot:coalesce(D.seller),D.price):image()):count()
return out
"#;

/// Two overlapping enumerations give one row per typed identity: equal keys
/// of two bases differ, and equal tuples agree on their null components.
#[test]
fn overlapping_sets_keep_one_row_per_fact() {
    let model = Model::new(&[("shop.lua", OVERLAPS), ("report.lua", OVERLAP_REPORT)]);
    assert_errors(&model.rebuild(), &[]);
    // buyer, seller, bot, price, cost
    let deals = [
        (Some(1), Some(1), None, Some(5), Some(5)),
        (Some(1), Some(2), Some(1), Some(5), Some(6)),
        (Some(2), Some(1), Some(2), None, Some(7)),
        (Some(2), Some(2), None, None, None),
        (None, None, Some(1), Some(5), Some(2)),
        (None, Some(3), None, Some(8), None),
        (None, None, None, None, None),
    ];
    let mut world = World::default();
    for (id, (buyer, seller, bot, price, cost)) in (1..).zip(deals) {
        let user = |id: Option<i64>| id.map_or(Fact::Null, |id| fact("User", id));
        let number = |n: Option<i64>| n.map_or(Fact::Null, Fact::Int);
        world.insert(
            fact("Deal", id),
            &[
                ("buyer", user(buyer)),
                ("seller", user(seller)),
                ("bot", bot.map_or(Fact::Null, |id| fact("Bot", id))),
                ("price", number(price)),
                ("cost", number(cost)),
            ],
        );
    }
    let field = Metric::Field;
    let image = |metric| Set::Image(Box::new(Set::Carrier("Deal")), Box::new(metric));
    let or = |a, b| Metric::Coalesce(Box::new(field(a)), Box::new(field(b)));
    let pair = |fact| image(Metric::Tuple(vec![fact, field("price")]));
    let count = |sets| world.set(&Set::Union(sets)).len();
    let expected = json!([{
        "scalars": count(vec![image(field("price")), image(field("cost"))]),
        "three": count(vec![image(field("price")), image(field("cost")), image(Metric::KeyPart(1))]),
        "pairs": count(vec![pair(field("buyer")), pair(field("seller"))]),
        "owners": count(vec![pair(or("buyer", "bot")), pair(or("bot", "seller"))]),
    }]);
    let query = aggregate_sql(&model, "report.lua");
    let sql = query["sql"].as_str().unwrap();
    assert!(sql.contains("FULL OUTER JOIN"), "{sql}");
    let names = ["ID", "BUYER", "SELLER", "BOT", "PRICE", "COST"];
    let fields = names.map(|name| json!({"name":name,"kind":"integer"}));
    let rows = (1..).zip(deals).map(|(id, (buyer, seller, bot, price, cost))| {
        json!({"ID":id,"BUYER":buyer,"SELLER":seller,"BOT":bot,"PRICE":price,"COST":cost})
    });
    let rows = rows.collect::<Vec<_>>();
    let ids = |name: &str| json!({"database":"main","name":name,"fields":[{"name":"ID","kind":"integer"}],"rows":[{"ID":1},{"ID":2},{"ID":3}]});
    let fixture = json!({"tables":[{"database":"main","name":"deals","fields":fields,"rows":rows}, ids("users"), ids("bots")],
        "queries":[{"name":"overlaps","sql":sql,"parameters":query["parameters"],"expected":expected}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

const ADDRESSES: &str = r#"
local shop=tq.namespace('shop')
tq.set_default_namespace(shop)
tq.use(shop)
shop.User=tq.dimension{key=tq.Integer}
shop.Bot=tq.dimension{key=tq.Integer}
shop.Deal=tq.dimension{key=tq.Integer}
local User,Bot,Deal=shop.User,shop.Bot,shop.Deal
User:declare('email',tq.String,{inverse=true})
Bot:declare('email',tq.String,{inverse=true})
shop.Owner=tq.one_of{User,Bot}
Deal:declare('user',User|nil)
Deal:declare('bot',Bot|nil)
Deal:declare('amount',tq.Integer)
Deal.owner=Deal.user:coalesce(Deal.bot)
local db=tq.namespace('db')
for name,D in pairs{users=User,bots=Bot} do
    local t=D:materialized_as{database='main',table=name}
    t.ID=D.id.key[1]
    t.EMAIL=D.email
    db[name]=t
end
local deals=Deal:materialized_as{database='main',table='deals'}
deals.ID=Deal.id.key[1]
deals.USER_ID=Deal.user.id.key[1]
deals.BOT_ID=Deal.bot.id.key[1]
deals.AMOUNT=Deal.amount
db.deals=deals
return true
"#;

/// The same key and the same address in two branches are two facts. An
/// address is a key of each branch and not of their union, so grouping by it
/// merges what grouping by the fact keeps apart.
#[test]
fn an_alternative_key_of_each_branch_is_no_key_of_the_union() {
    let report = "local shop=tq.use('shop')\nlocal D=shop.Deal\nlocal out=tq.Unit:with_namespace(tq.file_namespace())\n\
        out.owners=D.owner:image():count()\nout.addresses=D.owner.email:image():count()\n\
        out.found=shop.User.email:inverse('a@x').id.key[1]\n\
        out.of_user=D:filter(D.owner:eq(shop.User.email:inverse('a@x'))).amount:sum()\n\
        out.of_address=D:filter(D.owner.email:eq('a@x')).amount:sum()\nreturn out\n";
    let model = Model::new(&[("shop.lua", ADDRESSES), ("report.lua", report)]);
    assert_errors(&model.rebuild(), &[]);
    let query = aggregate_sql(&model, "report.lua");
    let field = |name: &str, kind: &str| json!({"name":name,"kind":kind});
    let owners = [field("ID", "integer"), field("EMAIL", "string")];
    let deal_fields = ["ID", "USER_ID", "BOT_ID", "AMOUNT"].map(|name| field(name, "integer"));
    let fixture = json!({"tables":[
        {"database":"main","name":"users","fields":owners,"rows":[{"ID":1,"EMAIL":"a@x"},{"ID":2,"EMAIL":"b@x"}]},
        {"database":"main","name":"bots","fields":owners,"rows":[{"ID":1,"EMAIL":"a@x"}]},
        {"database":"main","name":"deals",
            "fields":deal_fields,
            "rows":[
                {"ID":1,"USER_ID":1,"AMOUNT":10},{"ID":2,"BOT_ID":1,"AMOUNT":20},
                {"ID":3,"USER_ID":2,"AMOUNT":40},{"ID":4,"USER_ID":1,"AMOUNT":80},{"ID":5,"AMOUNT":160}
            ]}
    ],"queries":[{"name":"addresses","sql":query["sql"],"parameters":query["parameters"],
        "expected":[{"owners":3,"addresses":2,"found":1,"of_user":90,"of_address":110}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);

    let ambiguous = "local shop=tq.use('shop')\nlocal out=tq.Unit:with_namespace(tq.file_namespace())\n\
        out.found=shop.Owner.email:inverse('a@x').id\nreturn out\n";
    let saved = model.save("report.lua", ambiguous);
    assert!(!saved["errors"].as_array().unwrap().is_empty(), "{saved}");
}

const READER: &str = r#"
local shop=tq.use('shop')
local other=tq.namespace('other')
local Deal=shop.Deal
other.Again=Deal:filter(Deal.amount:gt(100))
other.Higher=Deal:filter(Deal.amount:gt(200))
other.Same=shop.Large
return true
"#;

/// A filter has one exact hash whether it is imported or written again in
/// another module, and a reader adds nothing to the cells it reads.
#[test]
fn an_imported_filter_has_the_local_hash_and_a_reader_leaves_cells_alone() {
    let model = Model::new(&[("shop.lua", MODEL)]);
    assert_errors(&model.rebuild(), &[]);
    let cell = |namespace: &str, name: &str| {
        let report = model.rpc("typeql/rebuildReport", json!({}));
        let names = report["names"].as_array().unwrap().clone();
        let row = names
            .iter()
            .find(|row| row[0] == namespace && row[1].as_str().is_some_and(|key| key.split('\0').next() == Some(name)))
            .unwrap_or_else(|| panic!("missing {namespace}.{name}: {names:?}"));
        model.rpc("typeql/inspect", json!({"cell":row[2]["cell"]}))
    };
    let result = |namespace: &str, name: &str| cell(namespace, name)["result"].clone();
    let before = ["Large", "Deal", "total"].map(|name| result("shop", name));
    assert!(before[0]["type_hash"].is_string(), "{before:?}");
    assert_errors(&model.save("reader.lua", READER), &[]);
    assert_eq!(["Large", "Deal", "total"].map(|name| result("shop", name)), before);

    let hash = |namespace: &str, name: &str| result(namespace, name)["type_hash"].clone();
    assert_eq!(hash("other", "Again"), before[0]["type_hash"]);
    assert_eq!(hash("other", "Same"), before[0]["type_hash"]);
    assert_ne!(hash("other", "Higher"), before[0]["type_hash"], "another bound is another set");
    assert_ne!(before[0]["type_hash"], before[1]["type_hash"]);
}

const BY_ADDRESS: &str = r#"
local shop=tq.namespace('shop')
tq.set_default_namespace(shop)
tq.use(shop)
shop.User=tq.dimension{key=tq.Integer}
shop.Deal=tq.dimension{key=tq.Integer}
local User,Deal=shop.User,shop.Deal
User:declare('email',tq.String,{inverse=true})
Deal:declare('buyer',User|nil)
Deal:declare('amount',tq.Integer)
local db=tq.namespace('db')
local users=User:materialized_as{database='main',table='users'}
users.ID=User.id.key[1]
users.EMAIL=User.email
db.USERS=users
local deals=Deal:materialized_as{database='main',table='deals'}
deals.ID=Deal.id.key[1]
deals.BUYER_EMAIL=Deal.buyer.email
deals.AMOUNT=Deal.amount
db.DEALS=deals
return true
"#;

/// On one set the address and the ID are both keys, so grouping by either
/// gives the same groups. An address of nobody is no buyer in both.
#[test]
fn grouping_by_an_alternative_key_equals_grouping_by_the_fact() {
    let report = "local shop=tq.use('shop')\nlocal User,Deal=shop.User,shop.Deal\n\
        local out=User:with_namespace(tq.file_namespace())\nout.number=User.id.key[1]\n\
        out.by_buyer=Deal.amount:sum{by=Deal.buyer}\n\
        out.by_email=Deal.amount:sum{by=Deal.buyer.email}:at(User.email)\nreturn out\n";
    let model = Model::new(&[("shop.lua", BY_ADDRESS), ("report.lua", report)]);
    assert_errors(&model.rebuild(), &[]);
    let query = aggregate_sql(&model, "report.lua");
    let field = |name: &str, kind: &str| json!({"name":name,"kind":kind});
    let fixture = json!({"tables":[
        {"database":"main","name":"users","fields":[field("ID", "integer"), field("EMAIL", "string")],
            "rows":[{"ID":1,"EMAIL":"a@x"},{"ID":2,"EMAIL":"b@x"},{"ID":3,"EMAIL":"c@x"}]},
        {"database":"main","name":"deals",
            "fields":[field("ID", "integer"), field("BUYER_EMAIL", "string"), field("AMOUNT", "integer")],
            "rows":[
                {"ID":1,"BUYER_EMAIL":"a@x","AMOUNT":10},{"ID":2,"BUYER_EMAIL":"b@x","AMOUNT":20},
                {"ID":3,"BUYER_EMAIL":"a@x","AMOUNT":40},{"ID":4,"AMOUNT":80},{"ID":5,"BUYER_EMAIL":"nobody","AMOUNT":160}
            ]}
    ],"queries":[{"name":"keys","sql":query["sql"],"parameters":query["parameters"],"expected":[
        {"number":1,"by_buyer":50,"by_email":50},{"number":2,"by_buyer":20,"by_email":20},
        {"number":3,"by_buyer":null,"by_email":null}
    ]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

const VISITS: &str = r#"
local shop=tq.namespace('shop')
tq.set_default_namespace(shop)
shop.Deal=tq.dimension{key=tq.Integer}
local deal=shop.Deal:with_namespace(shop)
deal:declare('country',tq.String)
deal:declare('day',tq.Integer)
shop.Pairs=tq.tuple{country=deal.country,day=deal.day}:image{'country','day'}
shop.Visit=tq.dimension{key=tq.Integer}
local visit=shop.Visit:with_namespace(shop)
visit:declare('pair',shop.Pairs)
local db=tq.namespace('db')
local deals=shop.Deal:materialized_as{database='main',table='deals'}
deals.ID=shop.Deal.id.key[1]
deals.COUNTRY=deal.country
deals.DAY=deal.day
db.DEALS=deals
local visits=shop.Visit:materialized_as{database='main',table='visits'}
visits.ID=shop.Visit.id.key[1]
visits.COUNTRY=visit.pair.country
visits.DAY=visit.pair.day
db.VISITS=visits
local out=shop.Visit:with_namespace(tq.file_namespace())
out.number=shop.Visit.id.key[1]
out.place=visit.pair.country
return out
"#;

/// A reference to an image is a tuple: its roles are read without importing
/// the namespace in which the image publishes its fields.
#[test]
fn a_reference_to_an_image_keeps_its_tuple_roles() {
    let model = Model::new(&[("visits.lua", VISITS)]);
    assert_errors(&model.rebuild(), &[]);
    let query = aggregate_sql(&model, "visits.lua");
    let fields = [("ID", "integer"), ("COUNTRY", "string"), ("DAY", "integer")]
        .map(|(name, kind)| json!({"name":name,"kind":kind}));
    let rows = json!([{"ID":1,"COUNTRY":"DE","DAY":3}]);
    let fixture = json!({"tables":[
        {"database":"main","name":"deals","fields":fields,"rows":rows},
        {"database":"main","name":"visits","fields":fields,"rows":rows}
    ],"queries":[{"name":"roles","sql":query["sql"],"parameters":query["parameters"],
        "expected":[{"number":1,"place":"DE"}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}
