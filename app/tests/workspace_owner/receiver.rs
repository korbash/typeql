use super::{fs, Fixture, Value};
use rusqlite::Connection;

#[test]
fn nested_measures_follow_the_referenced_image_in_projection_and_filter() {
    let f = Fixture::new();
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE samples(seq TEXT, bin TEXT, n INTEGER);
        INSERT INTO samples VALUES ('k','q',4),('z','q',8),('q','r',11);",
    )
    .unwrap();
    let source = r#"
local n = tq.namespace("lab")
n.Sample = tq.dimension{key=tq.String}
local S = n.Sample:with_namespace(n)
S.seq = S.id.key[1]
S:declare("bin", tq.String)
S:declare("n", tq.Integer)
local t = n.Sample:materialized_as{database="main", table="samples", key={"seq"}}
t.seq = S.id.key[1]
t.bin = S.bin
t.n = S.n
tq.namespace("storage").samples = t
local key = S.bin
local B = key:image{"code"}
local peak = S.n:max{by=key}
B.peak = peak:coalesce(-1)
B.total = S.n:sum{by=key}:coalesce(-1)
B.next_peak = peak + 1
B.eight = peak:eq(8)
B.plain = peak
B.explicit = peak:at(B.code):coalesce(-1)
n:with_fields_in(n).Bin = B
S.group = n.Bin:with_namespace(n).code:inverse(S.bin)
local ref = S.group:with_namespace(n)
S.maximum = ref.peak
S.total = ref.total
S.next_peak = ref.next_peak
S.eight = ref.eight
S.plain = ref.plain
S.explicit = ref.explicit
"#;
    let query = |view: &str| {
        fs::write(f.0.join("report.lua"), format!("{source}\nreturn {view}")).unwrap();
        let out: Value =
            serde_json::from_slice(&f.success(&["sql", "report.lua", "--json"]).stdout).unwrap();
        out["sql"].as_str().unwrap().to_owned()
    };
    // Each projection is a separate request: a correct explicit key must
    // not hide a wrong implicit key through common stage reuse.
    for (name, expected) in [
        ("maximum", [8, 11, 8]),
        ("total", [12, 11, 12]),
        ("next_peak", [9, 12, 9]),
        ("eight", [1, 0, 1]),
        ("plain", [8, 11, 8]),
        ("explicit", [8, 11, 8]),
    ] {
        let sql = query(&format!(
            r#"n.Sample:with_namespace(n:only{{"seq","{name}"}})"#
        ));
        let mut statement = db.prepare(&sql).unwrap();
        let mut rows = statement
            .query_map([], |r| {
                Ok((r.get::<_, String>("seq")?, r.get::<_, Option<i64>>(name)?))
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap();
        rows.sort();
        assert_eq!(
            rows,
            [
                ("k".into(), Some(expected[0])),
                ("q".into(), Some(expected[1])),
                ("z".into(), Some(expected[2]))
            ],
            "{sql}"
        );
    }
    let sql = query(r#"n.Sample:filter(S.maximum:eq(8)):with_namespace(n:only{"seq"})"#);
    let mut ids = db
        .prepare(&sql)
        .unwrap()
        .query_map([], |r| r.get::<_, String>("seq"))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    ids.sort();
    assert_eq!(ids, ["k", "z"], "{sql}");
}

#[test]
fn singleton_inverses_filter_the_physical_row_even_without_a_projected_tag() {
    let f = Fixture::new();
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE pulses(k INTEGER, channel TEXT);
        INSERT INTO pulses VALUES(3,'blue'), (5,NULL), (9,'red'), (12,'green'), (15,'red');",
    )
    .unwrap();
    let source = r#"
local n = tq.namespace("radio")
local d = tq.namespace("sensors")
tq.use(n)
tq.set_default_namespace(n)
n.Red = tq.dimension{key=tq.Integer}
n.Blue = tq.dimension{key=tq.Integer}
local function bind(D, name, color)
    D.seq = D.id.key[1]
    D:declare("color", tq.value(tq.String, color))
    local t = D:materialized_as{database="main", table="pulses", key={"k"}}
    t.k = D.id.key[1]
    t.channel = D.color
    t:with_inverse(function(r) return r:filter(r.channel:OP(color)) end)
    d[name] = t
end
bind(n.Red, "red", "red")
bind(n.Blue, "blue", "blue")
n.Both = tq.one_of{n.Red, n.Blue}
local B = n.Both
B.serial = B:case{{B:is(n.Red), n.Red.seq}, {B:is(n.Blue), n.Blue.seq}}
"#;
    for op in ["is", "eq"] {
        for (domain, fields, name, expected) in [
            ("Red", r#""seq""#, "seq", vec![9, 15]),
            ("Red", r#""seq","color""#, "seq", vec![9, 15]),
            ("Both", r#""serial""#, "serial", vec![3, 9, 15]),
        ] {
            let code = format!(
                "{}\nreturn n.{domain}:with_namespace(n:only{{{fields}}})",
                source.replace(":OP(", &format!(":{op}("))
            );
            fs::write(f.0.join("report.lua"), code).unwrap();
            let out: Value =
                serde_json::from_slice(&f.success(&["sql", "report.lua", "--json"]).stdout)
                    .unwrap();
            let sql = out["sql"].as_str().unwrap();
            let mut ids = db
                .prepare(sql)
                .unwrap()
                .query_map([], |r| {
                    if fields.contains("color") {
                        assert_eq!(r.get::<_, String>("color")?, "red");
                    }
                    r.get::<_, i64>(name)
                })
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            ids.sort_unstable();
            assert_eq!(ids, expected, "{op} {sql}");
        }
    }
}

#[test]
fn only_common_nested_case_requirements_survive_an_exhaustive_choice() {
    let f = Fixture::new();
    fs::write(
        f.0.join("lua/demo/model.lua"),
        r#"
local n = tq.namespace("radio")
tq.use(n)
tq.set_default_namespace(n)
n.Packet = tq.dimension{key=tq.Integer}
local P = n.Packet
P:declare("band", tq.value(tq.Integer, 3) | tq.value(tq.Integer, 8))
P:declare("strength", tq.Integer | nil)
P:declare("station", tq.String | nil)
local low = P:case{{P.strength:is(), "weak"}}
local high = P:case{{P.station:is(), "unknown"}, {P.strength:is(), "weak"}}
P.fault = P:case{{P.band:eq(3), low}, {P.band:eq(8), high}}
P.state = P:case{{P.fault:is_not(), -9}, default=P.band}
P.loose = P:case{{P.fault:is_not(), 6}, default=P.band}
P.partial = P:case{{P.band:eq(8), high}}
n.Clear = P:filter(P.fault:is())
n.Valid = P:filter(P.state:gt(0))
n.Any = P:filter(P.loose:gt(0))
n.Partial = P:filter(P.partial:is())
"#,
    )
    .unwrap();
    let field = |name, column: &str| {
        let out: Value =
            serde_json::from_slice(&f.success(&["inspect", name, "--json"]).stdout).unwrap();
        out["columns"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == column)
            .unwrap()["type"]["name"]
            .clone()
    };
    for name in ["radio.Clear", "radio.Valid"] {
        assert_eq!(field(name, "strength"), "Integer", "{name}");
        assert_eq!(field(name, "station"), field("radio.Packet", "station"));
    }
    for name in ["radio.Partial", "radio.Any"] {
        assert_eq!(field(name, "strength"), field("radio.Packet", "strength"));
    }
}

#[test]
fn ordered_case_results_prove_only_conditions_shared_by_every_possible_path() {
    let f = Fixture::new();
    fs::write(
        f.0.join("lua/demo/model.lua"),
        r#"
local n = tq.namespace("oven")
tq.use(n)
tq.set_default_namespace(n)
n.Probe = tq.dimension{key=tq.Integer}
local P = n.Probe
P:declare("heat", tq.Integer | nil)
P:declare("spare", n.Probe | nil)
P:declare("alarm", tq.Bool)
P.fault = P:case{{P.heat:is(), "offline"}}
P.signal = P:case{{P.fault:is_not(), -7}, default=4}
P.shared = P:case{{P.heat:is(), 4}, {P.alarm, -7}, default=4}
P.band = P:case{{P.heat:is(), 0}, {P.alarm, 1}, default=2}
n.NoFault = P:filter(P.fault:is())
n.Warm = P:filter(P.signal:gt(0))
n.Offline = P:filter(P.signal:eq(-7))
n.Online = P:filter(P.band:gt(0))
n.Ambiguous = P:filter(P.shared:gt(0))
n.Other = P:filter(P.spare.signal:gt(0))
"#,
    )
    .unwrap();
    let heat = |name| {
        let out: Value =
            serde_json::from_slice(&f.success(&["inspect", name, "--json"]).stdout).unwrap();
        out["columns"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "heat")
            .unwrap()["type"]["name"]
            .clone()
    };
    for name in ["oven.NoFault", "oven.Warm", "oven.Online"] {
        assert_eq!(heat(name), "Integer", "{name}");
    }
    assert_eq!(heat("oven.Offline"), "Null");
    assert_eq!(heat("oven.Ambiguous"), heat("oven.Probe"));
    assert_eq!(heat("oven.Other"), heat("oven.Probe"));
}

#[test]
fn typed_singletons_and_finite_ascii_case_maps_keep_their_literal_types() {
    let f = Fixture::new();
    fs::write(
        f.0.join("lua/demo/model.lua"),
        r#"
local n = tq.namespace("oven")
tq.use(n)
tq.set_default_namespace(n)
n.Switch = tq.dimension{key=tq.Integer}
local S = n.Switch
local function code(s) return tq.value(tq.String, s) end
S:declare("mode", code("AUTO"))
S:declare("source", code("ON") | code("On") | code("OFF") | nil)
S:declare("comment", tq.String)
S:declare("symbol", code("A") | code("Ö"))
S.folded = S.source:lower():as_type(code("on") | code("off") | nil)
S.restored = S.folded:upper()
S.open = S.comment:lower()
S.mixed = S.symbol:lower()
"#,
    )
    .unwrap();
    let out: Value =
        serde_json::from_slice(&f.success(&["inspect", "oven.Switch", "--json"]).stdout).unwrap();
    let variants = |name: &str| {
        let field = out["columns"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == name)
            .unwrap();
        let mut parts = field["type"]["name"]
            .as_str()
            .unwrap()
            .split(" | ")
            .collect::<Vec<_>>();
        parts.sort_unstable();
        parts
    };
    assert_eq!(variants("mode"), [r#""AUTO""#]);
    assert_eq!(variants("folded"), [r#""off""#, r#""on""#, "Null"]);
    assert_eq!(variants("restored"), [r#""OFF""#, r#""ON""#, "Null"]);
    assert_eq!(variants("open"), ["String"]);
    assert_eq!(variants("mixed"), ["String"]);
}

#[test]
fn named_predicate_preserves_same_fact_narrowing() {
    let f = Fixture::new();
    fs::write(
        f.0.join("lua/demo/model.lua"),
        r#"
local n = tq.namespace("lab")
tq.use(n)
tq.set_default_namespace(n)
n.Reading = tq.dimension{key=tq.Integer}
local R = n.Reading
R:declare("value", tq.Integer | nil)
R:declare("peer", R | nil)
R.measured = R.value:is_not()
R.absent = R.value:is()
R.known = R.measured
R.positive = R.known:and_(R.value:gt(0))
n.Valid = R:filter(R.measured)
n.Missing = R:filter(R.absent)
n.Positive = R:filter(R.positive)
n.Other = R:filter(R.peer.measured)
n.Either = R:filter(R.measured:or_(R.absent))
"#,
    )
    .unwrap();
    let field = |name| {
        let out: Value =
            serde_json::from_slice(&f.success(&["inspect", name, "--json"]).stdout).unwrap();
        out["columns"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "value")
            .unwrap()["type"]
            .clone()
    };
    let valid = field("lab.Valid");
    assert_eq!(valid["name"], "Integer", "{valid}");
    let absent = field("lab.Missing");
    assert_eq!(absent["name"], "Null", "{absent}");
    assert_eq!(field("lab.Positive")["name"], "Integer");
    let wide = field("lab.Reading");
    assert_ne!(wide, valid);
    assert_eq!(field("lab.Other")["name"], wide["name"]);
    assert_eq!(field("lab.Either")["name"], wide["name"]);
}
