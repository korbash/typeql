//! A metric of a union read through a reference is about the referenced
//! object, never about the row that holds the reference. The keys of deals,
//! people and companies are chosen to differ or to coincide on purpose.
use super::*;

const STORED: &str = r#"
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
local function profiles(name)
    local S=tq.history{id=tq.Integer,revision=tq.Integer}
    local v=S(1)
    v:declare("label",tq.String)
    n[name.."States"]=tq.one_of{v,S("deleted")}
    local H=n[name.."States"]
    n[name]=H:known()
    stored(name,H,function(t) t.LABEL=H.label end)
end
"#;

/// One stored number and the family of the referenced object.
const PARTIES: &str = r#"
profiles("Person")
profiles("Company")
n.Party=tq.one_of{n.Person,n.Company}
local c=n.Party
c.number=c:case{{c:is(n.Person),n.Person.id.key[1]},{c:is(n.Company),n.Company.id.key[1]}}
local S=tq.history{id=tq.Integer,revision=tq.Integer}
local v=S(1)
v:declare("party",n.Party|nil)
v:declare("qty",tq.Integer)
n.DealStates=tq.one_of{v,S("deleted")}
local H=n.DealStates
stored("Deal",H,function(t)
    t.P=H.party.number
    t.FAMILY=H.party:is(n.Person)
    t.QTY=H.qty
end)
n.Deal=H:current()
"#;

/// A deal may refer to another deal. `Party` holds every known deal, `Live`
/// only the current ones: the very set whose rows are read.
const CHAIN: &str = r#"
profiles("Company")
local S=tq.history{id=tq.Integer,revision=tq.Integer}
local v=S(1)
v:declare("up",n.Known|nil)
v:declare("org",n.Company|nil)
v:declare("qty",tq.Integer)
n.DealStates=tq.one_of{v,S("deleted")}
local H=n.DealStates
n.Known=H:known()
stored("Deal",H,function(t)
    t.UP=H.up.id.key[1]
    t.ORG=H.org.id.key[1]
    t.QTY=H.qty
end)
n.Deal=H:current()
local D=n.Deal
D.party=D.up:is_not():choose(D.up,D.org)
n.Party=tq.one_of{n.Known,n.Company}
local c=n.Party
c.number=c:case{{c:is(n.Known),n.Known.id.key[1]},{c:is(n.Company),n.Company.id.key[1]}}
c.states=c:case{{c:is(n.Known),n.Known.latest.revision},{c:is(n.Company),n.Company.latest.revision*100}}
c.quantity=c:case{{c:is(D),D.qty},{c:is(n.Company),n.Company.id.key[1]*1000}}
c.deal=c:case{{c:is(D),D.id.key[1]}}
c.next=c:case{{c:is(D),D.up.id.key[1]}}
n.Big=D:filter(D.qty:gt(5))
c.big=c:case{{c:is(n.Big),n.Big.qty}}
c.two=c:case{{c:is(D),D.party.number}}
D.sum=D.qty+D.id.key[1]
c.total=c:case{{c:is(D),D.sum}}
n.Live=tq.one_of{D,n.Company}
local l=n.Live
l.live_quantity=l:case{{l:is(D),D.qty},{l:is(n.Company),n.Company.id.key[1]*1000}}
l.live_deal=l:case{{l:is(D),D.id.key[1]}}
D.link=D.id.key[1]:inverse(D.up.id.key[1])
D.found=D.up:is_not():choose(D.link,D.org)
"#;

const STATE: [(&str, &str); 3] = [("id", "integer"), ("revision", "integer"), ("V", "integer")];

fn profiles(name: &str, rows: Value) -> Value {
    table(name, &[&STATE[..], &[("LABEL", "string")]].concat(), rows)
}

fn check<const N: usize>(model: &str, hidden: &str, tables: Value, cases: [(&str, Value); N]) {
    let head = format!(
        "local n=tq.namespace('m')\ntq.use(n,{{hide={{'version','latest',{hidden}}}}})\nlocal D=n.Deal\n"
    );
    headed(model, &head, tables, cases)
}

/// Without imported metrics a result shows its own fields only.
fn unnamed<const N: usize>(model: &str, tables: Value, cases: [(&str, Value); N]) {
    headed(model, "local n=tq.namespace('m')\nlocal D=n.Deal:with_namespace(n)\n", tables, cases)
}

fn headed<const N: usize>(model: &str, head: &str, tables: Value, cases: [(&str, Value); N]) {
    let sources = cases.each_ref().map(|(body, _)| format!("{head}{body}\n"));
    let queries = plans(&format!("{STORED}{model}"), sources.each_ref().map(String::as_str));
    for (query, (body, expected)) in queries.iter().zip(cases) {
        eprintln!("{body}");
        run(query, &tables, expected);
    }
}

fn parties() -> Value {
    let deals = [
        (10, Some(1), Some(true), 1),
        (11, Some(1), Some(false), 2),
        (12, Some(5), Some(true), 4),
        (13, Some(5), Some(false), 8),
        (14, None, None, 16),
        // Named by the deal alone.
        (15, Some(8), Some(true), 32),
        (16, Some(9), Some(false), 64),
        (17, Some(1), Some(true), 128),
    ]
    .map(|(id, party, person, qty)| {
        json!({"id":id,"revision":1,"V":1,"P":party,"FAMILY":person,"QTY":qty})
    });
    json!([
        profiles("Person", json!([
            {"id":1,"revision":1,"V":1,"LABEL":"anna"},
            {"id":5,"revision":1,"V":1,"LABEL":"dan"},
            {"id":5,"revision":2,"V":null}
        ])),
        profiles("Company", json!([
            {"id":1,"revision":7,"V":1,"LABEL":"acme"},
            {"id":5,"revision":4,"V":1,"LABEL":"five"}
        ])),
        table(
            "Deal",
            &[&STATE[..], &[("P", "integer"), ("FAMILY", "boolean"), ("QTY", "integer")]].concat(),
            json!(deals)
        )
    ])
}

const OWN: &str = "local out=D:with_namespace(tq.file_namespace('q'))\nout.no=D.id.key[1]\n";

#[test]
fn a_number_of_a_referenced_union_member_is_not_the_number_of_the_deal() {
    check(PARTIES, "'label'", parties(), [
        (
            &format!("{OWN}out.num=D.party.number\nreturn out"),
            json!([
                {"no":10,"num":1}, {"no":11,"num":1}, {"no":12,"num":5}, {"no":13,"num":5},
                {"no":14,"num":null}, {"no":15,"num":8}, {"no":16,"num":9}, {"no":17,"num":1}
            ]),
        ),
        (
            "local S=D.party.number:image{'num'}\nS.qty=D.qty:sum{by=D.party.number}\nreturn S",
            json!([
                {"num":1,"qty":131}, {"num":5,"qty":12}, {"num":8,"qty":32}, {"num":9,"qty":64}
            ]),
        ),
    ]);
}

/// The same formula as a published metric and as a field of a local image.
#[test]
fn a_local_case_over_an_image_of_references_reads_the_member() {
    let local = "S.num=S:case{{S:is(n.Person),n.Person.id.key[1]},{S:is(n.Company),n.Company.id.key[1]}}\n";
    let rows = |name: &str| {
        json!([
            {name:1,"person":true,"qty":129}, {name:1,"person":false,"qty":2},
            {name:5,"person":true,"qty":4}, {name:5,"person":false,"qty":8},
            {name:8,"person":true,"qty":32}, {name:9,"person":false,"qty":64}
        ])
    };
    let source = |field: &str| {
        format!(
            "local S=D.party:image()\nS.person=S:is(n.Person)\nS.qty=D.qty:sum{{by=D.party}}\n{field}return S"
        )
    };
    check(PARTIES, "'label','number'", parties(), [(&source(local), rows("num"))]);
    // The visible metric is a column by itself.
    check(PARTIES, "'label'", parties(), [(&source(""), rows("number"))]);
    unnamed(PARTIES, parties(), [(
        "local S=D.party:image()\nS.ten=S:case{{S:is(n.Person),n.Person.id.key[1]*10}}\n\
         S.last=S:case{{S:is(n.Person),n.Person:with_namespace(n).latest:with_namespace(n).revision}}\nreturn S",
        json!([
            {"ten":10,"last":1}, {"ten":50,"last":2}, {"ten":80,"last":null},
            {"ten":null,"last":null}, {"ten":null,"last":null}, {"ten":null,"last":null}
        ]),
    )]);
    // A deal among the named objects has its own fields.
    unnamed(CHAIN, chain(), [(
        "local S=D.party:image()\n\
         S.num=S:case{{S:is(n.Known),n.Known.id.key[1]},{S:is(n.Company),n.Company.id.key[1]}}\n\
         S.amount=S:case{{S:is(n.Deal),D.qty}}\nS.sold=D.qty:sum{by=D.party}\nreturn S",
        json!([
            {"num":11,"amount":8,"sold":4}, {"num":10,"amount":4,"sold":8},
            {"num":77,"amount":null,"sold":32}, {"num":10,"amount":null,"sold":1}
        ]),
    )]);
}

fn chain() -> Value {
    // Deals 10 and 11 name each other, 12 names a company with the number of
    // a deal, 14 a deal nobody has delivered.
    let deals = [
        (10, Some(11), None, 4),
        (11, Some(10), None, 8),
        (12, None, Some(10), 1),
        (13, None, None, 16),
        (14, Some(77), None, 32),
    ]
    .map(|(id, up, org, qty)| json!({"id":id,"revision":1,"V":1,"UP":up,"ORG":org,"QTY":qty}));
    json!([
        profiles("Company", json!([{"id":10,"revision":1,"V":1,"LABEL":"acme"}])),
        table(
            "Deal",
            &[&STATE[..], &[("UP", "integer"), ("ORG", "integer"), ("QTY", "integer")]].concat(),
            json!(deals)
        )
    ])
}

#[test]
fn a_deal_that_refers_to_a_deal_reads_the_other_one() {
    let rows = |name: &str, values: [Option<i64>; 5]| {
        Value::Array((10..15).zip(values).map(|(no, value)| json!({"no":no, name:value})).collect())
    };
    let read = |formula: &str| format!("{OWN}out.v={formula}\nreturn out");
    let v = |values| rows("v", values);
    check(CHAIN, "'label'", chain(), [
        (&read("D.party.number"), v([Some(11), Some(10), Some(10), None, Some(77)])),
        (&read("D.party.states"), v([Some(1), Some(1), Some(100), None, None])),
        // The branch is the very set whose rows hold the reference.
        (&read("D.party.quantity"), v([Some(8), Some(4), Some(10000), None, None])),
        (&read("D.party.deal"), v([Some(11), Some(10), None, None, None])),
        (&read("D.party.next"), v([Some(10), Some(11), None, None, None])),
        // A filter is checked on the named deal as well.
        (&read("D.party.big"), v([Some(8), None, None, None, None])),
        (&read("D.party.two"), v([Some(10), Some(11), None, None, None])),
        (&read("D.party.total"), v([Some(19), Some(14), None, None, None])),
        (&read("D.found.live_quantity"), v([Some(8), Some(4), Some(10000), None, None])),
        (&read("D.found.live_deal"), v([Some(11), Some(10), None, None, None])),
        (
            "local S=D.party.number:image{'num'}\nS.total=D.qty:sum{by=D.party.number}\nreturn S",
            json!([{"num":10,"total":9}, {"num":11,"total":4}, {"num":77,"total":32}]),
        ),
        (
            "local S=D.party.quantity:image{'v'}\nS.total=D.qty:sum{by=D.party.quantity}\nreturn S",
            json!([{"v":8,"total":4}, {"v":4,"total":8}, {"v":10000,"total":1}]),
        ),
    ]);
}
