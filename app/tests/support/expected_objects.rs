//! Primary evidence and the last actual state on the same saved graph.
use super::*;

#[path = "expected_objects/deliveries.rs"]
mod deliveries;
#[path = "expected_objects/unions.rs"]
mod unions;
#[path = "expected_objects/branches.rs"]
mod branches;
#[path = "expected_objects/references.rs"]
mod references;
#[path = "expected_objects/first.rs"]
mod first;

const MODEL: &str = r#"
local n=tq.namespace("ledger")
local db=tq.namespace("wh")
tq.use(n)
tq.set_default_namespace(n)
local Actor=tq.history{id=tq.String,revision=tq.Integer}
local a1,a2=Actor(1),Actor(2)
for _,a in ipairs{a1,a2} do
  a:declare("title",tq.String)
  a:declare("problem",tq.Bool)
end
n.Actors=tq.one_of{a1,a2,Actor("deleted")}
local H=n.Actors
local actors=H:materialized_as{database="fixture",table="ACTORS"}
actors.id=H.key.id.key[1]
actors.revision=H.revision
actors.V=H.version
actors.TITLE=H.title
actors.BAD=H.problem
db.Actors=actors
n.Person=H:known()
local P=n.Person
P.status=P:case{{P.latest:is(),0},{P.latest.version:is(),-1},{P.latest.problem,-2},default=P.latest.version}
P.label=P:case{{P.status:gt(0),P.latest.title}}
n.Waiting=P:filter(P.latest:is())
local Receipt=tq.history{id=tq.Integer,revision=tq.Integer}
local r=Receipt(1)
r:declare("who",P|nil)
n.Receipts=tq.one_of{r,Receipt("deleted")}
local R=n.Receipts
local events=R:materialized_as{database="fixture",table="RECEIPTS"}
events.id=R.key.id.key[1]
events.revision=R.revision
events.V=R.version
events.WHO=R.who.id.key[1]
db.Receipts=events
n.Receipt=R:current()
"#;
const REFS: &str = r#"
local n=tq.namespace("ledger")
local row=n.Receipt:with_namespace(n)
local out=n.Receipt:with_namespace(tq.file_namespace("result"))
local who=row.who:with_namespace(n)
out.no=row.id.key[1]
out.who=who.id.key[1]
out.status=who.status
out.state=who.latest:with_namespace(n).revision
out.title=who.label
return out
"#;
const KEYS: &str = r#"
local n=tq.namespace("ledger")
local row=n.Person:with_namespace(n)
local out=n.Person:with_namespace(tq.file_namespace("result"))
out.who=row.id.key[1]
out.status=row.status
out.state=row.latest:with_namespace(n).revision
out.title=row.label
return out
"#;
const WAITING: &str = r#"
local n=tq.namespace("ledger")
local row=n.Waiting:with_namespace(n)
local out=n.Waiting:with_namespace(tq.file_namespace("result"))
out.who=row.id.key[1]
return out
"#;
const ID: &str = r#"
local n=tq.namespace("ledger")
local row=n.Receipt:with_namespace(n)
local out=n.Receipt:with_namespace(tq.file_namespace("result"))
local who=row.who:with_namespace(n)
out.no=row.id.key[1]
out.who=who.id.key[1]
return out
"#;
const GROUP: &str = r#"
local n=tq.namespace("ledger")
tq.use(n)
local R=n.Receipt
local q=tq.file_namespace("result")
local out=n.Person:with_namespace(q)
out.who=n.Person.id.key[1]
out.total=R:count{by=R.who}
return out
"#;

fn sql(source: &str, display: &str) -> String {
    let [query] = plans(source, [display]);
    query
}

fn plans<const N: usize>(source: &str, displays: [&str; N]) -> [String; N] {
    let names: [String; N] = std::array::from_fn(|i| format!("query{i}.lua"));
    let mut files = vec![("model.lua", source)];
    files.extend(names.iter().map(String::as_str).zip(displays));
    let model = Model::new(&files);
    assert_errors(&model.rebuild(), &[]);
    names.map(|name| {
        let output = model.command(&["sql", &name]);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    })
}

fn run(query: &str, tables: &Value, expected: Value) {
    assert_eq!(
        sql_execution::check(
            &json!({"tables":tables,
        "queries":[{"name":"known","sql":query,"parameters":[],"expected":expected}]}),
            false
        ),
        1,
        "{query}"
    );
}

fn table(name: &str, fields: &[(&str, &str)], rows: Value) -> Value {
    let fields = fields
        .iter()
        .map(|(name, kind)| json!({"name":name,"kind":kind}))
        .collect::<Vec<_>>();
    json!({"database":"fixture","name":name,"fields":fields,"rows":rows})
}

fn receipts() -> Value {
    json!([
        {"id":1,"revision":1,"V":1,"WHO":"42"},
        {"id":2,"revision":1,"V":1,"WHO":"42"},
        {"id":3,"revision":1,"V":1,"WHO":"0042"},
        {"id":4,"revision":1,"V":1,"WHO":null}
    ])
}

fn fixture(actors: Value, events: Value) -> Value {
    json!([
        table(
            "ACTORS",
            &[
                ("id", "string"),
                ("revision", "integer"),
                ("V", "integer"),
                ("TITLE", "string"),
                ("BAD", "boolean")
            ],
            actors
        ),
        table(
            "RECEIPTS",
            &[
                ("id", "integer"),
                ("revision", "integer"),
                ("V", "integer"),
                ("WHO", "string")
            ],
            events
        )
    ])
}

#[test]
fn family_latest_and_version_share_the_maximum_before_filtering_the_status() {
    let source = r#"
local n,db=tq.namespace("ledger"),tq.namespace("wh")
tq.use(n)
tq.set_default_namespace(n)
local Actor=tq.family{name="ledger.Actor",key=tq.String,revision=tq.Integer,versions={-1,2,1,-2,0}}
local H=Actor.states
H:declare("deleted",tq.True,{when=H.version:eq(-1)})
H:declare("title",tq.String,{when=H.version:gt(0)})
H:declare("country",tq.String,{when=H.version:eq(2)})
n.Actors=H
local actors=H:materialized_as{database="fixture",table="ACTORS"}
actors.id=H.key.id.key[1]
actors.revision=H.revision
actors.V=H.version
actors.DELETED=H.deleted
actors.TITLE=H.title
actors.COUNTRY=H.country
db.Actors=actors
local Receipt=tq.family{name="ledger.Receipt",key=tq.Integer,revision=tq.Integer}
local R=Receipt.states
R:declare("who",Actor.objects|nil)
n.Receipts=R
local events=R:materialized_as{database="fixture",table="RECEIPTS"}
events.id=R.key.id.key[1]
events.revision=R.revision
events.V=R.version
events.WHO=R.who.id.key[1]
db.Receipts=events
n.Person=Actor.objects
"#;
    let query = sql(source, r#"
local n=tq.namespace("ledger")
local person=n.Person:with_namespace(n)
local report=n.Person:with_namespace(tq.file_namespace("result"))
report.who=person.id.key[1]
report.status=person.version
report.state=person.latest:with_namespace(n).revision
report.country=person.latest:with_namespace(n).country
return report
"#);
    let mut actors = Vec::new();
    for (row, version, revision, country) in [
        (Value::Null, 0, None, None),
        (json!({"id":"42","revision":2,"V":2,"TITLE":"new","COUNTRY":"DE"}), 2, Some(2), Some("DE")),
        (json!({"id":"42","revision":5,"V":1,"TITLE":"old format"}), 1, Some(5), None),
        (json!({"id":"42","revision":6,"V":2,"TITLE":"new again","COUNTRY":"FR"}), 2, Some(6), Some("FR")),
        (json!({"id":"42","revision":9,"V":-1,"DELETED":true}), -1, Some(9), None),
        (json!({"id":"42","revision":7,"V":2,"TITLE":"late","COUNTRY":"ES"}), -1, Some(9), None),
        (json!({"id":"42","revision":10,"V":-2}), -2, Some(10), None),
    ] {
        if !row.is_null() {
            actors.push(row);
        }
        let tables = json!([
            table("ACTORS", &[("id","string"),("revision","integer"),("V","integer"),
                ("DELETED","boolean"),("TITLE","string"),("COUNTRY","string")], json!(actors)),
            table("RECEIPTS", &[("id","integer"),("revision","integer"),("V","integer"),
                ("WHO","string")], receipts())
        ]);
        run(&query, &tables, json!([
            {"who":"42","status":version,"state":revision,"country":country},
            {"who":"0042","status":0,"state":null,"country":null}
        ]));
    }
}

#[test]
fn same_key_before_arrival_and_after_deletion_error_repair_and_late_delivery() {
    let typed = ID.replace("return out", "out.tag=who.id.type\nreturn out");
    let [refs, known, identity, waiting] = plans(MODEL, [REFS, KEYS, &typed, WAITING]);
    let tag = r#"{"@base":["@sdk","history:key:6:ledgerActors"]}"#;
    let mut actors = Vec::new();
    for (row, code, revision, title) in [
        (Value::Null, 0, None, None),
        (
            json!({"id":"42","revision":7,"V":1,"TITLE":"initial","BAD":false}),
            1,
            Some(7),
            Some("initial"),
        ),
        (json!({"id":"42","revision":8,"V":null}), -1, Some(8), None),
        (
            json!({"id":"42","revision":9,"V":2,"TITLE":"broken","BAD":true}),
            -2,
            Some(9),
            None,
        ),
        (
            json!({"id":"42","revision":10,"V":2,"TITLE":"fixed","BAD":false}),
            2,
            Some(10),
            Some("fixed"),
        ),
        (
            json!({"id":"42","revision":6,"V":1,"TITLE":"late","BAD":false}),
            2,
            Some(10),
            Some("fixed"),
        ),
    ] {
        if !row.is_null() {
            actors.push(row);
        }
        let tables = fixture(json!(actors), receipts());
        run(
            &identity,
            &tables,
            json!([
                {"no":1,"who":"42","tag":tag},
                {"no":2,"who":"42","tag":tag},
                {"no":3,"who":"0042","tag":tag},
                {"no":4,"who":null,"tag":"Null"}
            ]),
        );
        run(
            &refs,
            &tables,
            json!([
                {"no":1,"who":"42","status":code,"state":revision,"title":title},
                {"no":2,"who":"42","status":code,"state":revision,"title":title},
                {"no":3,"who":"0042","status":0,"state":null,"title":null},
                {"no":4,"who":null,"status":null,"state":null,"title":null}
            ]),
        );
        run(
            &known,
            &tables,
            json!([
                {"who":"42","status":code,"state":revision,"title":title},
                {"who":"0042","status":0,"state":null,"title":null}
            ]),
        );
        run(
            &waiting,
            &tables,
            if code == 0 {
                json!([{"who":"42"},{"who":"0042"}])
            } else {
                json!([{"who":"0042"}])
            },
        );
    }
}

#[test]
fn removing_the_last_live_reference_preserves_accepted_evidence() {
    let waiting = sql(MODEL, WAITING);
    let mut events = json!([]);
    for (entry, expected) in [
        (Value::Null, json!([])),
        (
            json!({"id":3,"revision":1,"V":1,"WHO":"0042"}),
            json!([{"who":"0042"}]),
        ),
        (
            json!({"id":3,"revision":2,"V":null}),
            json!([{"who":"0042"}]),
        ),
    ] {
        if !entry.is_null() {
            events.as_array_mut().unwrap().push(entry);
        }
        run(&waiting, &fixture(json!([]), events.clone()), expected);
    }
    run(
        &sql(MODEL, KEYS),
        &fixture(json!([{"id":"0042","revision":42,"V":null}]), events),
        json!([{"who":"0042","status":-1,"state":42,"title":null}]),
    );
}

const ROUTES: &str = r#"
local n=tq.namespace("yard")
local db=tq.namespace("sources")
tq.use(n)
tq.set_default_namespace(n)
local function simple(name)
    local f=tq.history{id=tq.Integer,revision=tq.Integer}
    n[name.."States"]=tq.one_of{f(1),f("deleted")}
    local h=n[name.."States"]
    n[name]=h:known()
    local t=h:materialized_as{database="fixture",table=name}
    t.id=h.key.id.key[1]
    t.revision=h.revision
    t.V=h.version
    db[name]=t
end
simple("Route")
simple("Stop")
local V=tq.history{id=tq.product{route=tq.Integer,stop=tq.Integer},revision=tq.Integer}
local v=V(1)
v:declare("route",n.Route)
n.Visits=tq.one_of{v,V("deleted")}
local H=n.Visits
n.Visit=H:known()
local t=H:materialized_as{database="fixture",table="Visits"}
local r=t:row{R=tq.Integer}
t.R=H.key.id.key.route
t.S=H.key.id.key.stop
t.revision=H.revision
t.V=H.version
t[r.R]=H.route.id.key[1]
db.Visits=t
local F=tq.history{id=tq.Integer,revision=tq.Integer}
local f=F(1)
f:declare("visit",n.Visit)

n.Notices=tq.one_of{f,F("deleted")}
local D=n.Notices
local d=D:materialized_as{database="fixture",table="Notices"}
d.id=D.key.id.key[1]
d.revision=D.revision
d.V=D.version
d.R=D.visit.id.key.route d.S=D.visit.id.key.stop

db.Notices=d
"#;

fn inspect(source: &str, name: &str, waiting: bool) -> String {
    let subset = if waiting {
        "n.Pending=s:filter(s.latest:is())\nlocal d=n.Pending"
    } else {
        "local d=s"
    };
    let display = if name == "Visit" {
        "out.r=d.id.key.route out.s=d.id.key.stop"
    } else {
        "out.k=d.id.key[1]"
    };
    sql(
        source,
        &format!(
            r#"
local n=tq.namespace("yard")
tq.use(n)
local s=n.{name}
{subset}
local out=d:with_namespace(tq.file_namespace("result"))
{display}
return out
"#
        ),
    )
}

fn routes(visits: Value) -> Value {
    let ints = |name, fields: &[&str], rows| {
        table(
            name,
            &fields.iter().map(|n| (*n, "integer")).collect::<Vec<_>>(),
            rows,
        )
    };
    json!([
        ints("Route", &["id", "revision", "V"], json!([])),
        ints("Stop", &["id", "revision", "V"], json!([])),
        ints("Visits", &["R", "S", "revision", "V"], visits),
        ints(
            "Notices",
            &["id", "revision", "V", "R", "S"],
            json!([{"id":11,"revision":3,"V":1,"R":123,"S":456}])
        )
    ])
}

#[test]
fn evidence_is_neither_a_transitive_closure_nor_a_product_of_referenced_keys() {
    let unlinked = ROUTES
        .replace(r#"v:declare("route",n.Route)"#, "")
        .replace("t[r.R]=H.route.id.key[1]", "");
    let both = ROUTES
        .replace(
            r#"f:declare("visit",n.Visit)"#,
            r#"f:declare("route",n.Route)
f:declare("stop",n.Stop)"#,
        )
        .replace(
            "d.R=D.visit.id.key.route d.S=D.visit.id.key.stop",
            "d.R=D.route.id.key[1] d.S=D.stop.id.key[1]",
        );
    let all = both
        .replace(
            "n.Notices=tq.one_of",
            r#"f:declare("visit",n.Visit)
n.Notices=tq.one_of"#,
        )
        .replace(
            "db.Notices=d",
            r#"local row=d:row{R=tq.Integer,S=tq.Integer}
d[row.R]=D.visit.id.key.route
d[row.S]=D.visit.id.key.stop
db.Notices=d"#,
        );
    let initial = routes(json!([]));
    let after = routes(json!([{"R":123,"S":456,"revision":7,"V":1}]));
    // A tombstone contains the structural key, not the live field.
    let deleted_only = routes(json!([{"R":123,"S":456,"revision":7,"V":null}]));
    run(&inspect(ROUTES, "Route", false), &deleted_only, json!([]));
    for (name, expected) in [
        ("Visit", json!([{"r":123,"s":456}])),
        ("Route", json!([{"k":123}])),
        ("Stop", json!([{"k":456}])),
    ] {
        for waiting in [false, true] {
            for (model, linked) in [(ROUTES, true), (unlinked.as_str(), false)] {
                let plan = inspect(model, name, waiting);
                run(
                    &plan,
                    &initial,
                    if name == "Visit" {
                        expected.clone()
                    } else {
                        json!([])
                    },
                );
                let observed = match name {
                    "Visit" => !waiting,
                    "Route" => linked,
                    _ => false,
                };
                run(
                    &plan,
                    &after,
                    if observed {
                        expected.clone()
                    } else {
                        json!([])
                    },
                );
            }
            run(
                &inspect(&both, name, waiting),
                &initial,
                if name != "Visit" {
                    expected.clone()
                } else {
                    json!([])
                },
            );
            run(&inspect(&all, name, waiting), &initial, expected.clone());
        }
    }
}

/// The key column of a visit also stores its link. A deletion keeps that
/// column, whatever set the live branch promises.
#[test]
fn a_shared_key_of_a_tombstone_is_no_evidence_for_any_promise() {
    let deleted = routes(json!([{"R":123,"S":456,"revision":7,"V":null}]));
    for promise in [
        "n.Route",
        "n.RouteStates:current()",
        "n.RouteStates.key:image()",
        "n.Route:filter(n.Route.latest:is_not())",
        "n.RouteStates:current()|n.Route",
    ] {
        let source = ROUTES.replace(r#"v:declare("route",n.Route)"#, &format!(r#"v:declare("route",{promise})"#));
        eprintln!("{promise}");
        run(&inspect(&source, "Route", false), &deleted, json!([]));
    }
}

fn scaled(count: usize) -> String {
    format!(
        "{MODEL}{}",
        r#"
for i=2,45 do
  local family=tq.history{id=tq.Integer,revision=tq.Integer}
  local branch=family(1)
  branch:declare("who",P)
  local name="Source"..i
  n[name]=tq.one_of{branch,family("deleted")}
  local h=n[name]
  local t=h:materialized_as{database="fixture",table=name}
  t.id=h.key.id.key[1]
  t.revision=h.revision
  t.V=h.version
  t.WHO=h.who.id.key[1]
  db[name]=t
end"#
            .replace("i=2,45", &format!("i=2,{count}"))
    )
}

#[test]
fn enumeration_grows_but_point_reads_do_not_follow_incoming_links() {
    for count in [1, 8, 45] {
        let model = scaled(count);
        let [point, id, waiting] = plans(&model, [REFS, ID, WAITING]);
        assert!(id.contains("RECEIPTS") && !id.contains("ACTORS"), "{id}");
        assert!(
            point.contains("RECEIPTS") && point.contains("ACTORS"),
            "{point}"
        );
        for name in 2..=count {
            let input = format!(r#""Source{name}""#);
            assert!(!point.contains(&input) && !id.contains(&input));
            assert!(waiting.contains(&input), "{input} missing");
        }
        let mut tables = fixture(json!([]), receipts());
        for i in 2..=count {
            let rows = if i == count {
                json!([{"id":1,"revision":1,"V":1,"WHO":"last"}])
            } else {
                json!([])
            };
            tables.as_array_mut().unwrap().push(table(
                &format!("Source{i}"),
                &[
                    ("id", "integer"),
                    ("revision", "integer"),
                    ("V", "integer"),
                    ("WHO", "string"),
                ],
                rows,
            ));
        }
        let mut pending = vec![json!({"who":"0042"}), json!({"who":"42"})];
        if count > 1 {
            pending.push(json!({"who":"last"}));
        }
        for arrived in [false, true] {
            if arrived {
                pending.remove(1);
                tables[0]["rows"] =
                    json!([{"id":"42","revision":7,"V":1,"TITLE":"here","BAD":false}]);
            }
            run(&waiting, &tables, json!(pending));
            let (code, revision, title) = if arrived {
                (1, Some(7), Some("here"))
            } else {
                (0, None, None)
            };
            run(
                &point,
                &tables,
                json!([
                    {"no":1,"who":"42","status":code,"state":revision,"title":title},
                    {"no":2,"who":"42","status":code,"state":revision,"title":title},
                    {"no":3,"who":"0042","status":0,"state":null,"title":null},
                    {"no":4,"who":null,"status":null,"state":null,"title":null}
                ]),
            );
        }
    }
}

/// The key projection of a set is null outside it. No single one of these
/// sets contains the other, so neither may stand for the key of both.
#[test]
fn a_reference_to_incomparable_selections_has_no_common_key() {
    let slice = |title: &str, set: &str| format!("H:filter(H.title:eq({title:?})){set}");
    let bare = MODEL.replace("events.WHO=R.who.id.key[1]\n", "");
    let read = "local n=tq.namespace(\"ledger\")\ntq.use(n)\nlocal q=tq.file_namespace(\"q\")\n\
        local out=n.Receipts:with_namespace(q)\nout.who=n.Receipts.who.id.key[1]\nreturn out\n";
    for (left, right, known) in [
        (slice("a", ":current()"), slice("b", ":current()"), false),
        (slice("a", ".key:image()"), "H:current()".into(), false),
        // The last state among the selected ones may be live although the
        // object is deleted.
        (slice("a", ":current()"), "H:current()".into(), false),
        (slice("a", ":current()"), "H.key:image()".into(), true),
        ("H:current()".into(), "H.key:image()".into(), true),
        (slice("a", ".key:image()"), "H.key:image()".into(), true),
    ] {
        let model = if known { MODEL } else { &bare };
        let source = model.replace(r#"("who",P|nil)"#, &format!(r#"("who",{left}|{right}|nil)"#));
        assert_ne!(source, model);
        let model = Model::new(&[("model.lua", &source), ("read.lua", read)]);
        model.rebuild();
        let output = model.command(&["sql", "read.lua"]);
        let error = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.success(), known, "{left} | {right}: {error}");
        assert!(known || error.contains("no metric @key"), "{left} | {right}: {error}");
    }
}

#[test]
fn filtered_known_reference_has_an_independent_counterexample() {
    let source = MODEL
        .replace(
            "local Receipt=",
            "n.Registered=P:filter(P.status:gt(0))\nlocal Receipt=",
        )
        .replace(r#"("who",P|nil)"#, r#"("who",n.Registered|nil)"#);
    let model = Model::new(&[("model.lua", &source)]);
    assert_errors(&model.rebuild(), &[]);
    let tests = model.command(&["data-tests"]);
    assert!(
        tests.status.success(),
        "{}",
        String::from_utf8_lossy(&tests.stderr)
    );
    let jobs: Value = serde_json::from_slice(&tests.stdout).unwrap();
    let test = jobs
        .as_array()
        .unwrap()
        .iter()
        .find(|job| job["check"] == "reference")
        .expect("missing reference check");
    let query = test["sql"].as_str().unwrap_or_else(|| panic!("{test}"));
    let rows =
        json!([{"id":5,"revision":1,"V":1,"WHO":"42"},{"id":6,"revision":2,"V":1,"WHO":null}]);
    run(
        query,
        &fixture(json!([]), rows.clone()),
        json!([{"source_key":5,"revision":1,"target_key":"42"}]),
    );
    run(
        query,
        &fixture(
            json!([{"id":"42","revision":7,"V":1,"TITLE":"new","BAD":false}]),
            rows,
        ),
        json!([]),
    );
}

#[test]
fn grouping_by_a_reference_uses_only_the_source_and_preserves_contributions() {
    let groups = sql(
        MODEL,
        r#"
local n=tq.namespace("ledger")
tq.use(n)
local r=n.Receipt
local people=r.who:image()
n.Here=people
local out=n.Here:with_namespace(tq.file_namespace("result"))
out.total=r:count{by=r.who}
out.who=n.Here.id.key[1]
return out
"#,
    );
    assert!(!groups.contains("ACTORS"), "{groups}");
    let by_person = sql(MODEL, GROUP);
    let status = sql(
        MODEL,
        r#"
local n=tq.namespace("ledger")
tq.use(n)
local r=n.Receipt
n.Selected=r:filter(r.who.status:eq(0))
local subset=n.Selected
local out=subset:with_namespace(tq.file_namespace("result"))
out.k=subset.id.key[1]
return out
"#,
    );
    for arrived in [false, true] {
        let own = if arrived {
            json!([{"id":"42","revision":7,"V":1,"TITLE":"new","BAD":false}])
        } else {
            json!([])
        };
        let tables = fixture(own, receipts());
        for query in [&groups, &by_person] {
            run(
                query,
                &tables,
                json!([{"who":"42","total":2},{"who":"0042","total":1}]),
            );
        }
        run(
            &status,
            &tables,
            if arrived {
                json!([{"k":3}])
            } else {
                json!([{"k":1},{"k":2},{"k":3}])
            },
        );
    }
}

#[test]
fn the_priority_source_supplies_both_code_and_profile_including_invalid_last_states() {
    let source=MODEL.replace("local Receipt=",r#"local Backup=tq.history{id=tq.String,revision=tq.Integer}
local a1,a2=Backup(1),Backup(2)
for _,a in ipairs{a1,a2} do
  a:declare("title",tq.String)
  a:declare("problem",tq.Bool)
end
n.Backups=tq.one_of{a1,a2,Backup("deleted")}
local H=n.Backups
local actors=H:materialized_as{database="fixture",table="BACKUPS"}
actors.id=H.key.id.key[1]
actors.revision=H.revision
actors.V=H.version
actors.TITLE=H.title
actors.BAD=H.problem
db.Backups=actors
n.Second=H:known()
local P=n.Second
P.status=P:case{{P.latest:is(),0},{P.latest.version:is(),-1},{P.latest.problem,-2},default=P.latest.version}
P.label=P:case{{P.status:gt(0),P.latest.title}}
n.WaitingSecond=P:filter(P.latest:is())

local Receipt="#)
        .replace(r#"r:declare("who",P|nil)"#,r#"r:declare("who",n.Person|nil)
r:declare("secondary",n.Second|nil)"#)
        .replace("db.Receipts=",r#"local row=events:row{WHO=tq.String|nil}
events[row.WHO]=R.secondary.id.key[1]
db.Receipts="#);
    let query = sql(
        &source,
        r#"local n=tq.namespace("ledger")
tq.use(n)
local r=n.Receipt
local out=r:with_namespace(tq.file_namespace("result"))
local fallback=r.who.latest:is()
out.code=r:case{{fallback,r.secondary.status},default=r.who.status}
out.label=r:case{{fallback,r.secondary.label},default=r.who.label}
return out"#,
    );
    for (first, code, title) in [
        (json!([]), 2, Some("fallback")),
        (
            json!([{"id":"42","revision":7,"V":1,"TITLE":"first","BAD":false}]),
            1,
            Some("first"),
        ),
        (json!([{"id":"42","revision":8,"V":null}]), -1, None),
        (
            json!([{"id":"42","revision":9,"V":2,"TITLE":"invalid","BAD":true}]),
            -2,
            None,
        ),
    ] {
        let mut tables = fixture(first, json!([{"id":1,"revision":1,"V":1,"WHO":"42"}]));
        let mut second = tables[0].clone();
        second["name"] = json!("BACKUPS");
        second["rows"] = json!([{"id":"42","revision":99,"V":2,"TITLE":"fallback","BAD":false}]);
        tables.as_array_mut().unwrap().push(second);
        run(&query, &tables, json!([{"code":code,"label":title}]));
    }
}

#[test]
fn a_computed_inverse_does_not_create_evidence_and_unmatched_keys_stay_null() {
    let source = MODEL
        .replace(
            r#"r:declare("who",P|nil)"#,
            r#"r:declare("text",tq.String)"#,
        )
        .replace("events.WHO=R.who.id.key[1]", "events.WHO=R.text")
        + "\nR.looked_up=P.id.key[1]:inverse(R.text)";
    let tables = fixture(json!([]), json!([{"id":2,"revision":1,"V":1,"WHO":"42"}]));
    run(&sql(&source, WAITING), &tables, json!([]));
    let display = r#"local n=tq.namespace("ledger")
local row=n.Receipts:with_namespace(n)
local out=n.Receipts:with_namespace(tq.file_namespace("result"))
local who=row.looked_up:with_namespace(n)
out.no=row.key.id.key[1]
out.person=who
out.code=who.id.key[1]
return out"#;
    run(
        &sql(&source, display),
        &tables,
        json!([{"no":2,"person":null,"code":null}]),
    );
    let typed = format!("{MODEL}\nR.looked_up=P.id.key[1]:inverse(R.who.id.key[1])");
    run(&sql(&typed, WAITING), &tables, json!([{"who":"42"}]));
    run(
        &sql(&typed, display),
        &tables,
        json!([{
            "no":2,
            "person":r#"{"type":{"@base":["@sdk","history:key:6:ledgerActors"]},"key":["42"]}"#,
            "code":"42"
        }]),
    );
}

#[test]
fn direct_fields_can_point_back_or_to_the_same_family() {
    let source = MODEL
        .replace(
            "n.Actors=tq",
            r#"a1:declare("peer",n.Person|nil)
a2:declare("back",n.Claim|nil)
n.Actors=tq"#,
        )
        .replace(
            "db.Actors=actors",
            "actors.PEER=H.peer.id.key[1]\nactors.BACK=H.back.id.key[1]\ndb.Actors=actors",
        )
        .replace(
            "n.Receipts=tq",
            r#"r:declare("other",P|nil)
n.Receipts=tq"#,
        )
        .replace(
            "db.Receipts=",
            "events.OTHER=R.other.id.key[1]\ndb.Receipts=",
        )
        + "\nn.Claim=R:known()";
    let mut tables = fixture(
        json!([
            {"id":"a","revision":1,"V":1,"TITLE":"here","BAD":false,"PEER":"b"},
            {"id":"a","revision":2,"V":2,"TITLE":"again","BAD":false,"BACK":81}
        ]),
        json!([
            {"id":5,"revision":1,"V":1,"WHO":"c","OTHER":"d"},
            {"id":6,"revision":1,"V":1,"WHO":"b","OTHER":"b"}
        ]),
    );
    tables[0]["fields"].as_array_mut().unwrap().extend([
        json!({"name":"PEER","kind":"string"}),
        json!({"name":"BACK","kind":"integer"}),
    ]);
    tables[1]["fields"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name":"OTHER","kind":"string"}));
    run(
        &sql(&source, WAITING),
        &tables,
        json!([{"who":"b"},{"who":"c"},{"who":"d"}]),
    );
    run(
        &sql(&source, &WAITING.replace("n.Waiting:", "n.Claim:")),
        &tables,
        json!([{"who":5},{"who":6},{"who":81}]),
    );
}

#[test]
fn shared_input_keys_have_one_physical_slot_and_no_writable_expression() {
    // All three declarations refer to the same pair of input columns.
    let model = ROUTES
        .replace(
            "n.Notices=tq",
            r#"f:declare("route",n.Route)
f:declare("stop",n.Stop)
n.Notices=tq"#,
        )
        .replace(
            "db.Notices=d",
            r#"local raw=d:row{R=tq.Integer|nil,S=tq.Integer|nil}
d[raw.R]=D.route.id.key[1]
d[raw.S]=D.stop.id.key[1]
db.Notices=d"#,
        );
    for direct in [true, false] {
        let mut source = model.clone();
        for (t, h, name) in [
            ("t", "h", "name"),
            ("t", "H", "\"Visits\""),
            ("d", "D", "\"Notices\""),
        ] {
            let input = format!(r#"input={{database="raw",table={name}}}"#);
            let fill = if direct {
                format!("changes{{{input}}}")
            } else {
                format!(r#"materialized_as{{database="fixture",table={name},changes={{{input}}}}}"#)
            };
            let state = if direct {
                String::new()
            } else {
                format!("{t}.B={h}.batch.batch_id\n{t}.G={h}.batch.generation")
            };
            source = source.replace(
                &format!(r#"{h}:materialized_as{{database="fixture",table={name}}}"#),
                &format!("{h}:{fill}\n{state}"),
            );
        }
        if direct {
            // The input format binds the state, and the references of a
            // notice are read from its document.
            for (table, history) in [("t", "h"), ("t", "H"), ("d", "D")] {
                for (column, field) in [("revision", "revision"), ("V", "version")] {
                    source = source.replace(&format!("{table}.{column}={history}.{field}\n"), "\n");
                }
            }
            for column in [
                "d.R=D.visit.id.key.route d.S=D.visit.id.key.stop\n",
                "local raw=d:row{R=tq.Integer|nil,S=tq.Integer|nil}
d[raw.R]=D.route.id.key[1]
d[raw.S]=D.stop.id.key[1]
",
            ] {
                assert!(source.contains(column));
                source = source.replace(column, "\n");
            }
            let bound = source.replace("db.Notices=d", "d.R=D.route.id.key[1]\ndb.Notices=d");
            let errors = Model::new(&[("model.lua", &bound)]).rebuild()["errors"].to_string();
            assert!(errors.contains("R is extra"), "{errors}");
        }
        let project = Model::new(&[("model.lua", &source)]);
        assert_errors(&project.rebuild(), &[]);
        fs::write(
            project.0.join("scope.json"),
            r#"{"connection":"fixture","role":"reader","policy":"test-isolated"}"#,
        )
        .unwrap();
        for args in [
            vec!["data-tests", "--batch", "--scope", "scope.json"],
            vec![
                "refresh",
                "--preflight",
                "--dialect",
                "snowflake",
                "--scope",
                "scope.json",
            ],
        ] {
            let result = project.command(&args);
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            let out = String::from_utf8(result.stdout).unwrap();
            assert!(!out.contains("__typeql_row_slot_"));
            assert!(out.contains("Visits") && out.contains("Notices"));
        }
        let wrong = source.replace("t[r.R]", "t[r.R+1]");
        let bad = Model::new(&[("model.lua", &wrong)]);
        assert!(!bad.rebuild()["errors"].as_array().unwrap().is_empty());
    }
}

#[test]
fn only_applicable_direct_fields_contribute_and_own_keys_remain_distinct() {
    let source = MODEL
        .replace(
            "r:declare(\"who\",P|nil)",
            r#"r:declare("eligible",tq.Bool)
r:declare("who",P|nil,{when=r.eligible})"#,
        )
        .replace("events.WHO=", "events.FLAG=R.eligible\nevents.WHO=");
    let mut tables = fixture(
        json!([]),
        json!([
            {"id":1,"revision":1,"V":1,"FLAG":true,"WHO":"a"},
            {"id":2,"revision":1,"V":1,"FLAG":false,"WHO":null},
            {"id":3,"revision":1,"V":null,"FLAG":null,"WHO":null}
        ]),
    );
    tables[1]["fields"]
        .as_array_mut()
        .unwrap()
        .push(json!({"name":"FLAG","kind":"boolean"}));
    let query = sql(&source, WAITING);
    assert!(query.contains("FLAG"));
    run(&query, &tables, json!([{"who":"a"}]));
    let own = sql(
        &source,
        r#"local n=tq.namespace("ledger")
tq.use(n)
n.Local=n.Actors.key:image()
local k=n.Local
local r=k:with_namespace(tq.file_namespace("out"))
r.id_value=k.id.key[1]
return r"#,
    );
    assert!(!own.contains("RECEIPTS"));
    run(&own, &tables, json!([]));
}

#[test]
fn the_discriminator_of_a_primary_union_selects_just_one_known_family() {
    let source = ROUTES
        .replace(
            "local F=",
            r#"n.Choice=tq.one_of{n.Route,n.Stop}
local c=n.Choice
c.number=c:case{{c:is(n.Route),n.Route.id.key[1]},{c:is(n.Stop),n.Stop.id.key[1]}}
local F="#,
        )
        .replace(
            "f:declare(\"visit\",n.Visit)",
            "f:declare(\"visit\",n.Choice)",
        )
        .replace(
            "d.R=D.visit.id.key.route d.S=D.visit.id.key.stop",
            "d.R=D.visit.number d.FAMILY=D.visit:is(n.Route)",
        )
        + "\nD:require_storage()";
    let mut tables = routes(json!([]));
    tables[3] = table(
        "Notices",
        &[
            ("id", "integer"),
            ("revision", "integer"),
            ("V", "integer"),
            ("R", "integer"),
            ("FAMILY", "boolean"),
        ],
        json!([{"id":1,"revision":1,"V":1,"R":1,"FAMILY":true},
               {"id":2,"revision":1,"V":1,"R":2,"FAMILY":false},
               {"id":3,"revision":1,"V":1,"R":3,"FAMILY":true},
               {"id":4,"revision":1,"V":1,"R":3,"FAMILY":false}]),
    );
    run(
        &inspect(&source, "Route", false),
        &tables,
        json!([{"k":1},{"k":3}]),
    );
    run(
        &inspect(&source, "Stop", false),
        &tables,
        json!([{"k":2},{"k":3}]),
    );
    let ambiguous = source.replace(" d.FAMILY=D.visit:is(n.Route)", "");
    let bad = Model::new(&[("model.lua", &ambiguous)]);
    assert!(bad.rebuild()["errors"].to_string().contains("различитель"));
}

#[test]
fn a_composite_known_identity_resolves_the_actual_revision_only_for_the_full_key() {
    let plan = sql(
        ROUTES,
        r#"local n=tq.namespace("yard")
tq.use(n)
local d=n.Visit
local out=d:with_namespace(tq.file_namespace("result"))
out.r=d.id.key.route
out.s=d.id.key.stop
out.rev=d.latest.revision
return out"#,
    );
    let mut tables = routes(json!([{"R":123,"S":455,"revision":8,"V":1}]));
    run(
        &plan,
        &tables,
        json!([{"r":123,"s":456,"rev":null},{"r":123,"s":455,"rev":8}]),
    );
    tables[2]["rows"]
        .as_array_mut()
        .unwrap()
        .push(json!({"R":123,"S":456,"revision":7,"V":1}));
    run(
        &plan,
        &tables,
        json!([{"r":123,"s":456,"rev":7},{"r":123,"s":455,"rev":8}]),
    );
}

#[test]
fn secondary_known_reference_decodes_the_declared_key_without_creating_evidence() {
    let source = format!(
        r#"{MODEL}
n.Print=tq.dimension{{key=tq.Integer}}
local F=n.Print
F:declare("who",n.Person|nil)
local f=F:materialized_as{{database="fixture",table="PRINTOUT"}}
f.K=F.id.key[1]
f.ACTOR=F.who.id.key[1]
db.Print=f
F:require_storage()

n.Entry=tq.dimension{{key=tq.product{{station=tq.Integer,person=tq.String}}}}
local E=n.Entry
E:declare("who",n.Person)
local e=E:materialized_as{{database="fixture",table="ENTRIES"}}
e.K=E.id.key.station
e.ACTOR=E.id.key.person
local raw=e:row{{ACTOR=tq.String}}
e[raw.ACTOR]=E.who.id.key[1]
db.Entries=e
E:require_storage()
"#
    );
    let secondary = REFS.replace("n.Receipt", "n.Print");
    let shared = REFS
        .replace("n.Receipt", "n.Entry")
        .replace("row.id.key[1]", "row.id.key.station");
    let identity = ID
        .replace("n.Receipt", "n.Entry")
        .replace("row.id.key[1]", "row.id.key.station");
    let [refs, entries, key, all] = plans(&source, [&secondary, &shared, &identity, KEYS]);
    assert!(
        !key.contains("ACTORS") && !key.contains("RECEIPTS"),
        "{key}"
    );
    for query in [&refs, &entries] {
        assert!(!query.contains("RECEIPTS"), "{query}");
    }
    assert!(
        !all.contains("PRINTOUT") && !all.contains("ENTRIES"),
        "{all}"
    );
    // A row of the reader is not itself a primary witness. The independent
    // assertion catches a stray code that an ordinary query may trust.
    let model = Model::new(&[("model.lua", &source)]);
    let tests = model.command(&["data-tests"]);
    assert!(
        tests.status.success(),
        "{}",
        String::from_utf8_lossy(&tests.stderr)
    );
    let catalog: Value = serde_json::from_slice(&tests.stdout).unwrap();
    let checks = catalog
        .as_array()
        .unwrap()
        .iter()
        .filter(|test| test["check"] == "reference")
        .collect::<Vec<_>>();
    let check = checks
        .iter()
        .find_map(|test| test["sql"].as_str().filter(|sql| sql.contains("PRINTOUT")))
        .unwrap_or_else(|| panic!("no independent membership query: {checks:?}"));
    let mut verified = fixture(json!([]), receipts());
    verified.as_array_mut().unwrap().push(table(
        "PRINTOUT",
        &[("K", "integer"), ("ACTOR", "string")],
        json!([{"K":1,"ACTOR":"42"},{"K":2,"ACTOR":null},{"K":3,"ACTOR":"stray"}]),
    ));
    run(check, &verified, json!([{"target_key":"stray"}]));
    let slice = format!(
        r#"{source}
local C=n.Receipt
local c=C:materialized_as{{database="fixture",table="PRINTOUT"}}
c.K=C.id.key[1]
c.ACTOR=C.who.id.key[1]
db.Current=c
"#
    );
    let reader = Model::new(&[("model.lua", &slice)]);
    std::fs::write(
        reader.0.join("scope.json"),
        r#"{"connection":"fixture","role":"reader","policy":"isolated"}"#,
    )
    .unwrap();
    let result = reader.command(&["data-tests", "--batch", "--scope", "scope.json"]);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let batch: Value = serde_json::from_slice(&result.stdout).unwrap();
    let links = batch["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|check| {
            check["kind"] == "reference"
                && check["evidence"]["sql"]
                    .as_str()
                    .is_some_and(|sql| sql.contains("PRINTOUT"))
        })
        .collect::<Vec<_>>();
    assert_eq!(links.len(), 1, "{links:?}");
    run(
        links[0]["evidence"]["sql"].as_str().unwrap(),
        &verified,
        json!([{"target_key":"stray"}]),
    );
    let mut actors = vec![];
    for (row, status, revision, title) in [
        (Value::Null, 0, None, None),
        (
            json!({"id":"42","revision":1,"V":1,"TITLE":"live","BAD":false}),
            1,
            Some(1),
            Some("live"),
        ),
        (json!({"id":"42","revision":2,"V":null}), -1, Some(2), None),
        (
            json!({"id":"42","revision":3,"V":2,"TITLE":"bad","BAD":true}),
            -2,
            Some(3),
            None,
        ),
    ] {
        if !row.is_null() {
            actors.push(row);
        }
        let mut tables = fixture(json!(actors), receipts());
        let schema = [("K", "integer"), ("ACTOR", "string")];
        let mut rows = json!([{"K":1,"ACTOR":"42"},{"K":2,"ACTOR":"42"},{"K":3,"ACTOR":"0042"}]);
        tables
            .as_array_mut()
            .unwrap()
            .push(table("ENTRIES", &schema, rows.clone()));
        rows.as_array_mut()
            .unwrap()
            .push(json!({"K":4,"ACTOR":null}));
        tables
            .as_array_mut()
            .unwrap()
            .push(table("PRINTOUT", &schema, rows));
        let mut expected = json!([
            {"no":1,"who":"42","status":status,"state":revision,"title":title},
            {"no":2,"who":"42","status":status,"state":revision,"title":title},
            {"no":3,"who":"0042","status":0,"state":null,"title":null}
        ]);
        run(&entries, &tables, expected.clone());
        expected
            .as_array_mut()
            .unwrap()
            .push(json!({"no":4,"who":null,"status":null,"state":null,"title":null}));
        run(&refs, &tables, expected);
    }
}
