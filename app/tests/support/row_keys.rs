//! Row keys of table representations (semantics §5.4, reverse-sources.md
//! «Ключ строки»): inferred from stored expressions, explicit `key` trusted,
//! a missing key is a declaration error naming the missing fact.
use super::*;

const DEALS: &str = r#"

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

local ns=tq.namespace('keys')
ns.Deal=tq.dimension()
local deal=ns.Deal:with_namespace(ns)
deal:declare('id',tq.Integer,{inverse=true})
deal:declare('amount',tq.Number)
deal:declare('country',tq.String)
local report=tq.use('probe_cube').build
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
deal:require_storage{from={dwh.DEALS}}
-- An explicit tuple key: the stored components of the key are its columns.
local items=ns.Item:materialized_as{database='main',table='ITEMS',key={'SOURCE','NATIVE'}}
items.SOURCE=item.key.source;items.NATIVE=item.key.native
dwh.ITEMS=items
item:require_storage{from={dwh.ITEMS}}
local copies=ns.Copy:materialized_as{database='main',table='COPIES'}
copies.LOAD_ID=copy.load_id;copies.NATIVE_ID=copy.native_id
dwh.COPIES=copies
copy:require_storage{from={dwh.COPIES}}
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

local ns=tq.use('rows')
local deal=ns.Deal:with_namespace(ns)
local out=ns.Deal:with_namespace(tq.file_namespace('out'))
out.id=deal.id;out.amount=deal.amount
return out
"#;
    let items = r#"

local ns=tq.use('rows')
local item=ns.Item:with_namespace(ns)
local out=ns.Item:with_namespace(tq.file_namespace('out'))
out.source=item.key.source;out.native=item.key.native
return out
"#;
    let events = r#"

local ns=tq.use('rows')
local copy=ns.Copy:with_namespace(ns)
local events=copy.native_id:image{'id'}
events.copies=copy.load_id:count{by=copy.native_id}
return events
"#;
    let model = Model::new(&[
        (
            "demo/model.lua",
            " return tq.Unit",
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

#[test]
fn a_single_nullable_role_is_a_key_even_when_its_only_column_is_null() {
    let source = r#"
local n=tq.namespace('roles')
n.Event=tq.dimension()
local e=n.Event:with_namespace(n)
e:declare('serial',tq.Integer,{inverse=true})
e:declare('label',tq.String|nil)
local key=tq.tuple{x=e.label}
local groups=key:image()
groups.n=e:count{by=key}
n:with_fields_in(n).Groups=groups
local g=n.Groups:with_namespace(n)
local w=tq.namespace('warehouse')
STORAGE
return g
"#;
    let events = r#"
local t=n.Event:materialized_as{database='main',table='EVENTS'}
t.K=e.serial
t.V=e.label
w.Events=t
"#;
    let stored = r#"
local t=n.Groups:materialized_as{database='main',table='GROUPS'}
t.V=g.x
t.N=g.n
w.Groups=t
"#;
    let model = Model::new(&[("model.lua", &source.replace("STORAGE", events))]);
    assert_errors(&model.rebuild(), &[]);
    let computed = compiled(&model, "model.lua");
    let expected = json!([{"x":null,"n":1},{"x":"x","n":1}]);
    let mut reads = vec![json!({
        "name":"computed image","sql":computed["sql"],"parameters":computed["parameters"],
        "expected":expected
    })];
    let mut duplicates = vec![];
    for (name, storage) in [
        ("inferred", stored.to_owned()),
        (
            "explicit",
            stored.replace("table='GROUPS'", "table='GROUPS',key={'V'}"),
        ),
    ] {
        assert_errors(
            &model.save("model.lua", &source.replace("STORAGE", &storage)),
            &[],
        );
        let query = compiled(&model, "model.lua");
        reads.push(json!({
            "name":name,"sql":query["sql"],"parameters":query["parameters"],"expected":expected
        }));
        let checks = model.command(&["data-tests"]);
        assert!(
            checks.status.success(),
            "{}",
            String::from_utf8_lossy(&checks.stderr)
        );
        let catalog: Value = serde_json::from_slice(&checks.stdout).unwrap();
        let checks = catalog.as_array().unwrap();
        assert!(
            !checks.iter().any(|c| c["check"] == "fact_key"),
            "{catalog}"
        );
        let uniqueness = checks.iter().find(|c| c["check"] == "row_key").unwrap();
        duplicates.push(json!({
            "name":format!("{name} duplicate NULL group"),
            "sql":uniqueness["sql"],"parameters":[],
            "expected":[[null,2]]
        }));
    }
    let mut fixture = json!({"tables":[
        {"database":"main","name":"EVENTS","fields":[{"name":"K","kind":"number"},
         {"name":"V","kind":"string"}],"rows":[{"K":1,"V":null},{"K":2,"V":"x"}]},
        {"database":"main","name":"GROUPS","fields":[{"name":"V","kind":"string"},
         {"name":"N","kind":"number"}],"rows":[{"V":null,"N":1},{"V":"x","N":1}]}],
        "queries":reads});
    assert_eq!(sql_execution::check(&fixture, false), 3);
    fixture["tables"][1]["rows"]
        .as_array_mut()
        .unwrap()
        .push(json!({"V":null,"N":1}));
    fixture["queries"] = json!(duplicates);
    assert_eq!(sql_execution::check(&fixture, false), 2);
}

#[test]
fn an_injective_tuple_metric_can_be_stored_as_its_only_nullable_role() {
    let source = r#"
local n=tq.namespace('codes')
n.Item=tq.dimension()
local i=n.Item:with_namespace(n)
i:declare('code',tq.product{x=tq.String|nil},{inverse=true})
local t=n.Item:materialized_as{database='main',table='ITEMS'}
t.V=i.code.x
tq.namespace('warehouse').Items=t
i:require_storage()
local out=n.Item:with_namespace(tq.file_namespace('output'))
out.x=i.code.x
return out
"#;
    for lua in [
        source.to_owned(),
        source.replace("table='ITEMS'", "table='ITEMS',key={'V'}"),
    ] {
        let model = Model::new(&[("model.lua", &lua)]);
        assert_errors(&model.rebuild(), &[]);
        let query = compiled(&model, "model.lua");
        let fixture = json!({"tables":[{"database":"main","name":"ITEMS",
            "fields":[{"name":"V","kind":"string"}],"rows":[{"V":null},{"V":"x"}]}],
            "queries":[{"name":"single role of an injective key","sql":query["sql"],
                "parameters":query["parameters"],"expected":[{"x":null},{"x":"x"}]}]});
        assert_eq!(sql_execution::check(&fixture, false), 1);
    }
}

#[test]
fn cube_distinguishes_a_missing_axis_real_all_and_unit_from_the_total() {
    let source = r#"
local n=tq.namespace('levels')
n.Event=tq.dimension()
local e=n.Event:with_namespace(n)
e:declare('serial',tq.Integer,{inverse=true})
e:declare('label',tq.String|nil)
local t=tq.catalog{schema=n.Event,rows={{K=1},{K=2,V='all'},{K=3}}}
t.K=e.serial
t.V=e.label
tq.namespace('warehouse').Events=t
local axis=e.serial:eq(3):choose(tq.unit,e.label)
local key=tq.tuple{axis=axis,level='axis'}
local detail=key:image()
detail.n=e:count{by=key}
local grand=tq.tuple{axis=tq.unit,level=''}:image()
grand.n=e:count():at(tq.unit)
local rows=tq.one_of{detail,grand}
for _,name in ipairs{'axis','level','n'} do
  rows[name]=rows:case{{rows:is(detail),detail[name]},{rows:is(grand),grand[name]}}
end
rows.is_unit=rows.axis:is(tq.Unit)
return rows
"#;
    let model = Model::new(&[("model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let query = compiled(&model, "model.lua");
    let fixture = json!({"tables":[],"queries":[{
        "name":"nullable cube axis","sql":query["sql"],"parameters":query["parameters"],
        "expected":[
            {"axis":null,"level":"axis","is_unit":false,"n":1},
            {"axis":"all","level":"axis","is_unit":false,"n":1},
            {"axis":"all","level":"axis","is_unit":true,"n":1},
            {"axis":"all","level":"","is_unit":true,"n":3}
        ]
    }]});
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn a_nullable_parent_must_be_distinguishable_from_a_present_tuple_of_nulls() {
    let source = r#"
local n=tq.namespace('nested')
n.Event=tq.dimension()
local e=n.Event:with_namespace(n)
e:declare('value',tq.product{x=tq.String|nil,y=tq.Integer|nil}|nil)
local groups=tq.tuple{p=e.value}:image()
n:with_fields_in(n).Groups=groups
local g=n.Groups:with_namespace(n)
BODY
"#;
    let storage = r#"
local t=n.Groups:materialized_as{database='main',table='NESTED'}
t.X=g.p.x
t.Y=g.p.y
tq.namespace('warehouse').Groups=t
"#;
    let model = Model::new(&[("model.lua", &source.replace("BODY", storage))]);
    let rejected = model.rebuild();
    assert!(
        messages(&rejected["errors"]).any(|s| s.contains("не сохранены роли ключа p")),
        "{rejected}"
    );
    let inverse = r#"
local flattened=tq.tuple{x=g.p.x,y=g.p.y}
g.lookup=flattened:inverse(flattened)
"#;
    let rejected = model.save("model.lua", &source.replace("BODY", inverse));
    assert!(
        messages(&rejected["errors"]).any(|s| s.contains("not invertible")),
        "{rejected}"
    );
    let required = source.replace("x=tq.String|nil", "x=tq.String");
    for valid in [
        required.replace("BODY", storage),
        required.replace("BODY", inverse),
        source.replace("BODY", &storage.replace("t.X=g.p.x\nt.Y=g.p.y", "t.P=g.p")),
    ] {
        assert_errors(&model.save("model.lua", &valid), &[]);
    }
}
