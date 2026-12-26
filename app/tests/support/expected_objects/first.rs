//! Ordered group selection uses the identities and row fixtures of the SQL tests.
use super::*;

const SOURCES: &str = r#"
local n=tq.namespace("sensor")
local db=tq.namespace("warehouse")
tq.use(n)
tq.set_default_namespace(n)
n.Station=tq.dimension{key=tq.String}
local S=n.Station
local s=S:materialized_as{database="fixture",table="Stations"}
s.K=S.id.key[1]
db.Stations=s
n.Device=tq.dimension{key=tq.String}
local D=n.Device
D:declare("label",tq.String|nil)
local d=D:materialized_as{database="fixture",table="Devices"}
d.K=D.id.key[1]
d.LABEL=D.label
db.Devices=d
n.Event=tq.dimension{key=tq.Integer}
local E=n.Event
E:declare("station",S|nil)
E:declare("stamp",tq.Integer|nil)
E:declare("device",D|nil)
local e=E:materialized_as{database="fixture",table="Events"}
e.K=E.id.key[1]
e.STATION=E.station.id.key[1]
e.STAMP=E.stamp
e.DEVICE=E.device.id.key[1]
db.Events=e
"#;

fn measurements() -> Value {
    json!([
        table(
            "Stations",
            &[("K", "string")],
            json!([
                {"K":"a"},
                {"K":"b"},
                {"K":"c"},
                {"K":"d"}
            ])
        ),
        table(
            "Devices",
            &[("K", "string"), ("LABEL", "string")],
            json!([
                {"K":"early","LABEL":null},
                {"K":"late","LABEL":"end"},
                {"K":"only","LABEL":"one"}
            ])
        ),
        table(
            "Events",
            &[
                ("K", "integer"),
                ("STATION", "string"),
                ("STAMP", "integer"),
                ("DEVICE", "string")
            ],
            json!([
                {"K":20,"STATION":"a","STAMP":5,"DEVICE":"late"},
                {"K":3,"STATION":"a","STAMP":5,"DEVICE":"early"},
                {"K":1,"STATION":"b","STAMP":4,"DEVICE":"early"},
                {"K":0,"STATION":"b","STAMP":null,"DEVICE":"only"},
                {"K":2,"STATION":"b","STAMP":6,"DEVICE":null},
                {"K":9,"STATION":"c","STAMP":null,"DEVICE":"only"},
                {"K":7,"STATION":null,"STAMP":1,"DEVICE":"early"}
            ])
        )
    ])
}

#[test]
fn first_orders_by_the_source_id_and_counts_null_references_as_rows() {
    let source = SOURCES.to_owned()
        + r#"
S.chosen=E:first{by=E.station,order_by=E.stamp}
S.second=E:first{by=E.station,order_by={E.stamp},n=2}
S.device=E.device:first{by=E.station,order_by=E.stamp,n=2}
S.stamp=E.stamp:first{by=E.station,order_by=E.stamp}
S.by_key=E:first{by=E.station.id.key[1],order_by=E.stamp}:at(S.id.key[1])
S.primary=E.device:first{by=E.station,order_by={E.stamp,E.id.key[1]}}
S.third=E:first{by=E.station,order_by=E.stamp,n=3}
"#;
    let query = sql(
        &source,
        r#"
local n=tq.namespace("sensor")
tq.use(n)
local S=n.Station
local out=S:with_namespace(tq.file_namespace())
out.k=S.id.key[1]
out.a=S.chosen.id.key[1]
out.b=S.second.id.key[1]
out.t=S.chosen.stamp
out.device=S.device.id.key[1]
out.main=S.primary.id.key[1]
out.label=S.primary.label
out.lookup=S.by_key.id.key[1]
out.third=S.third.id.key[1]
out.first_stamp=S.stamp
return out
"#,
    );
    let mut data = measurements();
    let expected = json!([
        {"k":"a","a":3,"b":20,"t":5,"device":"late","main":"early","label":null,"lookup":3,"third":null,"first_stamp":5},
        {"k":"b","a":1,"b":2,"t":4,"device":null,"main":"early","label":null,"lookup":1,"third":0,"first_stamp":4},
        {"k":"c","a":9,"b":null,"t":null,"device":null,"main":"only","label":"one","lookup":9,"third":null,"first_stamp":null},
        {"k":"d","a":null,"b":null,"t":null,"device":null,"main":null,"label":null,"lookup":null,"third":null,"first_stamp":null}
    ]);
    assert!(query.contains("ROW_NUMBER() OVER (PARTITION BY"), "{query}");
    run(&query, &data, expected.clone());
    data[2]["rows"].as_array_mut().unwrap().reverse();
    run(&query, &data, expected);
}

#[test]
fn first_at_a_tuple_key_keeps_null_components_and_reference_types() {
    let source = SOURCES.to_owned()
        + r#"
local key=tq.tuple{station=E.station.id.key[1],length=E.stamp}
E.picked=E:first{by=key,order_by=E.stamp}:at(key)
E.link=E.device:first{by=key,order_by=E.stamp}:at(key)
"#;
    let query = sql(
        &source,
        r#"
local n=tq.namespace("sensor")
tq.use(n)
local E=n.Event
local out=E:with_namespace(tq.file_namespace())
out.k=E.id.key[1]
out.a=E.picked.id.key[1]
out.b=E.link.id.key[1]
return out
"#,
    );
    run(
        &query,
        &measurements(),
        json!([
            {"k":20,"a":3,"b":"early"},
            {"k":3,"a":3,"b":"early"},
            {"k":1,"a":1,"b":"early"},
            {"k":0,"a":0,"b":"only"},
            {"k":2,"a":2,"b":null},
            {"k":9,"a":9,"b":"only"},
            {"k":7,"a":7,"b":"early"}
        ]),
    );
}

#[test]
fn first_on_unit_keeps_an_empty_group_and_a_missing_position() {
    let query = sql(
        SOURCES,
        r#"
local n=tq.namespace("sensor")
tq.use(n)
local E=n.Event
local out=tq.Unit:with_namespace(tq.file_namespace())
out.a=E:first{order_by=E.stamp}.id.key[1]
out.b=E.device:first{order_by=E.stamp,n=2}.id.key[1]
return out
"#,
    );
    let mut data = measurements();
    run(&query, &data, json!([{"a":7,"b":"early"}]));
    data[2]["rows"] = json!([]);
    run(&query, &data, json!([{"a":null,"b":null}]));
}

const PARTS: &str = r#"
local n=tq.namespace("sensor")
local db=tq.namespace("warehouse")
tq.use(n)
tq.set_default_namespace(n)
n.Station=tq.dimension{key=tq.String}
local S=n.Station
local s=S:materialized_as{database="fixture",table="Stations"}
s.K=S.id.key[1]
db.Stations=s
n.InputA=tq.dimension{key=tq.String}
n.InputB=tq.dimension{key=tq.product{site=tq.Integer,local_no=tq.String}}
local A,B=n.InputA,n.InputB
local function part(E,name)
  E:declare("station",S)
  E:declare("stamp",tq.Integer)
  E:declare("label",tq.String|nil)
  local t=E:materialized_as{database="fixture",table=name}
  t.STATION=E.station.id.key[1]
  t.STAMP=E.stamp
  t.LABEL=E.label
  return t
end
local a=part(A,"ReadA")
a.K=A.id.key[1]
db.ReadA=a
local b=part(B,"ReadB")
b.K=B.id.key.local_no
b.SITE=B.id.key.site
db.ReadB=b
n.All=tq.one_of{A,B}
local E=n.All
"#;

#[test]
fn first_keeps_the_chosen_one_of_arm_and_its_composite_key_through_a_product() {
    let direct = r#"
S.chosen=E:first{by=E.station,order_by=E.stamp}
S.second=E:first{by=E.station,order_by=E.stamp,n=2}
"#;
    let linked = r#"
local pair=tq.product{station=S, reading=E}
n.Pair=pair:filter(pair.station.id.key[1]:eq(pair.reading.station.id.key[1]))
local link=n.Pair.reading:first{by=n.Pair.station.id.key[1],order_by=n.Pair.reading.stamp}
S.chosen=link:at(S.id.key[1])
S.second=n.Pair.reading:first{by=n.Pair.station,order_by=n.Pair.reading.stamp,n=2}
"#;
    let display = r#"
local n=tq.namespace("sensor")
tq.use(n)
local S=n.Station
local out=S:with_namespace(tq.file_namespace())
out.k=S.id.key[1]
out.a=S.chosen.label
out.b=S.second.label
return out
"#;
    let mut data = json!([
        table(
            "Stations",
            &[("K", "string")],
            json!([
                {"K":"a"},
                {"K":"b"},
                {"K":"c"},
                {"K":"d"}
            ])
        ),
        table(
            "ReadA",
            &[
                ("K", "string"),
                ("STATION", "string"),
                ("STAMP", "integer"),
                ("LABEL", "string")
            ],
            json!([
                {"K":"11","STATION":"a","STAMP":5,"LABEL":"first a"},
                {"K":"1","STATION":"b","STAMP":6,"LABEL":"only a"},
                {"K":"x","STATION":"c","STAMP":8,"LABEL":"tied a"}
            ])
        ),
        table(
            "ReadB",
            &[
                ("K", "string"),
                ("SITE", "integer"),
                ("STATION", "string"),
                ("STAMP", "integer"),
                ("LABEL", "string")
            ],
            json!([
                {"K":"11","SITE":5,"STATION":"a","STAMP":6,"LABEL":"later b"},
                {"K":"11","SITE":2,"STATION":"a","STAMP":6,"LABEL":"second b"},
                {"K":"x","SITE":9,"STATION":"c","STAMP":8,"LABEL":"tied b"}
            ])
        )
    ]);
    let expected = json!([
        {"k":"a","a":"first a","b":"second b"},
        {"k":"b","a":"only a","b":null},
        {"k":"c","a":"tied a","b":"tied b"},
        {"k":"d","a":null,"b":null}
    ]);
    for selection in [direct, linked] {
        let query = sql(&(PARTS.to_owned() + selection), display);
        run(&query, &data, expected.clone());
    }
    let identities = display.replace(".label", "");
    let fact = |base: &str, key: Value| {
        format!(r#"{{"type":{{"@base":["sensor","{base}"]}},"key":{key}}}"#)
    };
    run(
        &sql(&(PARTS.to_owned() + direct), &identities),
        &data,
        json!([
            {"k":"a","a":fact("InputA",json!(["11"])),"b":fact("InputB",json!(["11",2]))},
            {"k":"b","a":fact("InputA",json!(["1"])),"b":null},
            {"k":"c","a":fact("InputA",json!(["x"])),"b":fact("InputB",json!(["x",9]))},
            {"k":"d","a":null,"b":null}
        ]),
    );
    // Same local key and time in two distinct families. Changing the
    // declaration order must not select a different fact.
    let same = PARTS
        .replace(
            "tq.product{site=tq.Integer,local_no=tq.String}",
            "tq.String",
        )
        .replace(
            "b.K=B.id.key.local_no\nb.SITE=B.id.key.site",
            "b.K=B.id.key[1]",
        )
        + direct;
    data[2]["rows"].as_array_mut().unwrap().remove(0);
    for model in [&same, &same.replace("one_of{A,B}", "one_of{B,A}")] {
        run(&sql(model, display), &data, expected.clone());
    }
}

#[test]
fn first_distinguishes_a_missing_link_from_a_known_key_without_a_revision() {
    let source = MODEL.to_owned()
        + r#"
local C=n.Receipt
P.earliest=C:first{by=C.who,order_by=C.id.key[1]}
P.later=C:first{by=C.who,order_by=C.id.key[1],n=2}
C.pick=C.who:first{by=C.id.key[1],order_by=C.id.key[1]}:at(C.id.key[1])
"#;
    let [refs, facts] = plans(
        &source,
        [
            r#"
local n=tq.namespace("ledger")
tq.use(n)
local C=n.Receipt
local out=C:with_namespace(tq.file_namespace())
out.k=C.id.key[1]
out.who=C.pick.id.key[1]
out.status=C.pick.status
out.label=C.pick.label
return out
"#,
            r#"
local n=tq.namespace("ledger")
tq.use(n)
local P=n.Person
local out=P:with_namespace(tq.file_namespace())
out.k=P.id.key[1]
out.a=P.earliest.id.key[1]
out.b=P.later.id.key[1]
return out
"#,
        ],
    );
    let data = fixture(
        json!([{"id":"42","revision":2,"V":1,"TITLE":"Ada","BAD":false}]),
        receipts(),
    );
    run(
        &refs,
        &data,
        json!([
            {"k":1,"who":"42","status":1,"label":"Ada"},
            {"k":2,"who":"42","status":1,"label":"Ada"},
            {"k":3,"who":"0042","status":0,"label":null},
            {"k":4,"who":null,"status":null,"label":null}
        ]),
    );
    run(
        &facts,
        &data,
        json!([
            {"k":"42","a":1,"b":2},
            {"k":"0042","a":3,"b":null}
        ]),
    );
}

#[test]
fn first_uses_the_previous_window_and_preserves_a_product_or_tuple() {
    let source = SOURCES.to_owned()
        + r#"
E.rank=E.id.key[1]:row_number{order_by={E.id.key[1]}}
S.pick=E:first{by=E.station,order_by=E.rank}
local pair=tq.product{station=S, reading=E}
n.Pair=pair:filter(pair.station.id.key[1]:eq(pair.reading.station.id.key[1]))
S.pair=n.Pair:first{by=n.Pair.station,order_by=n.Pair.reading.stamp}
S.tuple=tq.tuple{number=E.id.key[1], time=E.stamp}:first{by=E.station,order_by=E.stamp}
"#;
    let query = sql(
        &source,
        r#"
local n=tq.namespace("sensor")
tq.use(n)
local S=n.Station
local out=S:with_namespace(tq.file_namespace())
out.k=S.id.key[1]
out.a=S.pick.id.key[1]
out.b=S.pair.reading.id.key[1]
out.c=S.tuple.number
return out
"#,
    );
    run(
        &query,
        &measurements(),
        json!([
            {"k":"a","a":3,"b":3,"c":3},
            {"k":"b","a":0,"b":1,"c":1},
            {"k":"c","a":9,"b":9,"c":9},
            {"k":"d","a":null,"b":null,"c":null}
        ]),
    );
}

#[test]
fn stored_first_values_are_checked_independently_on_the_original_population() {
    let source = SOURCES.to_owned()
        + r#"
S.first_number=E.id.key[1]:first{by=E.station,order_by=E.stamp}
local t=S:materialized_as{database="fixture",table="Picks"}
t.K=S.id.key[1]
t.PICK=S.first_number
db.Picks=t
"#;
    let model = Model::new(&[("model.lua", &source)]);
    fs::write(
        model.0.join("scope.json"),
        r#"{"connection":"fixture","role":"reader","policy":"test-isolated"}"#,
    )
    .unwrap();
    let output = model.command(&["data-tests", "--batch", "--scope", "scope.json"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let batch: Value = serde_json::from_slice(&output.stdout).unwrap();
    let query = batch["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|job| job["kind"] == "aggregate")
        .and_then(|job| job["evidence"]["sql"].as_str())
        .expect("independent SQL for the stored selection");
    let mut data = measurements();
    data.as_array_mut().unwrap().push(table(
        "Picks",
        &[("K", "string"), ("PICK", "integer")],
        json!([{"K":"a","PICK":3},{"K":"b","PICK":1},{"K":"c","PICK":9},{"K":"d","PICK":null}]),
    ));
    run(query, &data, json!([]));
    data[3]["rows"][0]["PICK"] = json!(20);
    run(
        query,
        &data,
        json!([{"key_1":"a","expected_value":3,"actual_value":20}]),
    );
}

#[test]
fn first_requires_an_order_and_a_positive_integer_position() {
    for (options, expected) in [
        ("by=E.station", "requires order_by"),
        ("order_by={}", "requires order_by"),
        ("order_by=E.stamp,n=0", "positive integer"),
        ("order_by=E.stamp,n=-2", "positive integer"),
        ("order_by=E.stamp,n=1.5", "positive integer"),
        ("order_by=D.label", "metric source"),
        ("order_by=E.stamp,offset=1", "offset"),
    ] {
        let source = format!("{SOURCES}\nlocal selected=E:first{{{options}}}\n");
        let model = Model::new(&[("model.lua", &source)]);
        let report = model.check();
        assert!(
            messages(&report["errors"]).any(|s| s.contains(expected)),
            "{options}: {}",
            report["errors"]
        );
    }
}
