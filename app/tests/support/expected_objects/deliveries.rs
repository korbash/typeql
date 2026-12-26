//! Six deliveries of one deal (theory §5.4). The rows of the accepted
//! history are typed, so the test does not depend on an input format.
use super::*;

const DEALS: &str = r#"
local history=tq.namespace("history")
local db=tq.namespace("db")
tq.set_default_namespace(history)
tq.use(history)
local U=tq.history{id=tq.Integer,revision=tq.Integer}
history.Users=tq.one_of{U(1),U("deleted")}
local users=history.Users:materialized_as{database="fixture",table="USERS"}
users.id=history.Users.key.id.key[1]
users.revision=history.Users.revision
users.V=history.Users.version
db.USERS=users
local User=history.Users:known()
history.User=User
local S=tq.history{id=tq.Integer,revision=tq.Integer}
local V1,V2,Bad=S(1),S(2),S("error")
V1:declare("buyer",User)
V1:declare("amount",tq.Number)
V2:declare("buyer",User)
V2:declare("amount",tq.Number)
V2:declare("discount",tq.Number)
Bad:declare("buyer",User)
Bad:declare("amount",tq.Number | nil)
Bad:declare("cause",tq.String)
history.Deals=tq.one_of{V1,V2,Bad,S("deleted")}
local H=history.Deals
local t=H:materialized_as{database="fixture",table="DEALS"}
t.id=H.key.id.key[1]
t.revision=H.revision
t.V=H.version
t.BUYER=H.buyer.id.key[1]
t.AMOUNT=H.amount
t.DISCOUNT=H.discount
t.CAUSE=H.cause
db.DEALS=t
history.Deal=H:current()
"#;
const CURRENT: &str = r#"
local n=tq.namespace("history")
local row=n.Deal:with_namespace(n)
local out=n.Deal:with_namespace(tq.file_namespace("result"))
out.no=row.id.key[1]
out.version=row.version
out.buyer=row.buyer.id.key[1]
out.amount=row.amount
out.discount=row.discount
return out
"#;
const STATES: &str = r#"
local n=tq.namespace("history")
local row=n.Deals:with_namespace(n)
local out=n.Deals:with_namespace(tq.file_namespace("result"))
out.revision=row.revision
out.version=row.version
out.cause=row.cause
return out
"#;
const KNOWN: &str = r#"
local n=tq.namespace("history")
local out=n.User:with_namespace(tq.file_namespace("result"))
out.who=n.User.id.key[1]
return out
"#;

/// An error is the last state and hides the object. A late state changes
/// neither the last one nor `current()`, but its buyer becomes known.
#[test]
fn errors_deletions_and_late_states_follow_the_last_revision() {
    let [current, states, known] = plans(DEALS, [CURRENT, STATES, KNOWN]);
    // Revision, version, buyer, amount, discount, cause; then `current()`
    // as version, buyer, amount and discount, and the known buyers.
    let deliveries = [
        (json!([1, 1, 17, 100, null, null]), json!([1, 17, 100, null]), vec![17]),
        (json!([3, 2, 23, 170, 10, null]), json!([2, 23, 170, 10]), vec![17, 23]),
        (json!([2, 1, 31, 120, null, null]), json!([2, 23, 170, 10]), vec![17, 23, 31]),
        (json!([4, -2, 23, null, null, "amount"]), Value::Null, vec![17, 23, 31]),
        (json!([5, null, null, null, null, null]), Value::Null, vec![17, 23, 31]),
        (json!([6, 1, 17, 200, null, null]), json!([1, 17, 200, null]), vec![17, 23, 31]),
    ];
    let mut rows = Vec::new();
    for (row, live, buyers) in deliveries {
        rows.push(json!({"id":42,"revision":row[0],"V":row[1],"BUYER":row[2],"AMOUNT":row[3],
            "DISCOUNT":row[4],"CAUSE":row[5]}));
        let tables = json!([
            table("USERS", &[("id", "integer"), ("revision", "integer"), ("V", "integer")], json!([])),
            table(
                "DEALS",
                &[
                    ("id", "integer"),
                    ("revision", "integer"),
                    ("V", "integer"),
                    ("BUYER", "integer"),
                    ("AMOUNT", "number"),
                    ("DISCOUNT", "number"),
                    ("CAUSE", "string")
                ],
                json!(rows)
            )
        ]);
        let expected = match live {
            Value::Null => json!([]),
            live => json!([{"no":42,"version":live[0],"buyer":live[1],"amount":live[2],"discount":live[3]}]),
        };
        run(&current, &tables, expected);
        let past = rows
            .iter()
            .map(|row| json!({"revision":row["revision"],"version":row["V"],"cause":row["CAUSE"]}))
            .collect::<Vec<_>>();
        run(&states, &tables, json!(past));
        let buyers = buyers.into_iter().map(|who| json!({"who":who})).collect::<Vec<_>>();
        run(&known, &tables, json!(buyers));
    }
}

/// A field declared only on the error branch is not a field of the live
/// objects, and an error branch does not replace a live one.
#[test]
fn an_error_branch_adds_nothing_to_current_and_needs_a_live_branch() {
    let model = Model::new(&[("model.lua", DEALS)]);
    assert_errors(&model.rebuild(), &[]);
    let read = "local n=tq.use('history')\nlocal out=n.Deal:with_namespace(tq.file_namespace())\nout.cause=n.Deal.cause\nreturn out\n";
    let saved = model.save("report.lua", read);
    assert!(!saved["errors"].as_array().unwrap().is_empty(), "{saved}");
    let only = "local n=tq.namespace('only')\nlocal S=tq.history{id=tq.Integer,revision=tq.Integer}\nn.States=tq.one_of{S('error'),S('deleted')}\n";
    let saved = model.save("report.lua", only);
    assert!(saved["errors"].to_string().contains("live branches"), "{saved}");
}
