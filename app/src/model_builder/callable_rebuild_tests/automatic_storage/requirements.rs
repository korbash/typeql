use super::*;

const DEALS: &str = r#"
local n = tq.namespace('sales')
n.User = tq.dimension{key=tq.Integer}
local u = n.User:with_namespace(n)
u:declare('uid', tq.Integer, {inverse=true})
n.Deal = tq.dimension{key=tq.Integer}
local d = n.Deal:with_namespace(n)
d:declare('a', tq.Integer, {inverse=true})
d:declare('b', tq.Integer, {inverse=true})
d:declare('buyer', n.User)
d:declare('period', tq.value(tq.String, 'old') | tq.value(tq.String, 'new'))
"#;

const FIRST_GROUP: &str = r#"
local n = tq.use('sales')
local w = tq.namespace('warehouse')
local d = n.Deal
local first = d:materialized_as{database='fixture', table='FIRST', max_lag=tq.minutes(1)}
first.A = d.a
first.BUYER_UID = d.buyer.uid
w.First = first
local second = d:materialized_as{database='fixture', table='SECOND', max_lag=tq.minutes(1)}
second.A = d.a
second.ID = d.id.key[1]
second.BUYER_UID = d.buyer.uid
w.Second = second
"#;

const USERS: &str = r#"
local n = tq.use('sales')
local w = tq.namespace('warehouse')
local u = n.User:materialized_as{database='fixture', table='USERS', max_lag=tq.minutes(2)}
u.ID = u.id.key[1]
w.Users = u
"#;

#[test]
fn an_unavailable_reference_in_a_larger_group_does_not_rule_out_a_smaller_group() {
    let source = format!(
        "{FIRST_GROUP}{}",
        r#"
local third = d:materialized_as{database='fixture', table='THIRD', max_lag=tq.minutes(2)}
third.B = d.b
third.ID = d.id.key[1]
third.BUYER_ID = d.buyer.id.key[1]
w.Third = third
"#
    );
    let mut p = project(DEALS, &source);
    p.write("users.lua", Some(USERS));
    let check = "n.Deal:with_namespace(n:only{'buyer'}):require_storage";
    requirement(
        &mut p,
        &format!("{check}()\n{check}{{max_lag=tq.minutes(2)}}"),
    );
    Reader::open(&mut p);

    requirement(&mut p, &format!("{check}{{from={{w.First,w.Second}}}}"));
    rejected(&mut p);
    requirement(&mut p, &format!("{check}{{max_lag=tq.minutes(2)}}"));
    Reader::open(&mut p);

    // Keep the requirement unchanged while the only usable lookup becomes
    // stale, then repair it. The other inverse finds the user, but the
    // reference is given by the user's local key, so both are stored.
    p.write(
        "users.lua",
        Some(&USERS.replace("minutes(2)", "minutes(3)")),
    );
    rejected(&mut p);
    p.write(
        "users.lua",
        Some(&USERS.replace("u.ID = u.id.key[1]", "u.UID = u.uid")),
    );
    rejected(&mut p);
    p.write(
        "users.lua",
        Some(&USERS.replace("u.ID = u.id.key[1]", "u.ID = u.id.key[1]\nu.UID = u.uid")),
    );
    Reader::open(&mut p);
    // The group rejected above is usable now as well.
    requirement(&mut p, &format!("{check}{{from={{w.First,w.Second}}}}"));
    Reader::open(&mut p);
    requirement(&mut p, &format!("{check}{{max_lag=tq.minutes(2)}}"));
    p.write("users.lua", Some(USERS));
    Reader::open(&mut p);
}

#[test]
fn a_partition_can_prove_the_requirement_when_full_tables_lack_an_inverse() {
    let source = format!(
        "{FIRST_GROUP}{}",
        r#"
local old = d:filter(d.period:eq('old')):materialized_as{database='fixture', table='OLD'}
old.B = d.b
old.ID = d.id.key[1]
old.BUYER_ID = d.buyer.id.key[1]
w.Old = old
local recent = d:filter(d.period:eq('new')):materialized_as{database='fixture', table='RECENT'}
recent.B = d.b
recent.ID = d.id.key[1]
recent.BUYER_ID = d.buyer.id.key[1]
w.Recent = recent
"#
    );
    let mut p = project(DEALS, &source);
    p.write("users.lua", Some(USERS));
    requirement(
        &mut p,
        "n.Deal:with_namespace(n:only{'buyer'}):require_storage()",
    );
    Reader::open(&mut p);
    p.write(
        "storage.lua",
        Some(&source.replace("w.Recent = recent", "")),
    );
    rejected(&mut p);
}
