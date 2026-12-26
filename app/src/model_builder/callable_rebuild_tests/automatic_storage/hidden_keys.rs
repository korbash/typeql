use super::{build, project, rejected, requirement};

#[test]
fn restricted_image_view_can_prove_the_whole_composite_key() {
    let schema = r#"
local n = tq.use('sales')
local base = tq.use('events')
base.Deal = tq.dimension{key=tq.Integer}
local d = base.Deal:with_namespace(base)
d:declare('city', tq.String)
d:declare('day', tq.Date)
d:declare('amount', tq.Integer)
local key = tq.tuple{city=d.city, day=d.day}
local days = key:image()
days.total = d.amount:sum{by=key}
n:with_fields_in(n).Days = days
"#;
    let storage = r#"
local n = tq.use('sales')
local w = tq.namespace('warehouse')
local t = n.Days:materialized_as{database='fixture', table='DAILY'}
t.CITY = t.city
t.DAY = t.day
t.TOTAL = t.total
w.Daily = t
"#;
    let mut p = project(schema, storage);
    for check in [
        "n.Days:with_namespace(n:only{'total'}):require_storage()",
        "n.Days:with_namespace(n:only{'city','total'}):require_storage{from={w.Daily}}",
    ] {
        requirement(&mut p, check);
        let diagnostics = build(&mut p).checked_diagnostics(None).unwrap();
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    // A trusted physical row key does not supply the missing logical role.
    let incomplete = storage
        .replace("table='DAILY'", "table='DAILY', key={'CITY'}")
        .replace("t.DAY = t.day", "");
    p.write("storage.lua", Some(&incomplete));
    rejected(&mut p);
    p.write("storage.lua", Some(storage));
    let diagnostics = build(&mut p).checked_diagnostics(None).unwrap();
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}

#[test]
fn qualified_scalar_image_serves_a_measure_without_importing_its_projection() {
    use super::{rows, Reader};

    let schema = r#"
local n = tq.use('sales')
n.Deal = tq.dimension{key=tq.Integer}
local d = n.Deal:with_namespace(n)
d:declare('city', tq.Integer)
d:declare('amount', tq.Integer)
local key = d.city
local cities = key:image{'code'}
cities.total = d.amount:sum{by=key}
n:with_fields_in(tq.namespace('metrics')).Cities = cities
local report = n.Deal:with_namespace(tq.namespace('report'))
report.identifier = d.id.key[1]
report.total = d.amount:sum{by=key}:at(key)
"#;
    let storage = r#"
local n = tq.use('sales')
local w = tq.namespace('warehouse')
local base = n.Deal:materialized_as{database='fixture', table='DEALS'}
base.ID = base.id.key[1]
base.CITY = base.city
w.Deals = base
local view = n.Cities:with_namespace(tq.namespace('metrics'))
local t = n.Cities:materialized_as{database='fixture', table='TOTALS'}
t.CODE = view.code
t.TOTAL = view.total
w.Totals = t
"#;
    let mut p = project(schema, storage);
    // No requirement authorizes this read. There is no AMOUNT column
    // from which the planner could compute the requested aggregate.
    let reader = Reader::open(&mut p);
    let query = reader.compile("report", None).unwrap();
    assert_eq!(
        rows(
            &query,
            "total",
            "CREATE TABLE fixture.DEALS(ID INTEGER, CITY INTEGER);
             INSERT INTO fixture.DEALS VALUES (1,10),(2,10),(3,20);
             CREATE TABLE fixture.TOTALS(CODE INTEGER, TOTAL INTEGER);
             INSERT INTO fixture.TOTALS VALUES (10,12),(20,9);",
        ),
        vec![(1, Some(12)), (2, Some(12)), (3, Some(9))]
    );
    requirement(
        &mut p,
        "n.Cities:with_namespace(tq.namespace('metrics'):only{'total'}):require_storage{from={w.Totals}}",
    );
    let diagnostics = build(&mut p).checked_diagnostics(None).unwrap();
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
}
