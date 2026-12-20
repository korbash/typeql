//! A stored reference to one of several kinds, including value facts.
use super::*;

fn query(source: &str, display: &str) -> String {
    let model = Model::new(&[("model.lua", source), ("display.lua", display)]);
    assert_errors(&model.rebuild(), &[]);
    let output = model.command(&["sql", "display.lua"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

const DOCUMENTS: &str = r#"
local n=tq.namespace("archive")
local db=tq.namespace("sources")
tq.use(n)
tq.set_default_namespace(n)
n.Document=tq.dimension{key=tq.String}
local D=n.Document
D:declare("title",tq.String)
local d=D:materialized_as{database="fixture",table="DOCUMENTS"}
d.K=D.id.key[1]
d.TITLE=D.title
db.Documents=d
n.Page=tq.dimension{key=tq.product{ref=tq.String,seq=tq.String}}
local P=n.Page
"#;
const MIXED: &str = r#"n.Pending=tq.dimension{key=tq.String}
local w=n.Pending:materialized_as{database="fixture",table="PENDING"}
w.K=n.Pending.id.key[1]
db.Pending=w
n.Stub=n.Pending.id.key[1]:image{"code"}
n.Index=tq.one_of{D,n.Stub}
local I=n.Index
I.token=I:case{{I:is(D),D.id.key[1]},{I:is(n.Stub),n.Stub.code}}
I.token:guarantee{inverse=true}
I.state=I:case{{I:is(D),1},default=0}
I.text=I:case{{I:is(D),D.title}}
P:declare("document",I)
local p=P:materialized_as{database="fixture",table="PAGES",key={"REF","SEQ"}}
local row=p:row{REF=tq.String}
p.REF=P.id.key.ref
p.SEQ=P.id.key.seq
p[row.REF]=P.document.token
db.Pages=p
P:require_storage()
"#;
const PAGE_DISPLAY: &str = r#"
local n=tq.namespace("archive")
local row=n.Page:with_namespace(n)
local out=n.Page:with_namespace(tq.file_namespace("result"))
out.ref=row.id.key.ref
out.state=row.document:with_namespace(n).state
out.title=row.document:with_namespace(n).text
return out
"#;
fn pages() -> Value {
    json!([
        {"database":"fixture","name":"DOCUMENTS","fields":[{"name":"K","kind":"string"},{"name":"TITLE","kind":"string"}],"rows":[{"K":"first","TITLE":"Example"}]},
        {"database":"fixture","name":"PENDING","fields":[{"name":"K","kind":"string"}],"rows":[{"K":"second"},{"K":"first-extra"}]},
        {"database":"fixture","name":"PAGES","fields":[{"name":"REF","kind":"string"},{"name":"SEQ","kind":"string"}],"rows":[{"REF":"first","SEQ":"a"},{"REF":"first","SEQ":"b"},{"REF":"second","SEQ":"a"}]}
    ])
}
fn page_results() -> Value {
    json!([
        {"ref":"first","state":1,"title":"Example"},
        {"ref":"first","state":1,"title":"Example"},
        {"ref":"second","state":0,"title":null}
    ])
}

#[test]
fn a_guaranteed_case_recovers_a_union_of_a_base_and_a_scalar_image() {
    let source = format!("{DOCUMENTS}{MIXED}");
    let optional = source.replace(
        r#"P:declare("document",I)"#,
        r#"P:declare("document",I|nil)"#,
    );
    for model in [&source, &optional] {
        execute(&query(model, PAGE_DISPLAY), pages(), page_results());
    }
    let unchecked = source.replace("I.token:guarantee{inverse=true}", "");
    let model = Model::new(&[("model.lua", &unchecked)]);
    assert!(!model.rebuild()["errors"].as_array().unwrap().is_empty());
}

const STATES: &str = r#"
local parts=tq.one_of{D,P}
local code=parts:case{{parts:is(D),D.id.key[1]},{parts:is(P),P.id.key.ref}}
local states=code:image{"token"}
states.state=parts:case{{parts:is(D),1}}:max{by=code}:coalesce(0)
n.Index=states
P:declare("record",D|nil)
P:declare("document",n.Index)
local p=P:materialized_as{database="fixture",table="PAGES",key={"REF","SEQ"}}
local row=p:row{REF=tq.String}
p[row.REF]=P.record.id.key[1]
p[row.REF]=P.document.token
p.REF=P.id.key.ref
p.SEQ=P.id.key.seq
db.Pages=p
P:require_storage()
"#;
const STATE_DISPLAY: &str = r#"
local n=tq.namespace("archive")
local row=n.Page:with_namespace(n)
local out=n.Page:with_namespace(tq.file_namespace("result"))
out.ref=row.id.key.ref
out.state=row.document:with_namespace(n).state
out.title=row.record:with_namespace(n).title
return out
"#;

#[test]
fn the_whole_image_projection_decodes_as_the_reference_itself() {
    let source = format!("{DOCUMENTS}{STATES}");
    let display = STATE_DISPLAY;
    // A projection from a different image of String is not an identity here.
    let other = source.replace(
        r#"P:declare("document",n.Index)"#,
        r#"n.Other=D.id.key[1]:image{"other_token"}
P:declare("document",n.Other)"#,
    );
    let model = Model::new(&[("model.lua", &other)]);
    assert!(messages(&model.rebuild()["errors"]).any(|e| e.contains("нет обратной")));
    let direct = source.replace("=P.document.token", "=P.document");
    let optional = source.replace(
        r#"P:declare("document",n.Index)"#,
        r#"P:declare("document",n.Index|nil)"#,
    );
    for model in [&source, &direct, &optional] {
        let sql = query(model, display);
        execute(&sql, pages(), page_results());
        let mut more = pages();
        more[0]["rows"]
            .as_array_mut()
            .unwrap()
            .push(json!({"K":"second","TITLE":"Next"}));
        let mut expected = page_results();
        expected[2] = json!({"ref":"second","state":1,"title":"Next"});
        execute(&sql, more, expected);
    }
}

fn independent_image() -> (String, Value) {
    let source = format!("{DOCUMENTS}{STATES}")
        .replace(
            "local parts=tq.one_of{D,P}",
            r#"n.Link=tq.dimension{key=tq.String}
n.Link:declare("target",tq.String)
local links=n.Link:materialized_as{database="fixture",table="LINKS"}
links.K=n.Link.id.key[1]
links.N=n.Link.target
db.Links=links
local parts=tq.one_of{D,n.Link}"#,
        )
        .replace("parts:is(P),P.id.key.ref", "parts:is(n.Link),n.Link.target");
    let mut tables = pages();
    tables[1] = json!({"database":"fixture","name":"LINKS","fields":[{"name":"K","kind":"string"},{"name":"N","kind":"string"}],
        "rows":[{"K":"x","N":"second"},{"K":"y","N":"second"}]});
    (source, tables)
}

#[test]
fn an_optional_named_image_key_preserves_the_number_at_zero_and_absence_at_null() {
    let (source, mut tables) = independent_image();
    let source = source
        .replace(
            "key=tq.product{ref=tq.String,seq=tq.String}",
            "key=tq.String",
        )
        .replace(
            r#"P:declare("document",n.Index)"#,
            r#"P:declare("document",n.Index|nil)"#,
        )
        .replace(r#"key={"REF","SEQ"}"#, r#"key={"SEQ"}"#)
        .replace("row{REF=tq.String}", "row{REF=tq.String|nil}")
        .replace(
            "p.REF=P.id.key.ref\np.SEQ=P.id.key.seq",
            "p.SEQ=P.id.key[1]",
        );
    let display = STATE_DISPLAY.replace(
        "out.ref=row.id.key.ref",
        "out.page=row.id.key[1]\nout.ref=row.document:with_namespace(n).token",
    );
    // The logical guard cannot turn a nullable physical slot into
    // evidence of a mandatory value.
    let strict = source.replace(
        r#"P:declare("document",n.Index|nil)"#,
        r#"P:declare("document",n.Index)"#,
    );
    let invalid = Model::new(&[("model.lua", &strict)]);
    assert!(messages(&invalid.rebuild()["errors"])
        .any(|e| e.contains("восстановленное значение имеет тип Null | String")));
    let sql = query(&source, &display);
    tables[2]["rows"] =
        json!([{"REF":"first","SEQ":"p1"},{"REF":"second","SEQ":"p2"},{"SEQ":"p3"}]);
    let mut expected = json!([
        {"page":"p1","ref":"first","state":1,"title":"Example"},
        {"page":"p2","ref":"second","state":0,"title":null},
        {"page":"p3","ref":null,"state":null,"title":null}
    ]);
    execute(&sql, tables.clone(), expected.clone());
    tables[0]["rows"]
        .as_array_mut()
        .unwrap()
        .push(json!({"K":"second","TITLE":"Added"}));
    expected[1] = json!({"page":"p2","ref":"second","state":1,"title":"Added"});
    execute(&sql, tables, expected);
}

#[test]
fn an_independent_image_shares_presence_and_measure_but_not_the_missing_default() {
    let (source, mut tables) = independent_image();
    let source = source.replace("=P.document.token", "=P.document");
    let display = STATE_DISPLAY.replace("out.ref=row.id.key.ref", "out.ref=row.document");
    tables[2]["rows"]
        .as_array_mut()
        .unwrap()
        .push(json!({"REF":"absent","SEQ":"p"}));
    for status in [1, -1] {
        let model = source.replace("parts:is(D),1", &format!("parts:is(D),{status}"));
        let sql = query(&model, &display);
        assert_eq!(sql.matches(" JOIN ").count(), 2, "{sql}");
        execute(
            &sql,
            tables.clone(),
            json!([
                {"ref":"first","state":status,"title":"Example"},
                {"ref":"first","state":status,"title":"Example"},
                {"ref":"second","state":0,"title":null},
                {"ref":"absent","state":null,"title":null}
            ]),
        );
    }
}

#[test]
fn the_local_key_and_a_foreign_reference_can_share_a_column_in_either_order() {
    let source = format!(
        "{DOCUMENTS}{}",
        r#"
P:declare("document",D|nil)
local p=P:materialized_as{database="fixture",table="PAGES"}
local row=p:row{REF=tq.String}
p[row.REF]=P.document.id.key[1]
p.REF=P.id.key.ref
p.SEQ=P.id.key.seq
db.Pages=p
P:require_storage()
"#
    );
    let display = r#"
local n=tq.namespace("archive")
local row=n.Page:with_namespace(n)
local out=n.Page:with_namespace(tq.file_namespace("result"))
out.ref=row.id.key.ref
out.title=row.document:with_namespace(n).title
return out
"#;
    let reversed = source
        .replace("p[row.REF]=P.document.id.key[1]\n", "")
        .replace("db.Pages=p", "p[row.REF]=P.document.id.key[1]\ndb.Pages=p");
    assert_ne!(source, reversed);
    for model in [&source, &reversed] {
        execute(
            &query(model, display),
            pages(),
            json!([
                {"ref":"first","title":"Example"},{"ref":"first","title":"Example"},
                {"ref":"second","title":null}
            ]),
        );
        let single = model
            .replace(
                "key=tq.product{ref=tq.String,seq=tq.String}",
                "key=tq.String",
            )
            .replace("p.SEQ=P.id.key.seq", "")
            .replace(".id.key.ref", ".id.key[1]");
        let mut single_table = pages();
        single_table[2]["rows"].as_array_mut().unwrap().remove(1);
        execute(
            &query(&single, &display.replace(".id.key.ref", ".id.key[1]")),
            single_table,
            json!([{"ref":"first","title":"Example"},{"ref":"second","title":null}]),
        );
    }
}

#[test]
fn filtered_tuple_partitions_keep_the_fixed_role_and_kind_when_looking_up_a_field() {
    let source = r#"
local n=tq.namespace("archive")
local db=tq.namespace("sources")
tq.use(n)
tq.set_default_namespace(n)
local key=tq.product{zone=tq.value(tq.String,"north") | tq.value(tq.String,"south"),num=tq.Integer}
n.Print=tq.dimension{key=key}
n.Audio=tq.dimension{key=key}
local function branch(D,kind)
    D:declare("kind",tq.String)
    D:declare("title",tq.String)
    local function part(zone)
        local t=D:filter(D.id.key.zone:eq(zone)):materialized_as{database="fixture",table=zone.."_SHELF"}
        t.N=D.id.key.num
        t.KIND=D.kind
        t.TITLE=D.title
        t:with_inverse(function(r) return r:filter(r.KIND:eq(kind)) end)
        return t
    end
    db[kind.."South"]=part("south")
    return part("north")
end
db.Print=branch(n.Print,"print")
db.Audio=branch(n.Audio,"audio")
n.Index=tq.one_of{n.Print,n.Audio}
local I=n.Index
I.address=tq.tuple{zone=I.id.key.zone,num=I.id.key.num}
I.address:guarantee{inverse=true}
n.Line=tq.dimension{key=tq.Integer}
local L=n.Line
L:declare("item",I)
local t=L:materialized_as{database="fixture",table="LINES"}
t.K=L.id.key[1]
t.N=L.item.address.num
t.Z=L.item.address.zone
db.Lines=t
I.label=I.title
"#;
    let display = r#"
local n=tq.namespace("archive")
local row=n.Line:with_namespace(n)
local out=n.Line:with_namespace(tq.file_namespace("result"))
local target=row.item:with_namespace(n)
out.title=target.label
out.line=row.id.key[1]
out.num=target.address.num
return out
"#;
    let shelf = |name: &str, rows: Value| {
        json!({"database":"fixture","name":name,
        "fields":[{"name":"N","kind":"integer"},{"name":"KIND","kind":"string"},{"name":"TITLE","kind":"string"}],"rows":rows})
    };
    let tables = json!([
        shelf("north_SHELF",json!([{"N":7,"KIND":"audio","TITLE":"Music"},{"N":8,"KIND":"print","TITLE":"Guide"}])),
        shelf("south_SHELF",json!([{"N":7,"KIND":"print","TITLE":"Poems"},{"N":8,"KIND":"audio","TITLE":"Reading"}])),
        {"database":"fixture","name":"LINES","fields":[{"name":"K","kind":"integer"},{"name":"N","kind":"integer"},{"name":"Z","kind":"string"}],
        "rows":[{"K":1,"Z":"north","N":7},{"K":2,"Z":"south","N":7},{"K":3,"Z":"north","N":8},{"K":4,"Z":"south","N":8}]}
    ]);
    execute(
        &query(source, display),
        tables.clone(),
        json!([
            {"line":1,"num":7,"title":"Music"},{"line":2,"num":7,"title":"Poems"},
            {"line":3,"num":8,"title":"Guide"},{"line":4,"num":8,"title":"Reading"}
        ]),
    );

    let fixed = source
        .replace(r#"L:declare("item",I)"#, r#"L:declare("item",I | nil)"#)
        .replace(
            "t.Z=L.item.address.zone",
            r#"local r=t:row{K=tq.Integer}
t[r.K:literal("north")]=L.item.address.zone"#,
        );
    // Independent roots have a guarded literal as the discriminator.
    let separate = format!(
        "{}I.address:guarantee{}",
        r#"local n=tq.namespace("archive")
local db=tq.namespace("sources")
tq.use(n)
tq.set_default_namespace(n)
local function shelf(zone,kind)
    local D=tq.dimension{key=tq.Integer}
    n[zone..kind]=D
    D:declare("kind",tq.String)
    D:declare("title",tq.String)
    local t=D:materialized_as{database="fixture",table=zone.."_SHELF"}
    t.N=D.id.key[1]
    t.KIND=D.kind
    t.TITLE=D.title
    t:with_inverse(function(r) return r:filter(r.KIND:eq(kind)) end)
    db[zone..kind]=t
    D.zone=D.id.key[1]:literal(zone)
    return D
end
n.Index=tq.one_of{shelf("north","print"),shelf("north","audio"),shelf("south","print"),shelf("south","audio")}
local I=n.Index
I.address=tq.tuple{zone=I.zone,num=I.id.key[1]}
"#,
        fixed.split_once("I.address:guarantee").unwrap().1
    );
    let mut input = tables;
    input[1]["rows"]
        .as_array_mut()
        .unwrap()
        .push(json!({"N":9,"KIND":"audio","TITLE":"South only"}));
    input[2]["rows"] = json!([{"K":1,"N":7},{"K":2,"N":8},{"K":3,"N":9},{"K":4}]);
    for model in [&fixed, &separate] {
        let sql = query(model, &display.replace("out.num=target.address.num", ""));
        assert_eq!(sql.matches("LEFT JOIN ").count(), 2, "{sql}");
        assert!(!sql.contains("south_SHELF"), "{sql}");
        execute(
            &sql,
            input.clone(),
            json!([
                {"line":1,"title":"Music"},{"line":2,"title":"Guide"},
                {"line":3,"title":null},{"line":4,"title":null}
            ]),
        );
    }
}

// Part of the key space is supplied by the pages themselves. The aggregate
// decides which numbers are absent, before any lookup on the union.
#[test]
fn the_number_and_attributes_of_a_mixed_reference_reuse_its_matches() {
    let source = r#"
local n=tq.namespace("archive")
local db=tq.namespace("sources")
tq.use(n)
tq.set_default_namespace(n)
n.Document=tq.dimension{key=tq.String}
local D=n.Document
n.Author=tq.dimension{key=tq.String}
local A=n.Author
A:declare("title",tq.String)
local a=A:materialized_as{database="fixture",table="AUTHORS"}
a.K=A.id.key[1]
a.TITLE=A.title
db.Authors=a
D:declare("author",A|nil)
local d=D:materialized_as{database="fixture",table="DOCUMENTS"}
d.K=D.id.key[1]
d.TITLE=D.author.id.key[1]
db.Documents=d
n.Page=tq.dimension{key=tq.product{ref=tq.String,seq=tq.String}}
local P=n.Page
local known=D:count{by=D.id.key[1]}
local unknown=P:filter(known:at(P.id.key.ref):coalesce(0):eq(0))
n.Stub=unknown.id.key.ref:image()
n.Index=tq.one_of{D,n.Stub}
local I=n.Index
I.token=I:case{{I:is(D),D.id.key[1]},{I:is(n.Stub),n.Stub.id.key[1]}}
I.token:guarantee{inverse=true}
I.state=I:case{{I:is(D),1},default=0}
P:declare("document",I)
local p=P:materialized_as{database="fixture",table="PAGES",key={"REF","SEQ"}}
local row=p:row{REF=tq.String}
p.REF=P.id.key.ref
p.SEQ=P.id.key.seq
p[row.REF]=P.document.token
db.Pages=p
P:require_storage()
"#;
    let display = r#"
local n=tq.namespace("archive")
local row=n.Page:with_namespace(n)
local out=n.Page:with_namespace(tq.file_namespace("result"))
out.ref=row.document:with_namespace(n).token
out.state=row.document:with_namespace(n).state
out.title=row.document:with_namespace(n).author:with_namespace(n).title
return out
"#;
    let mut tables = pages();
    tables[1] = json!({
        "database":"fixture", "name":"AUTHORS",
        "fields":[{"name":"K","kind":"string"},{"name":"TITLE","kind":"string"}],
        "rows":[{"K":"Example","TITLE":"Example"}]
    });
    let number = r#"
local n=tq.namespace("archive")
local row=n.Page:with_namespace(n)
local out=n.Page:with_namespace(tq.file_namespace("result"))
out.ref=row.document:with_namespace(n).token
return out
"#;
    let sql = query(source, number);
    execute(&sql, tables.clone(), json!([{"ref":"first"},{"ref":"first"},{"ref":"second"}]));
    assert!(sql.matches(" JOIN ").count() <= 3, "{sql}");

    let sql = query(source, display);
    execute(&sql, tables.clone(), page_results());
    assert!(sql.matches(" JOIN ").count() <= 4, "{sql}");
    tables[1]["rows"] = json!([]);
    let mut missing = page_results();
    missing[0]["title"] = Value::Null;
    missing[1]["title"] = Value::Null;
    execute(&sql, tables, missing);
    assert_eq!(sql.matches("LEFT JOIN \"authors\"").count(), 1, "{sql}");
}
