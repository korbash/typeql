//! Row keys of table representations (semantics §5.4, reverse-sources.md
//! «Ключ строки»): inferred from stored expressions, explicit `key` trusted,
//! a missing key is a declaration error naming the missing fact.
use super::*;

const DEALS: &str = r#"
local tq=require('typeql')
local ns=tq.namespace('keys')
ns.Deal=tq.dimension()
local deal=ns.Deal:with_namespace(ns)
deal:declare('id',tq.String)
deal:declare('amount',tq.Number)
local t=ns.Deal:materialized_as{database='main',table='deals'}
t.ID=deal.id
t.AMOUNT=deal.amount
tq.namespace('dwh').DEALS=t
return true
"#;

#[test]
fn keyless_table_names_the_missing_fact_and_an_explicit_key_is_accepted() {
    let model = Model::new(&[("demo/model.lua", DEALS)]);
    assert_errors(
        &model.rebuild(),
        &["ключ строки deals не выведен: не сохранена ни одна тотальная инъективная метрика Deal; сохраните её или укажите key"],
    );
    // A column named id is not a key: only a declaration proves uniqueness.
    let declared = DEALS.replace(
        "deal:declare('id',tq.String)",
        "deal:declare('id',tq.String,{inverse=true})",
    );
    assert_errors(&model.save("demo/model.lua", &declared), &[]);
    let explicit = DEALS.replace("table='deals'", "table='deals',key={'ID'}");
    assert_errors(&model.save("demo/model.lua", &explicit), &[]);
    let unknown = DEALS.replace("table='deals'", "table='deals',key={'DEAL_ID'}");
    assert_errors(
        &model.save("demo/model.lua", &unknown),
        &["row key column DEAL_ID is not a stored column of table deals"],
    );
    let repeated = DEALS.replace("table='deals'", "table='deals',key={'ID','ID'}");
    assert_errors(
        &model.save("demo/model.lua", &repeated),
        &["materialized_as key repeats column ID"],
    );
}

const DAILY: &str = r#"
local tq=require('typeql')
local ns=tq.namespace('keys')
ns.Deal=tq.dimension()
local deal=ns.Deal:with_namespace(ns)
deal:declare('id',tq.Integer,{inverse=true})
deal:declare('amount',tq.Number)
deal:declare('country',tq.String)
deal:declare('created_at',tq.Time)
local key=tq.tuple{day=deal.created_at:to_day(),country=deal.country}
local Days=key:image()
Days.revenue=deal.amount:sum{by=key}
local daily=tq.namespace('keys.daily')
daily:with_fields_in(daily).Days=Days
local days=daily.Days:with_namespace(daily)
local dwh=tq.namespace('dwh')
local t=daily.Days:materialized_as{database='main',table='daily'}
t.DAY=days.day
COUNTRY
t.REVENUE=days.revenue
dwh.DAILY=t
local totals=tq.namespace('keys.total')
local total=tq.Unit:with_namespace(totals)
total.revenue=deal.amount:sum()
local grand=tq.Unit:materialized_as{database='main',table='total'}
grand.REVENUE=total.revenue
dwh.TOTAL=grand
return true
"#;

#[test]
fn grouping_projections_form_a_composite_key_and_a_grand_total_has_the_empty_key() {
    let model = Model::new(&[(
        "demo/model.lua",
        &DAILY.replace("COUNTRY", "t.COUNTRY=days.country"),
    )]);
    assert_errors(&model.rebuild(), &[]);
    let without_country = DAILY.replace("COUNTRY", "");
    assert_errors(
        &model.save("demo/model.lua", &without_country),
        &["ключ строки daily не выведен: не сохранены роли ключа country множества { country: String, day: Day }; сохраните их или укажите key"],
    );
}

const CUBE: &str = r#"
local tq=require('typeql')
local ns=tq.namespace('keys')
ns.Deal=tq.dimension()
local deal=ns.Deal:with_namespace(ns)
deal:declare('id',tq.Integer,{inverse=true})
deal:declare('amount',tq.Number)
deal:declare('country',tq.String)
local report=require('spec.grouped_report')
local cube=report(ns.Deal,ns,function(input) return {country=input.country} end,{'country'},
  {{},{'country'}},{total=function(input,key) return input.amount:sum{by=key} end})
local cubes=tq.namespace('keys.cubes')
cubes:with_fields_in(cubes).Cube=cube
local rows=cubes.Cube:with_namespace(cubes)
local t=cubes.Cube:materialized_as{database='main',table='cube'}
t.COUNTRY=rows.country
LEVEL
t.TOTAL=rows.total
tq.namespace('dwh').CUBE=t
return true
"#;

#[test]
fn a_cube_is_keyed_by_its_roles_and_level() {
    let model = Model::new(&[(
        "demo/model.lua",
        &CUBE.replace("LEVEL", "t.LEVEL=rows.level"),
    )]);
    assert_errors(&model.rebuild(), &[]);
    let without_level = CUBE.replace("LEVEL", "");
    assert_errors(
        &model.save("demo/model.lua", &without_level),
        &["ключ строки cube не выведен: не сохранены роли ключа level множества { country: String, level: \"country\" } | { country: Unit, level: \"\" }; сохраните их или укажите key"],
    );
}

const ACTORS: &str = r#"
local tq=require('typeql')
local ns=tq.namespace('actors')
ns.User=tq.dimension(); ns.Bot=tq.dimension()
local user=ns.User:with_namespace(ns);user:declare('id',tq.Number,{inverse=true})
local bot=ns.Bot:with_namespace(ns);bot:declare('id',tq.Number,{inverse=true})
ns.Actor=tq.one_of{ns.User,ns.Bot}
local Actor=ns.Actor
local out=Actor:materialized_as{database='main',table='actors'KEY}
out.ID=Actor:case{{Actor:is(ns.User),user.id},{Actor:is(ns.Bot),bot.id}}
STORED
tq.namespace('dwh').ACTORS=out
return true
"#;

#[test]
fn a_union_of_bases_is_keyed_by_a_branch_discriminator_and_its_id() {
    let actors = |stored: &str, key: &str| ACTORS.replace("STORED", stored).replace("KEY", key);
    let model = Model::new(&[("demo/model.lua", &actors("", ""))]);
    // A user and a bot may share an ID: the ID alone does not key the rows.
    assert_errors(
        &model.rebuild(),
        &["ключ строки actors не выведен: Bot | User имеют пересекающиеся ID; нужен различитель ветви или key"],
    );
    // A stored discriminator with the common ID is the inferred key.
    assert_errors(
        &model.save("demo/model.lua", &actors("out.IS_BOT=Actor:is(ns.Bot)", "")),
        &[],
    );
    // An explicit key of a stored kind column and the ID is trusted.
    let kind = "out.KIND=Actor:case{{Actor:is(ns.User),'user'},{Actor:is(ns.Bot),'bot'}}";
    assert_errors(
        &model.save("demo/model.lua", &actors(kind, ",key={'KIND','ID'}")),
        &[],
    );
    // Rule 6: a case column with pairwise distinct literals is a branch
    // discriminator, so the key is inferred without `key`.
    assert_errors(&model.save("demo/model.lua", &actors(kind, "")), &[]);
}

const ROWS: &str = r#"
local tq=require('typeql')
local ns=tq.namespace('rows')
ns.Deal=tq.dimension(); ns.Item=tq.dimension(); ns.Copy=tq.dimension()
local deal=ns.Deal:with_namespace(ns)
deal:declare('id',tq.Integer,{inverse=true})
deal:declare('amount',tq.Number)
local item=ns.Item:with_namespace(ns)
item:declare('key',tq.product{source=tq.String,native=tq.String|nil},{inverse=true})
local copy=ns.Copy:with_namespace(ns)
copy:declare('load_id',tq.Integer,{inverse=true})
copy:declare('native_id',tq.String)
local dwh=tq.namespace('dwh')
local deals=ns.Deal:materialized_as{database='main',table='DEALS'}
deals.DEAL_ID=deal.id;deals.AMOUNT=deal.amount
dwh.DEALS=deals
deal:from{dwh.DEALS}
-- An explicit tuple key: the stored components of the key are its columns.
local items=ns.Item:materialized_as{database='main',table='ITEMS',key={'SOURCE','NATIVE'}}
items.SOURCE=item.key.source;items.NATIVE=item.key.native
dwh.ITEMS=items
item:from{dwh.ITEMS}
local copies=ns.Copy:materialized_as{database='main',table='COPIES'}
copies.LOAD_ID=copy.load_id;copies.NATIVE_ID=copy.native_id
dwh.COPIES=copies
copy:from{dwh.COPIES}
return ns
"#;

fn compiled(model: &Model, file: &str) -> Value {
    model.rpc(
        "typeql/explorer",
        json!({"args":["--compile",json!({"selector":{"path":model.0.join(file)}}).to_string()]}),
    )
}

#[test]
fn null_scalar_keys_tuple_keys_with_a_null_component_and_copies_by_load_id() {
    let deals = r#"
local tq=require('typeql')
local ns=require('demo.rows')
local deal=ns.Deal:with_namespace(ns)
local out=ns.Deal:with_namespace(tq.file_namespace('out'))
out.id=deal.id;out.amount=deal.amount
return out
"#;
    let items = r#"
local tq=require('typeql')
local ns=require('demo.rows')
local item=ns.Item:with_namespace(ns)
local out=ns.Item:with_namespace(tq.file_namespace('out'))
out.source=item.key.source;out.native=item.key.native
return out
"#;
    let events = r#"
local tq=require('typeql')
local ns=require('demo.rows')
local copy=ns.Copy:with_namespace(ns)
local events=copy.native_id:image{'id'}
events.copies=copy.load_id:count{by=copy.native_id}
return events
"#;
    let model = Model::new(&[
        (
            "demo/model.lua",
            "require('demo.deals'); require('demo.items'); return require('demo.events')",
        ),
        ("demo/rows.lua", ROWS),
        ("demo/deals.lua", deals),
        ("demo/items.lua", items),
        ("demo/events.lua", events),
    ]);
    assert_errors(&model.rebuild(), &[]);
    let [deals, items, events] =
        ["demo/deals.lua", "demo/items.lua", "demo/events.lua"].map(|file| compiled(&model, file));
    let fixture = json!({"tables":[
        {"database":"main","name":"DEALS","fields":[{"name":"DEAL_ID","kind":"number"},
         {"name":"AMOUNT","kind":"number"}],
         "rows":[{"DEAL_ID":1,"AMOUNT":10},{"DEAL_ID":null,"AMOUNT":5}]},
        {"database":"main","name":"ITEMS","fields":[{"name":"SOURCE","kind":"string"},
         {"name":"NATIVE","kind":"string"}],
         "rows":[{"SOURCE":"a","NATIVE":null},{"SOURCE":"a","NATIVE":"x"}]},
        {"database":"main","name":"COPIES","fields":[{"name":"LOAD_ID","kind":"number"},
         {"name":"NATIVE_ID","kind":"string"}],
         "rows":[{"LOAD_ID":1,"NATIVE_ID":"duplicate"},{"LOAD_ID":2,"NATIVE_ID":"duplicate"},
                 {"LOAD_ID":3,"NATIVE_ID":"another"}]}],
        "queries":[
            // A row whose whole scalar key is null yields no fact.
            {"name":"null scalar key","sql":deals["sql"],"parameters":deals["parameters"],
             "expected":[{"id":1,"amount":10}]},
            // A tuple key with a null component is still a key value.
            {"name":"tuple key with a null component","sql":items["sql"],"parameters":items["parameters"],
             "expected":[{"source":"a","native":null},{"source":"a","native":"x"}]},
            // Copies of one event are rows keyed by LOAD_ID; the event collapses them.
            {"name":"copies by load id","sql":events["sql"],"parameters":events["parameters"],
             "expected":[{"id":"duplicate","copies":2},{"id":"another","copies":1}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 3);
}
