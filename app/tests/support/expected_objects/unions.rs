//! Overlapping sets of references: one fact once, by its full identity
//! (sql-generation.md §4.2). The expected rows are written by hand.
use super::*;

const MODEL: &str = r#"
local n=tq.namespace("m")
local db=tq.namespace("db")
tq.use(n)
tq.set_default_namespace(n)
local function stored(name,H,fields)
    local t=H:materialized_as{database="fixture",table=name}
    t.id=H.key.id.key[1]
    t.revision=H.revision
    t.V=H.version
    fields(t)
    db[name]=t
end
for _,name in ipairs{"Person","Company"} do
    local S=tq.history{id=tq.Integer,revision=tq.Integer}
    local v=S(1)
    v:declare("label",tq.String)
    n[name.."States"]=tq.one_of{v,S("deleted")}
    local H=n[name.."States"]
    n[name]=H:known()
    stored(name,H,function(t) t.LABEL=H.label end)
end
n.Live=n.PersonStates:current()
local S=tq.history{id=tq.Integer,revision=tq.Integer}
local v=S(1)
v:declare("buyer",n.Person|nil)
v:declare("seller",n.Person|nil)
v:declare("payer",n.Company|nil)
v:declare("status",tq.String|nil)
v:declare("qty",tq.Integer)
v:declare("price",tq.Number)
n.DealStates=tq.one_of{v,S("deleted")}
local H=n.DealStates
stored("Deal",H,function(t)
    t.BUYER=H.buyer.id.key[1]
    t.SELLER=H.seller.id.key[1]
    t.PAYER=H.payer.id.key[1]
    t.STATUS=H.status
    t.QTY=H.qty
    t.PRICE=H.price
end)
n.Deal=H:current()
"#;
const HEAD: &str = "local n=tq.namespace('m')\ntq.use(n)\nlocal D=n.Deal\n";
/// Without the profile metrics a result shows its own fields only.
const SHORT: &str = "local n=tq.namespace('m')\ntq.use(n,{hide={'label','version','latest'}})\nlocal D=n.Deal\n";

fn tables() -> Value {
    let state = [("id", "integer"), ("revision", "integer"), ("V", "integer")];
    let profile = [&state[..], &[("LABEL", "string")]].concat();
    let deal = [
        &state[..],
        &[
            ("BUYER", "integer"),
            ("SELLER", "integer"),
            ("PAYER", "integer"),
            ("STATUS", "string"),
            ("QTY", "integer"),
            ("PRICE", "number"),
        ],
    ]
    .concat();
    let deals = [
        (10, Some(1), Some(2), Some(1), None, 1, 1.0),
        (11, Some(2), Some(1), Some(2), Some("x"), 2, 2.5),
        (12, None, Some(1), None, None, 1, 7.0),
        (13, Some(3), None, Some(3), Some("x"), 3, 1.0),
        (14, Some(1), None, Some(1), None, 4, 4.0),
        (15, Some(1), Some(1), Some(1), None, 1, 2.0),
        (16, None, None, None, Some("x"), 1, 1.0),
    ]
    .map(|(id, buyer, seller, payer, status, qty, price)| {
        json!({"id":id,"revision":1,"V":1,"BUYER":buyer,"SELLER":seller,"PAYER":payer,
            "STATUS":status,"QTY":qty,"PRICE":price})
    });
    json!([
        table("Person", &profile, json!([
            {"id":1,"revision":1,"V":1,"LABEL":"anna"},
            {"id":5,"revision":1,"V":1,"LABEL":"dan"},
            {"id":5,"revision":2,"V":null}
        ])),
        table("Company", &profile, json!([{"id":1,"revision":1,"V":1,"LABEL":"acme"}])),
        table("Deal", &deal, json!(deals))
    ])
}

fn check<const N: usize>(cases: [(&str, Value); N]) {
    let sources = cases.each_ref().map(|(body, _)| format!("{SHORT}{body}\nreturn S\n"));
    let queries = plans(MODEL, sources.each_ref().map(String::as_str));
    for (query, (body, expected)) in queries.iter().zip(cases) {
        eprintln!("{body}");
        run(query, &tables(), expected);
    }
}

/// Both sides of the deal are sets of the same people. Deal 15 names one
/// person twice, and every measure still reads its own group once.
#[test]
fn a_union_of_overlapping_reference_images_has_every_object_once() {
    let measures = "S.who=S.id.key[1]\nS.bought=D.qty:sum{by=D.buyer}\nS.sold=D.qty:sum{by=D.seller}";
    let expected = json!([
        {"who":1,"bought":6,"sold":4},
        {"who":2,"bought":2,"sold":1},
        {"who":3,"bought":3,"sold":null}
    ]);
    check([
        (&format!("local S=D.buyer:image()|D.seller:image()\n{measures}"), expected.clone()),
        (&format!("local S=D.seller:image()|D.buyer:image()\n{measures}"), expected),
    ]);
}

/// The same number is another object in another family and is no object at
/// all as a plain number.
#[test]
fn equal_keys_of_different_carriers_are_different_objects() {
    let who = "S.person=S:case{{S:is(n.Person),n.Person.id.key[1]}}";
    check([
        (
            &format!("local S=D.buyer:image()|D.seller:image()|D.payer:image()\n{who}\n\
                S.company=S:case{{{{S:is(n.Company),n.Company.id.key[1]}}}}\n\
                S.bought=D.qty:sum{{by=D.buyer}}\nS.paid=D.qty:sum{{by=D.payer}}"),
            json!([
                {"person":1,"company":null,"bought":6,"paid":null},
                {"person":2,"company":null,"bought":2,"paid":null},
                {"person":3,"company":null,"bought":3,"paid":null},
                {"person":null,"company":1,"bought":null,"paid":6},
                {"person":null,"company":2,"bought":null,"paid":2},
                {"person":null,"company":3,"bought":null,"paid":3}
            ]),
        ),
        (
            &format!("local S=D.qty:image()|D.buyer:image()\n{who}\nS.n=D:count{{by=D.qty}}"),
            json!([
                {"person":1,"n":null},
                {"person":2,"n":null},
                {"person":3,"n":null},
                {"person":null,"n":4},
                {"person":null,"n":1},
                {"person":null,"n":1},
                {"person":null,"n":1}
            ]),
        ),
        // An integer is a number: 1 and 1.0 are one value.
        (
            "local S=D.qty:image()|D.price:image()\nS.who=S.id.key[1]",
            json!([{"who":1},{"who":2},{"who":2.5},{"who":3},{"who":4},{"who":7}]),
        ),
    ]);
}

/// A tuple with a missing component is a fact of both sets.
#[test]
fn overlapping_tuples_keep_their_missing_components() {
    let fields = "S.a=S[1].id.key[1]\nS.b=S[2]\nS.n=D:count{by=tq.tuple(D.buyer,D.status)}\n\
        S.m=D:count{by=tq.tuple(D.seller,D.status)}";
    let expected = json!([
        {"a":1,"b":null,"n":3,"m":2},
        {"a":2,"b":"x","n":1,"m":null},
        {"a":null,"b":null,"n":1,"m":1},
        {"a":3,"b":"x","n":1,"m":null},
        {"a":null,"b":"x","n":1,"m":2},
        {"a":2,"b":null,"n":null,"m":1},
        {"a":1,"b":"x","n":null,"m":1}
    ]);
    let (left, right) = ("tq.tuple(D.buyer,D.status):image()", "tq.tuple(D.seller,D.status):image()");
    check([
        (&format!("local S={left}|{right}\n{fields}"), expected.clone()),
        (&format!("local S={right}|{left}\n{fields}"), expected),
    ]);
}

/// The sets of one family overlap: known people, stored ones, live ones and
/// those a deal names.
#[test]
fn sets_of_one_history_and_images_of_links_overlap() {
    let ids = |ids: &[i64]| json!(ids.iter().map(|id| json!({"who":id})).collect::<Vec<_>>());
    let set = |set: &str| format!("local S={set}\nS.who=S.id.key[1]");
    check([
        (&set("D.buyer:image()|D.seller:image()|D.buyer:image()"), ids(&[1, 2, 3])),
        (&set("n.PersonStates.key:image()|D.buyer:image()"), ids(&[1, 2, 3, 5])),
        (&set("D.seller:image()|n.PersonStates.key:image()"), ids(&[1, 2, 5])),
        (&set("(n.Live|D.seller:image())"), ids(&[1, 2])),
        (&set("(n.Person|D.seller:image())"), ids(&[1, 2, 3, 5])),
    ]);
}

/// Two families with a unique address each, and deals that store one.
const ADDRESSES: &str = r#"
local n=tq.namespace("m")
local db=tq.namespace("db")
tq.use(n)
tq.set_default_namespace(n)
local function stored(name,H,fields)
    local t=H:materialized_as{database="fixture",table=name}
    t.id=H.key.id.key[1]
    t.revision=H.revision
    t.V=H.version
    fields(t)
    db[name]=t
end
for _,name in ipairs{"Person","Company"} do
    local S=tq.history{id=tq.Integer,revision=tq.Integer}
    local v,w=S(1),S(2)
    for _,b in ipairs{v,w} do b:declare("email",tq.String) end
    n[name.."States"]=tq.one_of{v,w,S("deleted")}
    local H=n[name.."States"]
    n[name]=H:current()
    n[name].mail=n[name].email
    n[name].mail:guarantee{inverse=true}
    stored(name,H,function(t) t.EMAIL=H.email end)
end
local S=tq.history{id=tq.Integer,revision=tq.Integer}
local v=S(1)
v:declare("address",tq.String|nil)
v:declare("kind",tq.String)
v:declare("qty",tq.Integer)
n.DealStates=tq.one_of{v,S("deleted")}
local H=n.DealStates
stored("Deal",H,function(t)
    t.ADDRESS=H.address
    t.KIND=H.kind
    t.QTY=H.qty
end)
n.Deal=H:current()
local D=n.Deal
D.person=n.Person.mail:inverse(D.address)
D.company=n.Company.mail:inverse(D.address)
D.party=D.kind:eq("p"):choose(D.person,D.company)
"#;

/// The same address in two families names two objects. An address without
/// an owner names none, and the deal stays with its own address.
#[test]
fn an_alternative_key_belongs_to_its_family_and_may_have_no_owner() {
    let state = [("id", "integer"), ("revision", "integer"), ("V", "integer")];
    let profile = [&state[..], &[("EMAIL", "string")]].concat();
    let deal = [&state[..], &[("ADDRESS", "string"), ("KIND", "string"), ("QTY", "integer")]].concat();
    let deals = [
        (10, Some("a@x"), "p", 1),
        (11, Some("a@x"), "c", 2),
        // The last state of its owner is a deletion.
        (12, Some("gone@x"), "p", 4),
        (13, Some("none@x"), "p", 8),
        (14, None, "p", 16),
        // Only the other family has this address.
        (15, Some("c@x"), "p", 32),
        (16, Some("c@x"), "c", 64),
        // The owner has changed the address.
        (17, Some("old@x"), "p", 128),
        (18, Some("new@x"), "p", 256),
    ]
    .map(|(id, address, kind, qty)| {
        json!({"id":id,"revision":1,"V":1,"ADDRESS":address,"KIND":kind,"QTY":qty})
    });
    let tables = json!([
        table("Person", &profile, json!([
            {"id":1,"revision":1,"V":1,"EMAIL":"a@x"},
            {"id":2,"revision":1,"V":2,"EMAIL":"b@x"},
            {"id":3,"revision":1,"V":1,"EMAIL":"gone@x"},
            {"id":3,"revision":2,"V":null},
            {"id":4,"revision":1,"V":1,"EMAIL":"old@x"},
            {"id":4,"revision":2,"V":2,"EMAIL":"new@x"}
        ])),
        table("Company", &profile, json!([
            {"id":1,"revision":1,"V":1,"EMAIL":"a@x"},
            {"id":9,"revision":1,"V":2,"EMAIL":"c@x"}
        ])),
        table("Deal", &deal, json!(deals))
    ]);
    let rows = |body: &str| {
        format!("{HEAD}local out=D:with_namespace(tq.file_namespace('q'))\nout.no=D.id.key[1]\n{body}\nreturn out\n")
    };
    let [found, party, groups, addresses, revenue] = plans(
        ADDRESSES,
        [
            &rows("out.person=D.person.id.key[1]\nout.mail=D.person.mail\nout.company=D.company.id.key[1]"),
            &rows("out.mail=D.party.mail\nout.version=D.party.version\nout.person=D.party:is(n.Person)"),
            &format!("{HEAD}local S=D.party:image()\nS.person=S:is(n.Person)\nS.qty=D.qty:sum{{by=D.party}}\nreturn S\n"),
            &format!("{HEAD}local S=D.person.mail:image{{'mail'}}\nS.qty=D.qty:sum{{by=D.person.mail}}\nreturn S\n"),
            &format!("{HEAD}local P=n.Person\nlocal out=P:with_namespace(tq.file_namespace('q'))\n\
                out.no=P.id.key[1]\nout.qty=D.qty:sum{{by=D.person}}\nreturn out\n"),
        ],
    );
    let none = Value::Null;
    run(&found, &tables, json!([
        {"no":10,"person":1,"mail":"a@x","company":1},
        {"no":11,"person":1,"mail":"a@x","company":1},
        {"no":12,"person":none,"mail":none,"company":none},
        {"no":13,"person":none,"mail":none,"company":none},
        {"no":14,"person":none,"mail":none,"company":none},
        {"no":15,"person":none,"mail":none,"company":9},
        {"no":16,"person":none,"mail":none,"company":9},
        {"no":17,"person":none,"mail":none,"company":none},
        {"no":18,"person":4,"mail":"new@x","company":none}
    ]));
    run(&addresses, &tables, json!([{"mail":"a@x","qty":3},{"mail":"new@x","qty":256}]));
    run(&revenue, &tables, json!([{"no":1,"qty":3},{"no":2,"qty":none},{"no":4,"qty":256}]));
    run(&groups, &tables, json!([
        {"person":true,"mail":"a@x","email":"a@x","version":1,"qty":1},
        {"person":false,"mail":"a@x","email":"a@x","version":1,"qty":2},
        {"person":false,"mail":"c@x","email":"c@x","version":2,"qty":64},
        {"person":true,"mail":"new@x","email":"new@x","version":2,"qty":256}
    ]));
    let absent = |no| json!({"no":no,"mail":none,"version":none,"person":false});
    run(&party, &tables, json!([
        {"no":10,"mail":"a@x","version":1,"person":true},
        {"no":11,"mail":"a@x","version":1,"person":false},
        absent(12), absent(13), absent(14), absent(15),
        {"no":16,"mail":"c@x","version":2,"person":false},
        absent(17),
        {"no":18,"mail":"new@x","version":2,"person":true}
    ]));
}
