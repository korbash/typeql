//! Reading just the scalar projection of an image through another binding.
use super::*;
use rusqlite::Connection;

const MODEL: &str = r#"
local src=tq.namespace("sensor")
local data=tq.namespace("storage")
local r=tq.namespace("readings")

local function branch(name,tableName)
    src[name]=tq.dimension{key=tq.Integer}
    local s=src[name]:with_namespace(src)
    s:declare("code",tq.String|nil)
    s:declare("channel",tq.Integer)
    local t=src[name]:materialized_as{database="main",table=tableName}
    t.SEQ=s.id.key[1]
    t.CODE=s.code
    t.CHANNEL=s.channel
    EXTRA
    data[name]=t
    return s
end

local observed=branch("Events","EVENTS")
local future=branch("External","OTHER")
local all=tq.one_of{src.Events,src.External}
local keys=all:case{
    {all:is(src.Events),observed.code},
    {all:is(src.External),future.code},
}
local image=keys:image{"token"}
image.ntimes=keys:count{by=keys}
r:with_fields_in(r).Keys=image

r.Line=tq.dimension{key=tq.Integer}
local line=r.Line:with_namespace(r)
line:declare("channel",tq.Integer)
line:declare("ref",r.Keys|nil)
local t=r.Line:materialized_as{database="main",table="EVENTS"}
t.SEQ=line.id.key[1]
t.CHANNEL=line.channel
t.CODE=line.ref
t:with_inverse(function(row) return row:filter(row.CHANNEL:eq(1)) end)
data.Lines=t
local out=r.Line:with_namespace(tq.file_namespace("probe"))
out.seqno=line.id.key[1]
out.projection=line.ref:with_namespace(r).FIELD
return out
"#;

fn query(extra: &str, field: &str) -> String {
    compile(MODEL, extra, field)
}

fn compile(model: &str, extra: &str, field: &str) -> String {
    let source = model.replace("EXTRA", extra).replace("FIELD", field);
    let model = Model::new(&[("report.lua", &source)]);
    let output = model.command(&["sql", "report.lua"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn seeded(with_external: bool) -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE EVENTS(SEQ INTEGER, CODE TEXT, CHANNEL INTEGER);
         INSERT INTO EVENTS VALUES (1,'07',1),(2,'07',1),(3,'7',1),(4,NULL,1),(5,'77',2);",
    )
    .unwrap();
    if with_external {
        db.execute_batch(
            "CREATE TABLE OTHER(SEQ INTEGER, CODE TEXT, CHANNEL INTEGER);
                          INSERT INTO OTHER VALUES (1,'07',2),(2,'07',2);",
        )
        .unwrap();
    }
    db
}

fn run<T: rusqlite::types::FromSql + Ord>(sql: &str, with_external: bool) -> Vec<(i64, Option<T>)> {
    let db = seeded(with_external);
    let mut rows = db
        .prepare(sql)
        .unwrap()
        .query_map([], |r| Ok((r.get("seqno")?, r.get("projection")?)))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    rows.sort();
    rows
}

#[test]
fn covered_non_null_keys_keep_repeated_and_absent_values_without_reading_the_union() {
    for filter in [
        "",
        "t:with_inverse(function(row) return row:filter(row.CODE:is_not()) end)",
        "t:with_inverse(function(row) return row:filter(row.CHANNEL:eq(1)) end)",
    ] {
        let sql = query(filter, "token");
        assert!(!sql.contains("OTHER") && !sql.contains(" JOIN "), "{sql}");
        assert_eq!(
            run::<String>(&sql, false),
            vec![
                (1, Some("07".into())),
                (2, Some("07".into())),
                (3, Some("7".into())),
                (4, None),
            ],
            "{sql}"
        );
    }
}

#[test]
fn narrower_input_does_not_cover_a_non_null_code_on_the_same_physical_table() {
    let sql = query(
        "t:with_inverse(function(row) return row:filter(row.CHANNEL:eq(2)) end)",
        "token",
    );
    assert!(sql.contains("OTHER"), "{sql}");
    assert_eq!(
        run::<String>(&sql, true),
        vec![
            (1, Some("07".into())),
            (2, Some("07".into())),
            (3, None),
            (4, None),
        ],
        "{sql}"
    );
}

#[test]
fn an_aggregate_still_reads_all_image_inputs() {
    let sql = query("", "ntimes");
    assert!(sql.contains("OTHER") && sql.contains("GROUP BY"), "{sql}");
    assert_eq!(
        run::<i64>(&sql, true),
        vec![(1, Some(4)), (2, Some(4)), (3, Some(1)), (4, None)],
        "{sql}"
    );
}

#[test]
fn same_column_name_on_an_independent_input_is_not_evidence() {
    let source = MODEL.replace(
        "branch(\"Events\",\"EVENTS\")",
        "branch(\"Events\",\"ARCHIVE\")",
    );
    let sql = compile(&source, "", "token");
    assert!(sql.contains("ARCHIVE") && sql.contains("OTHER"), "{sql}");
}

#[test]
fn changing_the_key_formula_requires_membership_even_on_the_same_scan() {
    let source = MODEL.replace("observed.code}", "observed.code:lower()}");
    let sql = compile(&source, "", "token");
    assert!(sql.contains("OTHER") && sql.contains("LOWER"), "{sql}");
}

#[test]
fn a_direct_inverse_of_the_image_key_proves_presence_only_on_a_contributing_input() {
    let source = MODEL.replace("r.Keys|nil", "tq.String|nil").replace(
        "line.ref:with_namespace(r).FIELD",
        "r.Keys:with_namespace(r).token:inverse(line.ref):with_namespace(r).FIELD",
    );
    let sql = compile(&source, "", "token");
    assert!(!sql.contains("OTHER") && !sql.contains(" JOIN "), "{sql}");
    assert_eq!(
        run::<String>(&sql, false),
        vec![
            (1, Some("07".into())),
            (2, Some("07".into())),
            (3, Some("7".into())),
            (4, None)
        ],
        "{sql}"
    );
    let sql = compile(
        &source,
        "t:with_inverse(function(row) return row:filter(row.CHANNEL:eq(2)) end)",
        "token",
    );
    assert!(sql.contains("OTHER"), "{sql}");
    assert_eq!(
        run::<String>(&sql, true),
        vec![
            (1, Some("07".into())),
            (2, Some("07".into())),
            (3, None),
            (4, None)
        ],
        "{sql}"
    );
    let sql = compile(&source, "", "ntimes");
    assert_eq!(
        run::<i64>(&sql, true),
        vec![(1, Some(4)), (2, Some(4)), (3, Some(1)), (4, None)],
        "{sql}"
    );
}

#[test]
fn an_independent_guarantee_check_recomputes_membership_and_reports_duplicates() {
    let source = format!(
        r#"{}
local out=src.Events:with_namespace(tq.file_namespace("probe"))
out.projection=r.Keys:with_namespace(r).token:inverse(observed.code):with_namespace(r).token:coalesce("missing")
out.projection:guarantee{{inverse=true}}
return out"#,
        MODEL.split_once("r.Line=").unwrap().0.replace("EXTRA", "")
    );
    let model = Model::new(&[("report.lua", &source)]);
    let output = model.command(&["data-tests"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let catalog: Value = serde_json::from_slice(&output.stdout).unwrap();
    let test = catalog
        .as_array()
        .unwrap()
        .iter()
        .find(|test| {
            test["check"] == "unique"
                && test["subject"]
                    .as_str()
                    .is_some_and(|s| s.ends_with(".projection"))
        })
        .unwrap();
    assert_eq!(test["outcome"], "query", "{test}");
    let sql = test["sql"].as_str().unwrap();
    assert!(sql.contains("OTHER"), "{sql}");
    let db = seeded(true);
    let errors = db
        .prepare(sql)
        .unwrap()
        .query_map([], |row| {
            Ok((
                row.get::<_, bool>("missing")?,
                row.get::<_, i64>("occurrences")?,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(errors, vec![(false, 2)], "{sql}");
}

#[test]
fn integer_keys_need_neither_a_profile_nor_a_conversion() {
    let source = MODEL.replace("tq.String|nil", "tq.Integer|nil");
    let sql = compile(&source, "", "token");
    assert!(!sql.contains("OTHER") && !sql.contains(" JOIN "), "{sql}");
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE EVENTS(SEQ INTEGER, CODE INTEGER, CHANNEL INTEGER);
         INSERT INTO EVENTS VALUES (1,0,1),(2,-1,1),(3,-2,1),(4,NULL,1),(5,33,2);",
    )
    .unwrap();
    let mut keys = db
        .prepare(&sql)
        .unwrap()
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>("seqno")?,
                row.get::<_, Option<i64>>("projection")?,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    keys.sort();
    assert_eq!(
        keys,
        vec![(1, Some(0)), (2, Some(-1)), (3, Some(-2)), (4, None)],
        "{sql}"
    );
}

#[test]
fn explicit_membership_in_a_contributing_image_preserves_the_null_test() {
    let source = MODEL
        .replace("r.Keys|nil", "tq.String|nil")
        .replace("line.ref:with_namespace(r).FIELD", "line.ref:is(r.Keys)");
    let sql = compile(&source, "", "");
    assert!(!sql.contains("OTHER") && !sql.contains(" JOIN "), "{sql}");
    assert_eq!(
        run::<bool>(&sql, false),
        vec![
            (1, Some(true)),
            (2, Some(true)),
            (3, Some(true)),
            (4, Some(false))
        ],
        "{sql}"
    );
}

#[test]
fn a_checked_scalar_image_reference_uses_the_row_already_found() {
    let source = r#"
local n=tq.namespace("signals")
n.Sample=tq.dimension{key=tq.Integer}
local s=n.Sample:with_namespace(n)
s:declare("reported",tq.String|nil)
s:declare("requested",tq.String|nil)
local t=n.Sample:materialized_as{database="main",table="SAMPLES"}
t.K=s.id.key[1]
t.TAG=s.reported
t.PROBE=s.requested
n.Input=t
local tags=s.reported:image{"name"}
tags.label=tags.name:lower()
tags.frequency=s.reported:count{by=s.reported}
n:with_fields_in(n).Tags=tags
s.selected=s:case{{s.requested:is(n.Tags),s.requested}}
local selected=s.selected:with_namespace(n)
local out=n.Sample:with_namespace(tq.file_namespace("result"))
out.seq=s.id.key[1]
out.selected=s.selected
out.name=selected.name
out.label=selected.label
out.frequency=selected.frequency
return out
"#;
    let sql = compile(source, "", "");
    assert_eq!(sql.matches(" JOIN ").count(), 1, "{sql}");
    let fixture = json!({
        "tables":[{"database":"main","name":"SAMPLES","fields":[
            {"name":"K","kind":"integer"},{"name":"TAG","kind":"string"},
            {"name":"PROBE","kind":"string"}],
            "rows":[{"K":1,"TAG":"A","PROBE":"A"},{"K":2,"TAG":"A","PROBE":null},
                    {"K":3,"TAG":null,"PROBE":"a"},{"K":4,"TAG":"","PROBE":"A"},
                    {"K":5,"TAG":null,"PROBE":""}]}],
        "queries":[{"name":"checked_image","sql":sql,"parameters":[],"expected":[
            {"seq":1,"selected":"A","name":"A","label":"a","frequency":2},
            {"seq":2,"selected":null,"name":null,"label":null,"frequency":null},
            {"seq":3,"selected":null,"name":null,"label":null,"frequency":null},
            {"seq":4,"selected":"A","name":"A","label":"a","frequency":2},
            {"seq":5,"selected":"","name":"","label":"","frequency":1}
        ]}]
    });
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn image_membership_compares_facts_not_their_payloads() {
    let source = r#"
local n=tq.namespace("sensor")
tq.use(n)
tq.set_default_namespace(n)
n.Event=tq.dimension{key=tq.String}
local E=n.Event
E:declare("tick",tq.Integer)
local t=E:materialized_as{database="main",table="Events"}
t.K=E.id.key[1]
t.TICK=E.tick
n.Events=t
local g=tq.tuple{ref=E.id.key[1],started=E.tick}
n.Groups=g:image()
n.Codes=E.id.key[1]:image()
n.All=tq.one_of{E,n.Groups}
local A=n.All
A.moment=A:case{{A:is(E),E.tick},{A:is(n.Groups),n.Groups.started}}
local out=n.Event:with_namespace(tq.file_namespace("probe"))
out.code=E.moment
out.nominal=E:is(n.Codes)
out.scalar=E.id.key[1]:is(n.Codes)
out.object=E:is(n.Groups)
out.primitive=E.tick:is(n.Groups)
out.member=g:is(n.Groups)
return out
"#;
    let query = compile(source, "", "");
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(
        "CREATE TABLE Events(K TEXT, TICK INTEGER); INSERT INTO Events VALUES ('7',42),('007',42)",
    )
    .unwrap();
    let mut statement = db.prepare(&query).unwrap();
    let rows = statement
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>("code")?,
                r.get::<_, bool>("nominal")?,
                r.get::<_, bool>("scalar")?,
                r.get::<_, bool>("object")?,
                r.get::<_, bool>("primitive")?,
                r.get::<_, bool>("member")?,
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(
        rows,
        vec![(42, false, true, false, false, true); 2],
        "{query}"
    );
}

#[test]
fn the_same_slice_can_cover_a_column_without_merging_unrelated_fields() {
    // The two bindings deliberately disagree on the nullability of another
    // slot. The physical code still witnesses membership on every line.
    let source = MODEL.replace(
        "line:declare(\"channel\",tq.Integer)",
        "line:declare(\"channel\",tq.Integer|nil)",
    );
    let sql = compile(&source, "", "token");
    assert!(
        !sql.contains("OTHER") && !sql.contains(" JOIN ") && !sql.contains("UNION"),
        "{sql}"
    );
    assert_eq!(
        run::<String>(&sql, false),
        vec![
            (1, Some("07".into())),
            (2, Some("07".into())),
            (3, Some("7".into())),
            (4, None)
        ],
        "{sql}"
    );
    let narrow = compile(
        &source,
        "t:with_inverse(function(row) return row:filter(row.CHANNEL:eq(2)) end)",
        "token",
    );
    assert!(narrow.contains("OTHER"), "{narrow}");
    assert_eq!(run::<String>(&narrow, true)[2], (3, None));
}

#[test]
fn the_witness_scan_must_not_discard_a_different_null_row_key() {
    let source = MODEL.replace("t.SEQ=line.id.key[1]", "t.OTHER_KEY=line.id.key[1]");
    let sql = compile(&source, "", "token");
    assert!(sql.contains("OTHER"), "{sql}");
    let db = seeded(true);
    db.execute_batch(
        "ALTER TABLE EVENTS ADD COLUMN OTHER_KEY INTEGER;
         INSERT INTO EVENTS VALUES(NULL,'orphan',1,99)",
    )
    .unwrap();
    let value = db
        .query_row(&sql, [], |row| row.get::<_, Option<String>>("projection"))
        .unwrap();
    assert_eq!(value, None, "{sql}");
}

#[test]
fn secondary_reader_of_stored_current_keeps_image_number_local() {
    let source = r#"
local n=tq.namespace("sensor")
local db=tq.namespace("inputs")
tq.use(n)
tq.set_default_namespace(n)
local H=tq.history{id=tq.Integer,revision=tq.Integer}
local V=H(1)
V:declare("code",tq.String|nil)
V:declare("channel",tq.Integer)
n.Events=tq.one_of{V,H("deleted")}
n.Live=n.Events:current()
local L=n.Live
local t=L:materialized_as{database="main",table="EVENTS"}
t.SEQ=L.id.key[1]
t.CODE=L.code
t.CHANNEL=L.channel
db.Live=t
n.External=tq.dimension{key=tq.String}
local A=n.External
local s=A:materialized_as{database="main",table="OTHER"}
s.K=A.id.key[1]
db.External=s
local all=tq.one_of{L,A}
local code=all:case{{all:is(L),L.code},{all:is(A),A.id.key[1]}}
n.Keys=code:image{"token"}
n.Line=tq.dimension{key=tq.Integer}
local R=n.Line
R:declare("channel",tq.Integer|nil)
R:declare("ref",n.Keys|nil)
local f=R:materialized_as{database="main",table="EVENTS"}
f.SEQ=R.id.key[1]
f.CHANNEL=R.channel
f.CODE=R.ref
db.Lines=f
local out=n.Line:with_namespace(tq.file_namespace("probe"))
out.seqno=R.id.key[1]
out.projection=R.ref.token
return out
"#;
    let sql = compile(source, "", "");
    assert!(
        !sql.contains("OTHER") && !sql.contains(" JOIN ") && !sql.contains("UNION"),
        "{sql}"
    );
    assert_eq!(
        run::<String>(&sql, false),
        vec![
            (1, Some("07".into())),
            (2, Some("07".into())),
            (3, Some("7".into())),
            (4, None),
            (5, Some("77".into())),
        ],
        "{sql}"
    );
}
