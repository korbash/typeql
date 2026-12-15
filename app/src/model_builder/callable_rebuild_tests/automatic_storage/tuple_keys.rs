//! Complete typed keys from filtered roles or independent reference lookups.
use super::*;
use typeql_core::statistics::PlanningOptions;

#[test]
fn sliced_history_recovers_every_fixed_component_before_joining_the_revision() {
    const SOURCE: &str = r#"
local n = tq.namespace("sales")
local w = tq.namespace("warehouse")
tq.use(n)
tq.set_default_namespace(n)
local S = tq.history{
    id=tq.product{tenant=tq.Integer,zone=tq.Integer,num=tq.Integer},
    revision=tq.Integer,
}
n.States = tq.one_of{S(1), S("deleted")}
local H = n.States
n.Deal = H:filter(H.id.zone:eq(8)):filter(H.id.tenant:eq(7))
local t = n.Deal:materialized_as{
    database="fixture",table="PART",refresh={mode="incremental"},
}
t.NUM = H.id.num
t.REV = H.revision
w.Selected = t
n.Deal:with_namespace(n:only{"id","revision"}):require_storage{from={w.Selected}}
"#;
    let mut p = Project::new();
    let mut check = |source: &str, columns: Value| {
        p.write("schema.lua", Some(source));
        let model = build(&mut p);
        let errors = model.checked_diagnostics(None).unwrap();
        assert!(errors.is_empty(), "{errors:?}");
        let tables = json!(model.schema().unwrap());
        assert_eq!(tables[0]["row_key"]["columns"], columns);
    };
    check(SOURCE, json!(["NUM", "REV"]));
    let constant_id = SOURCE
        .replace("tenant:eq(7))", "tenant:eq(7)):filter(H.id.num:eq(42))")
        .replace("t.NUM = H.id.num", "");
    check(&constant_id, json!(["REV"]));
    p.write(
        "schema.lua",
        Some(&SOURCE.replace("zone:eq(8)", "zone:lte(8)")),
    );
    let errors = build(&mut p).checked_diagnostics(None).unwrap();
    assert!(errors.iter().any(|e| e.to_string().contains("schema.lua")));
}

// Both roles target the same nominal set. Only the mixed choice B1 + A2
// can recover the pair under the lag bound.
const MODEL: &str = r#"
local n = tq.use('sales')
n.User = tq.dimension()
local u = n.User:with_namespace(n)
u:declare('id', tq.Integer, {inverse=true})
u:declare('alternate', tq.Integer, {inverse=true})
u:declare('region', tq.Integer)

n.Deal = tq.dimension()
local d = n.Deal:with_namespace(n)
d:declare('id', tq.Integer, {inverse=true})
d:declare('code', tq.product(n.User, n.User))
local report = n.Deal:with_namespace(tq.namespace('report'))
report.id = d.id
report.first_region = d.code[1].region
report.second_region = d.code[2].region
"#;

const TABLES: &str = r#"
local n = tq.use('sales')
local w = tq.namespace('warehouse')
local d = n.Deal:materialized_as{database='fixture', table='DEALS', max_lag=tq.minutes(5)}
d.ID = d.id
d.A1 = d.code[1].alternate
d.B1 = d.code[1].id
d.A2 = d.code[2].id
d.B2 = d.code[2].alternate
w.Deals = d

local u = n.User:materialized_as{database='fixture', table='USERS', max_lag=tq.minutes(10)}
u.ID = u.id
u.REGION = u.region
w.Users = u
local old = n.User:materialized_as{database='fixture', table='USER_KEYS', max_lag=tq.hours(2)}
old.ID = old.id
old.ALT_ID = old.alternate
w.Keys = old
"#;

#[test]
fn requirement_needs_a_fresh_key_for_each_tuple_role() {
    let mut p = project(MODEL, TABLES);
    requirement(
        &mut p,
        "n.Deal:with_namespace(n:only{'id','code'}):require_storage{from={w.Deals}, max_lag=tq.minutes(15)}",
    );
    Reader::open(&mut p);
    for slot in ["d.B1 = d.code[1].id", "d.A2 = d.code[2].id"] {
        p.write("storage.lua", Some(&TABLES.replace(slot, "")));
        rejected(&mut p);
    }
}

#[test]
fn both_planners_resolve_tuple_roles_independently() {
    // No requirement in this model. Alternate IDs coincide with the other
    // user's ID, so a join on the wrong role or key changes the result.
    let mut p = project(MODEL, TABLES);
    let reader = Reader::open(&mut p);
    let lag = Some(15 * 60);
    let check = |plan: &CompiledProjection| {
        let setup = "CREATE TABLE fixture.USERS(ID INTEGER, REGION INTEGER);
                     INSERT INTO fixture.USERS VALUES (10,7),(20,9);
                     CREATE TABLE fixture.DEALS(ID INTEGER, A1 INTEGER, B1 INTEGER, A2 INTEGER, B2 INTEGER);
                     INSERT INTO fixture.DEALS VALUES (1,20,10,20,10),(2,10,20,10,20),(3,20,10,10,20);";
        assert_eq!(
            rows(plan, "first_region", setup),
            vec![(1, Some(7)), (2, Some(9)), (3, Some(7))]
        );
        assert_eq!(
            rows(plan, "second_region", setup),
            vec![(1, Some(9)), (2, Some(7)), (3, Some(7))]
        );
    };
    check(&reader.compile("report", lag).unwrap());
    let request = reader.request("report", lag);
    let options = PlanningOptions {
        snapshot: Default::default(),
        budget_ms: 5000,
    };
    let ExplorerOutput::Compiled(plan) =
        interrupt::with_engine_work(|| reader.model.explorer_with_cost(request, options)).unwrap()
    else {
        panic!("expected SQL")
    };
    check(&plan);
}
