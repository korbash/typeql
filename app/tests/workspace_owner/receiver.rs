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
n.Sample = tq.dimension()
local S = n.Sample:with_namespace(n)
S:declare("seq", tq.String, {inverse=true})
S:declare("bin", tq.String)
S:declare("n", tq.Integer)
local t = n.Sample:materialized_as{database="main", table="samples", key={"seq"}}
t.seq = S.seq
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
fn named_predicate_preserves_same_fact_narrowing() {
    let f = Fixture::new();
    fs::write(
        f.0.join("lua/demo/model.lua"),
        r#"
local n = tq.namespace("lab")
tq.use(n)
tq.set_default_namespace(n)
n.Reading = tq.dimension()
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
