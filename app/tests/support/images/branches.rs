use super::*;

fn check_rows(source: &str, tables: &Value, expected: Value) -> Value {
    let model = Model::new(&[("model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let query = aggregate_sql(&model, "model.lua");
    assert_eq!(
        sql_execution::check(
            &json!({
                "tables":tables,
                "queries":[{
                    "name":"image across sources", "sql":query["sql"],
                    "parameters":query["parameters"], "expected":expected
                }]
            }),
            false
        ),
        1
    );
    query["result_columns"].clone()
}

#[test]
fn integer_rounding_before_a_shared_image_keeps_the_key_type() {
    let source = r#"
local n=tq.namespace("sensor")
tq.use(n)
tq.set_default_namespace(n)
n.Event=tq.dimension{key=tq.Integer}
n.Log=tq.dimension{key=tq.Integer}
local E,L=n.Event,n.Log
E:declare("ticket",tq.Integer)
L:declare("raw",tq.String)
local t=E:materialized_as{database="main",table="Events"}
t.K=E.id.key[1]
t.N=E.ticket
n.Events=t
local u=L:materialized_as{database="main",table="Logs"}
u.K=L.id.key[1]
u.R=L.raw
n.Logs=u
E.pair=tq.tuple{group="one",num=E.ticket}
L.pair=tq.tuple{group="one",num=L.raw:to_number():floor()}
local A=tq.one_of{E,L}
n.Input=A:case{{A:is(E),E.pair},{A:is(L),L.pair}}:image()
local P=n.Input
local o=P:with_namespace(tq.file_namespace("probe"))
o.num=P.num
return o
"#;
    let tables = json!([
        {"database":"main", "name":"Events",
         "fields":[{"name":"K","kind":"integer"},{"name":"N","kind":"integer"}],
         "rows":[{"K":1,"N":2}]},
        {"database":"main", "name":"Logs",
         "fields":[{"name":"K","kind":"integer"},{"name":"R","kind":"string"}],
         "rows":[{"K":1,"R":"2.0"},{"K":2,"R":"-1.6"},{"K":3,"R":"1.21"},{"K":4,"R":"bad"}]}
    ]);
    for (operation, dtype, numbers) in [
        ("floor()", "Integer", json!([2, -2, 1, null])),
        ("ceil()", "Integer", json!([2, -1, null])),
        ("round()", "Integer", json!([2, -2, 1, null])),
        ("round(1)", "Number", json!([2, -1.6, 1.2, null])),
        ("round(L.id.key[1])", "Number", json!([2, -1.6, 1.21, null])),
    ] {
        let columns = check_rows(
            &source.replace("floor()", operation),
            &tables,
            numbers
                .as_array()
                .unwrap()
                .iter()
                .map(|n| json!({"num":n}))
                .collect(),
        );
        assert_eq!(
            columns,
            json!([{"name":"num","type":dtype,"nullable":true}]),
            "{operation}"
        );
    }
    let mut large = tables;
    large[1]["rows"] = json!([
        {"K":1,"R":"9007199254740993.1"},
        {"K":2,"R":"-2.00000000000000001"},
        {"K":3,"R":"0.000000000000000000000000000000000000000000000001"}
    ]);
    check_rows(
        source,
        &large,
        json!([{"num":2},{"num":9007199254740993_i64},{"num":-3},{"num":0}]),
    );
    check_rows(
        &source.replace("floor()", "ceil()"),
        &large,
        json!([{"num":2},{"num":9007199254740994_i64},{"num":-2},{"num":1}]),
    );
}

#[test]
fn nested_nominal_unions_classify_by_type_before_grouping_equal_numbers() {
    let source = r#"
local n=tq.namespace("sensor")
local db=tq.namespace("db")
tq.use(n)
tq.set_default_namespace(n)
local function sensor(name)
  n[name]=tq.dimension{key=tq.Integer}
  local E=n[name]
  local t=E:materialized_as{database="main",table=name}
  t.K=E.id.key[1]
  db[name]=t
  return E
end
local function series(prefix,count)
  local items={}
  for i=1,count do items[i]=sensor(prefix..i) end
  return tq.one_of(items)
end
n.Cloud=series("Cloud",9)
n.Edge=series("Edge",3)
local A,B,C=n.Cloud,n.Edge,sensor("Test")
A.packet=tq.tuple{zone="c",seq=A.id.key[1]}
B.packet=tq.tuple{zone="e",seq=B.id.key[1]}
C.packet=tq.tuple{zone="t",seq=C.id.key[1]}
n.All=tq.one_of{A,B,C}
local S=n.All
local key=S:case{{S:is(A),A.packet},{S:is(B),B.packet},{S:is(C),C.packet}}
n.Packets=key:image()
local a=n.Packets
local o=a:with_namespace(tq.file_namespace())
o.zone=a.zone
o.seq=a.seq
return o
"#;
    let mut tables = Vec::new();
    for (name, count) in [("Cloud", 9), ("Edge", 3), ("Test", 1)] {
        for i in 1..=count {
            let table = if count == 1 {
                name.to_owned()
            } else {
                format!("{name}{i}")
            };
            tables.push(json!({
                "database":"main","name":table,
                "fields":[{"name":"K","kind":"integer"}],"rows":[{"K":7}]
            }));
        }
    }
    let tables = Value::Array(tables);
    check_rows(
        source,
        &tables,
        json!([{"zone":"c","seq":7},{"zone":"e","seq":7},{"zone":"t","seq":7}]),
    );
    let (setup, _) = source.split_once("local key=").unwrap();
    let report = r#"
local o=S:with_namespace(tq.file_namespace())
o.cloud=S:is(A)
o.outside=S:is_not(B)
return o
"#;
    let mut expected = vec![json!({"cloud":true,"outside":true}); 9];
    expected.extend(vec![json!({"cloud":false,"outside":false}); 3]);
    expected.push(json!({"cloud":false,"outside":true}));
    check_rows(&format!("{setup}{report}"), &tables, Value::Array(expected));
}

#[test]
fn a_filtered_arm_of_a_union_still_checks_membership_on_the_row() {
    let source = r#"
local n=tq.namespace("sensor")
tq.use(n)
tq.set_default_namespace(n)
n.Event=tq.dimension{key=tq.Integer}
n.Log=tq.dimension{key=tq.Integer}
local E,L=n.Event,n.Log
local t=E:materialized_as{database="main",table="Events"}
t.K=E.id.key[1]
n.Events=t
local u=L:materialized_as{database="main",table="Logs"}
u.K=L.id.key[1]
n.Logs=u
n.All=tq.one_of{E,L}
local all=n.All
local allowed=tq.one_of{E:filter(E.id.key[1]:gt(1)),L}
local o=all:with_namespace(tq.file_namespace())
o.num=all.id.key[1]
o.allowed=all:is(allowed)
return o
"#;
    check_rows(
        source,
        &json!([
            {"database":"main", "name":"Events","fields":[{"name":"K","kind":"integer"}],
             "rows":[{"K":1},{"K":2}]},
            {"database":"main", "name":"Logs","fields":[{"name":"K","kind":"integer"}],
             "rows":[{"K":1}]}
        ]),
        json!([{"num":1,"allowed":false},{"num":2,"allowed":true},{"num":1,"allowed":true}]),
    );
}
