//! A single partitioned field can require different inverses in its branches.
use super::*;
use typeql_core::statistics::PlanningOptions;

const MODEL: &str = r#"
local n = tq.use('sales')
n.User = tq.dimension{key=tq.Integer}
local u = n.User:with_namespace(n)
u:declare('stale', tq.Integer, {inverse=true})
u:declare('alternate', tq.Integer, {inverse=true})
u:declare('region', tq.Integer)

n.Deal = tq.dimension{key=tq.Integer}
local d = n.Deal:with_namespace(n)
d.identifier = d.id.key[1]
d:declare('paid', tq.Bool)
d:declare('buyer', n.User | nil)
local report = n.Deal:with_namespace(tq.namespace('report'))
report.identifier = d.id.key[1]
report.region = d.buyer.region
"#;

const PARTS: &str = r#"
local n = tq.use('sales')
local w = tq.namespace('warehouse')
local d = n.Deal
local function part(paid, name)
    local t = d:filter(d.paid:is(paid)):materialized_as{
        database='fixture', table=name, max_lag=tq.minutes(5)
    }
    t.ID = t.id.key[1]
    t.A_STALE = t.buyer.stale
    return t
end
local a = part(true, 'A')
a.BUYER_ID = a.buyer.id.key[1]
w.A = a
local b = part(false, 'B')
b.BUYER_ALT = b.buyer.alternate
w.B = b

local u = n.User:materialized_as{database='fixture', table='USERS', max_lag=tq.minutes(10)}
u.ID = u.id.key[1]
u.OTHER_ID = u.alternate
u.REGION = u.region
w.Users = u
local old = n.User:materialized_as{database='fixture', table='USER_KEYS', max_lag=tq.hours(2)}
old.ID = old.id.key[1]
old.STALE = old.stale
w.Keys = old
"#;

#[test]
fn requirement_needs_a_fresh_buyer_key_in_each_part() {
    let mut p = project(MODEL, PARTS);
    requirement(
        &mut p,
        "n.Deal:with_namespace(n:only{'identifier','buyer'}):require_storage{from={w.A,w.B}, max_lag=tq.minutes(15)}",
    );
    Reader::open(&mut p);

    // User.stale is injective, but its inverse needs USER_KEYS.
    for slot in ["a.BUYER_ID = a.buyer.id.key[1]", "b.BUYER_ALT = b.buyer.alternate"] {
        p.write("storage.lua", Some(&PARTS.replace(slot, "")));
        rejected(&mut p);
    }
}

#[test]
fn both_planners_decode_buyers_by_a_different_key_per_part() {
    // No require_storage in this model. Only install tables within the lag
    // limit. The number 10 denotes different users in the two branches.
    let mut p = project(MODEL, PARTS);
    let reader = Reader::open(&mut p);
    for cost in [false, true] {
        let request = reader.request("report", Some(15 * 60));
        let result = interrupt::with_engine_work(|| {
            if cost {
                reader.model.explorer_with_cost(
                    request,
                    PlanningOptions {
                        snapshot: Default::default(),
                        budget_ms: 5000,
                    },
                )
            } else {
                reader.model.explorer(request)
            }
        })
        .unwrap_or_else(|e| panic!("cost={cost}: {e:?}"));
        let ExplorerOutput::Compiled(plan) = result else {
            panic!("expected SQL")
        };
        assert_eq!(
            rows(
                &plan,
                "region",
                "CREATE TABLE fixture.USERS(ID INTEGER, OTHER_ID INTEGER, REGION INTEGER);
                 INSERT INTO fixture.USERS VALUES (10,20,7),(20,10,9);
                 CREATE TABLE fixture.A(ID INTEGER, A_STALE INTEGER, BUYER_ID INTEGER);
                 INSERT INTO fixture.A VALUES (1,101,10),(3,NULL,NULL);
                 CREATE TABLE fixture.B(ID INTEGER, A_STALE INTEGER, BUYER_ALT INTEGER);
                 INSERT INTO fixture.B VALUES (2,102,10),(4,NULL,NULL);"
            ),
            vec![(1, Some(7)), (2, Some(9)), (3, None), (4, None)],
            "cost={cost}: {}",
            plan.query.sql
        );
    }
}
