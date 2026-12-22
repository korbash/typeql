//! Rules of the SQL planner checked on the rows a query returns (and, for
//! the DAG of a formula, on the size of its SQL).
use super::*;

#[path = "planner_populations.rs"]
mod planner_populations;

#[test]
fn saved_conformance_sql_uses_only_verified_expression_forms() {
    let suite = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .join("spec/snowflake_conformance");
    let cases: Value =
        serde_json::from_slice(&fs::read(suite.join("cases.json")).unwrap()).unwrap();
    let cases = cases.as_object().unwrap();
    for required in [
        "05_union_numeric_widen",
        "05b_numeric_text",
        "22_int_vs_to_number",
        "31_number_to_string_canon",
        "32_mixed_display_decimal",
        "35_tuple_number_component",
        "36_scalar_number_image",
        "51_year_to_number",
        "52_tuple_json_display",
    ] {
        assert!(
            cases.contains_key(required),
            "missing conformance regression {required}"
        );
    }
    for name in cases.keys() {
        let model_name = cases[name]["model"].as_str().unwrap_or(name);
        let files = [
            (
                "demo/model.lua",
                fs::read_to_string(suite.join("models").join(format!("{model_name}.lua"))).unwrap(),
            ),
            (
                "support.lua",
                fs::read_to_string(suite.join("support.lua")).unwrap(),
            ),
            (
                "probe_rows.lua",
                fs::read_to_string(suite.join("probe_rows.lua")).unwrap(),
            ),
        ];
        let borrowed = files
            .iter()
            .map(|(path, source)| (*path, source.as_str()))
            .collect::<Vec<_>>();
        let model = Model::new(&borrowed);
        let output = model.command(&["sql", "demo/model.lua"]);
        assert!(
            output.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        sql_execution::validate_verified_query(std::str::from_utf8(&output.stdout).unwrap());
    }
}

#[test]
fn numeric_native_casts_keep_rows() {
    for count in [25, 50, 100] {
        let mut source = String::from("local out=Deal:with_namespace(O)\n");
        for i in 1..=count {
            source.push_str(&format!("out.c{i}=tq.tuple(deal.amt/2,{i})\n"));
        }
        source.push_str("return out\n");
        let sql = sql_of(&source);
        sql_execution::validate_verified_query(&sql);
        let expected = (1..=7)
            .map(|id| {
                let mut row = serde_json::Map::new();
                for i in 1..=count {
                    row.insert(format!("c{i}"), json!(format!("[{},{}]", id * 5, i)));
                }
                Value::Object(row)
            })
            .collect::<Vec<_>>();
        assert_eq!(
            sql_execution::check(
                &json!({"tables":[],"queries":[{"name":"shared native numeric text","sql":sql,"selector":true,"parameters":[],"expected":expected}]}),
                false
            ),
            1
        );
    }
    rows(
        r#"
local D,d=base('MeanFormatting',tq.Integer,{k=tq.Integer,x=tq.Integer},{
 {ID=1,K=1,X=1},{ID=2,K=1,X=2},{ID=3,K=2,X=3},{ID=4,K=2,X=4}})
local I=d.k:image{'key'}
I.n=d.x:avg{by=d.k}:to_string()
I.mx=(d.x/2):to_string():max{by=d.k}
return I
"#,
        json!([{"key":1,"n":"1.5","mx":"1"},{"key":2,"n":"3.5","mx":"2"}]),
    );
}

/// Users, bots and deals whose actor is a user or a bot.
const MODEL: &str = r#"

local s,dwh=tq.namespace('s'),tq.namespace('dwh')
tq.use(s)
tq.set_default_namespace(s)
local function base(name, id, props, rows)
  s[name]=tq.dimension{key=id}
  local D=s[name]
  local v=D:with_namespace(s)
  v.identifier=v.id.key[1]
  local t=tq.catalog{schema=D,rows=rows}
  t.ID=v.id.key[1]
  local names={}
  for k in pairs(props) do names[#names+1]=k end
  table.sort(names)
  for _,f in ipairs(names) do v:declare(f,props[f]); t[f:upper()]=v[f] end
  dwh[name:upper()]=t
  v:require_storage{from={dwh[name:upper()]}}
  return D,v
end
local User,user=base('User',tq.Integer,{name=tq.String},{{ID=42,NAME='u'},{ID=7,NAME='v'}})
local Bot,bot=base('Bot',tq.Integer,{name=tq.String},{{ID=42,NAME='b'},{ID=8,NAME='c'}})
local Deal,deal=base('Deal',tq.Integer,{aid=tq.Integer|nil,isu=tq.Bool|nil,amt=tq.Integer|nil},{
  {ID=1,AID=42,ISU=true,AMT=10},{ID=2,AID=42,ISU=false,AMT=20},{ID=3,AID=42,ISU=false,AMT=30},
  {ID=4,AID=7,ISU=true,AMT=40},{ID=5,AID=99,ISU=true,AMT=50},{ID=6,ISU=false,AMT=60},{ID=7,AID=8,AMT=70}})
local ref=deal.isu:choose(user.id.key[1]:inverse(deal.aid),bot.id.key[1]:inverse(deal.aid))
s.Actor=tq.one_of{User,Bot}
local A=s.Actor
local O=tq.file_namespace('output')
"#;

fn actor_id(kind: &str, key: i64) -> String {
    format!(r#"{{"type":{{"@base":["s","{kind}"]}},"key":[{key}]}}"#)
}

fn sql_of(body: &str) -> String {
    let source = format!("{MODEL}{body}");
    let model = Model::new(&[("demo/model.lua", source.as_str())]);
    assert_errors(&model.rebuild(), &[]);
    let packet = json!({"selector":{"path":model.0.join("demo/model.lua")}});
    let query = model.rpc(
        "typeql/explorer",
        json!({"args":["--compile",packet.to_string()]}),
    );
    query["sql"].as_str().expect("SQL document").to_owned()
}

fn rows(body: &str, expected: Value) {
    assert_sql_rows(&sql_of(body), expected);
}

fn assert_sql_rows(sql: &str, expected: Value) {
    assert_eq!(
        sql_execution::check(
            &json!({"tables": [], "queries": [{"name": "planner rule", "sql": sql, "selector": true,
                "parameters": [], "expected": expected}]}),
            false
        ),
        1,
        "{sql}"
    );
}

const NULL_UNION: &str = r#"
local Svc,svc=base('Svc',tq.String,{},{{ID='s1'}})
s.X=tq.one_of{User,Bot,Svc}
local X=s.X
local out=X:with_namespace(O)
local k=X:case{{X:is(User),user.id.key[1]},{X:is(Bot),bot.id.key[1]}}
"#;

#[test]
fn fallible_filter_chains_keep_one_result_per_population() {
    let mut samples = Vec::new();
    for count in [10, 20, 40] {
        let body = format!(
            r#"
local D,d=base('D',tq.Integer,{{ok=tq.Bool,ds=tq.String}},{{
 {{ID=1,OK=true,DS='2024-01-01'}},{{ID=2,OK=false,DS='bad'}},{{ID=3,OK=true,DS='1999-01-01'}}}})
local F=D:filter(d.ok)
for i=1,{count} do local v=F:with_namespace(s); F=F:filter(v.ds:to_date():gt(tq.value(tq.Day,'2000-01-01'))) end
s.Final=F
local out=s.Final:with_namespace(O)
out.identifier=s.Final:with_namespace(s).id.key[1]
return out
"#
        );
        let sql = sql_of(&body);
        samples.push((count, sql_execution::expression_nodes(&sql)));
        rows(&body, json!([{"identifier":1}]));
    }
    assert_linear_expression_nodes(&samples);
}

#[test]
fn mixed_case_components_keep_the_full_selecting_condition() {
    rows(
        r#"
local G,g=base('G',tq.Integer,{z=tq.Integer,k=tq.Integer,ds=tq.String},{
 {ID=1,Z=0,K=1,DS='bad'},{ID=2,Z=1,K=1,DS='2024-01-01'},
 {ID=3,Z=1,K=2,DS='bad'},{ID=4,Z=1,K=2,DS=''},
 {ID=5,Z=1,K=2,DS=' '},{ID=6,Z=1,K=2,DS='2024-01-01'}})
local out=G:with_namespace(O)
out.identifier=g.id.key[1]
out.first=G:case{{g.z:eq(0),'zero'},{g.k:eq(1),g.ds:to_date():eq(g.ds:to_date())}}
out.last=G:case{{g.ds:eq('bad'),'bad'},{g.id.key[1]:eq(4),17},{g.id.key[1]:eq(5),false},default=g.ds:to_date():eq(g.ds:to_date())}
return out
"#,
        json!([
        {"identifier":1,"first":"zero","last":"bad"},
        {"identifier":2,"first":"true","last":"true"},
        {"identifier":3,"first":null,"last":"bad"},
        {"identifier":4,"first":null,"last":"17"},
        {"identifier":5,"first":null,"last":"false"},
        {"identifier":6,"first":null,"last":"true"}
        ]),
    );
}

#[test]
fn shared_lookup_identity_keeps_guarded_and_unconditional_reads() {
    for key in ["deal.aid", "deal.aid-1"] {
        let body = format!(
            r#"
local out=Deal:with_namespace(O)
out.identifier=deal.id.key[1]
local found=user.id.key[1]:inverse({key}):with_namespace(s).name
out.a=Deal:case{{{{deal.isu,found}}}}
out.b=found
out.c=found
return out
"#
        );
        assert_eq!(structural_joins(&sql_of(&body)), 1);
        let expected=(1..=7).map(|id| {
            let name=if key=="deal.aid" {match id {1..=3=>json!("u"),4=>json!("v"),_=>Value::Null}}
                else if id==7 {json!("v")} else {Value::Null};
            json!({"identifier":id,"a":if [1,4,5].contains(&id){name.clone()}else{Value::Null},"b":name,"c":name})
        }).collect::<Vec<_>>();
        rows(&body, json!(expected));
    }
}

#[test]
fn named_filter_guards_run_before_fallible_output_components() {
    rows(
        r#"
local G,g=base('G',tq.Integer,{ok=tq.Bool,a=tq.Integer,z=tq.Integer,k=tq.Integer},{
 {ID=1,OK=true,A=6,Z=2,K=1},{ID=2,OK=false,A=9,Z=0,K=1},
 {ID=3,OK=true,A=8,Z=2,K=2},{ID=4,OK=true,A=8,Z=2,K=3}})
s.V1=G:filter(g.ok)
local v1=s.V1:with_namespace(s)
s.V2=s.V1:filter((v1.a/v1.z):is_not())
local v2=s.V2:with_namespace(s)
s.V3=s.V2:filter(v2.k:ne(2))
local v3=s.V3:with_namespace(s)
local out=s.V3:with_namespace(O)
out.identifier=v3.id.key[1]
out.t=tq.tuple(v3.a/v3.z,v3.id.key[1])
return out
"#,
        json!([{"identifier":1,"t":"[3,1]"},{"identifier":4,"t":"[4,4]"}]),
    );
}

#[test]
fn cube_grouping_keys_are_prepared_once_with_their_own_guards() {
    let body = r#"
local G,g=base('G',tq.Integer,{ok=tq.Bool,ds=tq.String,k=tq.Integer},{
 {ID=1,OK=true,DS='2024-01-01',K=1},{ID=2,OK=false,DS='bad',K=1},
 {ID=3,OK=true,DS='2024-01-02',K=2},{ID=4,OK=true,DS='2024-01-03',K=3}})
local function role(d) return d.ok:choose(tq.tuple(d.ds:to_date(),d.k),nil) end
local source=G:filter(role(g):is_not())
local input=source:with_namespace(s)
local key=tq.tuple{kk=role(input),level='kk'}
local full=key:image()
full.n=source:count{by=key}
local grand=tq.tuple{kk=tq.unit,level=''}:image()
grand.n=source:count():at(tq.unit)
local out=tq.one_of{full,grand}
for _,name in ipairs{'kk','level','n'} do out[name]=out:case{{out:is(full),full[name]},{out:is(grand),grand[name]}} end
return out
"#;
    let sql = sql_of(body);
    assert_eq!(
        sql_execution::profile(&sql).occurrences("clause:grouping_sets"),
        1,
        "{sql}"
    );
    rows(
        body,
        json!([
          {"kk":"[\"2024-01-01\",1]","level":"kk","n":1},
          {"kk":"[\"2024-01-02\",2]","level":"kk","n":1},
          {"kk":"[\"2024-01-03\",3]","level":"kk","n":1},
          {"kk":"all","level":"","n":3}
        ]),
    );
}

#[test]
fn cube_with_total_choice_key_shares_its_input_and_keeps_real_all() {
    let sql = sql_of(r#"
local G,g=base('G',tq.Integer,{k=tq.Integer},{{ID=1,K=1},{ID=2,K=1},{ID=3,K=2}})
local role=g.k:eq(1):choose('all','x')
local source=G:filter(role:is_not())
local input=source:with_namespace(s)
local key=tq.tuple{kk=input.k:eq(1):choose('all','x'),level='kk'}
local full=key:image()
full.n=source:count{by=key}
local grand=tq.tuple{kk=tq.unit,level=''}:image()
grand.n=source:count():at(tq.unit)
local out=tq.one_of{full,grand}
for _,name in ipairs{'kk','level','n'} do out[name]=out:case{{out:is(full),full[name]},{out:is(grand),grand[name]}} end
return out
"#);
    let profile = sql_execution::profile(&sql);
    assert_eq!(profile.occurrences("clause:grouping_sets"), 1, "{sql}");
    assert_eq!(profile.occurrences("function:COUNT"), 1, "{sql}");
    assert_sql_rows(&sql, json!([
        {"kk":"all","level":"kk","n":2},
        {"kk":"x","level":"kk","n":1},
        {"kk":"all","level":"","n":3}
    ]));
}

#[test]
fn fallible_output_on_a_filtered_set_keeps_an_expression_guard() {
    use sqlparser::{
        ast::{BinaryOperator, Expr, Visit, Visitor},
        dialect::SnowflakeDialect,
        parser::Parser,
    };
    let source = r#"
local D,d=base('OutputDivision',tq.Integer,{ok=tq.Bool,n=tq.Integer,z=tq.Integer},{
 {ID=1,OK=true,N=6,Z=2},{ID=2,OK=false,N=6,Z=0}})
s.Valid=D:filter(d.ok)
local v=s.Valid:with_namespace(s)
local out=s.Valid:with_namespace(O)
local quotient=v.n/v.z
out.identifier=v.id.key[1];out.value=quotient;out.t=tq.tuple(quotient,v.id.key[1])
return out
"#;
    #[derive(Default)]
    struct Calls {
        cases: usize,
        divisions: usize,
        unguarded: usize,
    }
    impl Visitor for Calls {
        type Break = ();
        fn pre_visit_expr(&mut self, expr: &Expr) -> std::ops::ControlFlow<()> {
            if matches!(expr, Expr::Case { .. }) {
                self.cases += 1;
            }
            if matches!(expr, Expr::BinaryOp { op: BinaryOperator::Divide, .. }) {
                self.divisions += 1;
                self.unguarded += usize::from(self.cases == 0);
            }
            std::ops::ControlFlow::Continue(())
        }
        fn post_visit_expr(&mut self, expr: &Expr) -> std::ops::ControlFlow<()> {
            if matches!(expr, Expr::Case { .. }) {
                self.cases -= 1;
            }
            std::ops::ControlFlow::Continue(())
        }
    }
    let sql = sql_of(source);
    let mut calls = Calls::default();
    let _ = Parser::parse_sql(&SnowflakeDialect {}, &sql)
        .unwrap()
        .visit(&mut calls);
    assert!(calls.divisions > 0);
    assert_eq!(calls.unguarded, 0, "{sql}");
    rows(
        source,
        json!([{"identifier":1,"value":3,"t":"[3,1]"}]),
    );
}

#[test]
fn a_returned_local_image_does_not_repeat_its_field_declaration_error() {
    for fields in [
        "I.n=tq.tuple(deal.amt,deal.id.key[1]):max{by=deal.aid}",
        // A second function on User under the visible name makes the read
        // of `name` on a user-or-bot reference ambiguous.
        "local rival=tq.use('rival')\nUser:with_namespace(rival).name='rival'\nI.n=ref.name:uniq{by=deal.aid}",
        "local rival=tq.use('rival')\nUser:with_namespace(rival).name='rival'\nI.n=ref.name:uniq{by=deal.aid}\nI.m=ref.name:max{by=deal.aid}",
    ] {
        let source=format!("{MODEL}\nlocal I=deal.aid:image{{'aid'}}\n{fields}\nreturn I\n");
        let model=Model::new(&[("demo/model.lua", &source)]);
        let declarations=model.rebuild();
        assert!(!declarations["errors"].as_array().unwrap().is_empty());
        let checked=model.check();
        assert_eq!(checked["errors"], declarations["errors"], "{checked}");
        let sql=model.command(&["sql", "demo/model.lua"]);
        assert!(!sql.status.success());
        for error in checked["errors"].as_array().unwrap() {
            assert!(String::from_utf8_lossy(&sql.stderr).contains(error["message"].as_str().unwrap()));
        }
    }
}

// The five Null-narrowing probes: shared arithmetic, its standalone form,
// an arithmetic default, an ordered comparison and a null-valued case arm.
#[test]
fn exact_null_shared_arithmetic_keeps_all_union_rows() {
    rows(
        &format!(
            "{NULL_UNION}{}",
            r#"
local sh=k*2+1
out.a=X:case{{X:is(User),sh+100},{X:is(Bot),sh-100},default=sh}
out.b=sh
out.c=X:case{{X:is(Bot),k},default=sh}
return out
"#
        ),
        json!([
            {"a":185,"b":85,"c":85},{"a":115,"b":15,"c":15},
            {"a":-15,"b":85,"c":42},{"a":-83,"b":17,"c":8},
            {"a":null,"b":null,"c":null}
        ]),
    );
}

#[test]
fn exact_null_arithmetic_default_keeps_all_union_rows() {
    rows(
        &format!(
            "{NULL_UNION}{}",
            r#"
local sh=k*2+1
out.a=X:case{{X:is(User),sh+100},{X:is(Bot),sh-100},default=sh}
return out
"#
        ),
        json!([{"a":185},{"a":115},{"a":-15},{"a":-83},{"a":null}]),
    );
}

#[test]
fn exact_null_addition_in_a_case_default_is_null() {
    rows(
        &format!(
            "{NULL_UNION}{}",
            r#"
out.a=X:case{{X:is(User),1},{X:is(Bot),2},default=k+1}
return out
"#
        ),
        json!([{"a":1},{"a":1},{"a":2},{"a":2},{"a":null}]),
    );
}

#[test]
fn exact_null_comparison_in_a_case_arm_is_null() {
    rows(
        &format!(
            "{NULL_UNION}{}",
            r#"
out.a=X:case{{X:is(Svc),k:gt(3)},default=false}
return out
"#
        ),
        json!([{"a":false},{"a":false},{"a":false},{"a":false},{"a":null}]),
    );
}

#[test]
fn exact_null_arithmetic_in_a_null_test_arm_is_null() {
    rows(
        r#"
local out=Deal:with_namespace(O)
out.identifier=deal.id.key[1]
out.a=Deal:case{{deal.aid:is(),deal.aid+1},default=0}
return out
"#,
        json!([
            {"identifier":1,"a":0},{"identifier":2,"a":0},{"identifier":3,"a":0},{"identifier":4,"a":0},
            {"identifier":5,"a":0},{"identifier":6,"a":null},{"identifier":7,"a":0}
        ]),
    );
}

#[test]
fn exact_null_scalar_operations_keep_the_receivers_rows() {
    rows(
        r#"
local n=Deal:case{{true,nil}}
local out=Deal:with_namespace(O)
out.identifier=deal.id.key[1]
out.add=n+1
out.sub=1-n
out.mul=n*2
out.div=2/n
out.concat=n..'a'
out.neg=-n
out.not_=n:not_()
out.eq=n:eq(deal.id.key[1])
out.ne=deal.id.key[1]:ne(n)
out.lt=n:lt(3)
out.le=deal.id.key[1]:lte(n)
out.gt=n:gt(3)
out.ge=deal.id.key[1]:gte(n)
out.text=n:lower()
out.abs=n:abs()
out.round=deal.id.key[1]:round(n)
out.part=deal.id.key[1]:to_string():substring(n)
out.cast=n:to_number()
out.date=n:to_date()
out.options=n:to_date(nil)
out.constant=tq.Unit:case{{true,nil}}+deal.id.key[1]
out.fallback=n:coalesce(5)
out.check=n:is()
return out
"#,
        Value::Array(
            (1..=7)
                .map(|id| {
                    let mut row = json!({"identifier":id,"fallback":5,"check":true});
                    for name in [
                        "add", "sub", "mul", "div", "options", "concat", "neg", "not_", "eq", "ne",
                        "lt", "le", "gt", "ge", "text", "abs", "round", "part", "cast", "date",
                        "constant",
                    ] {
                        row[name] = Value::Null;
                    }
                    row
                })
                .collect(),
        ),
    );
}

#[test]
fn exact_null_metric_receiver_does_not_read_the_selected_constant() {
    rows(
        r#"
User.constant=tq.value(tq.Integer,123)
local n=user.id.key[1]:inverse(deal.aid)
local out=Deal:with_namespace(O)
out.identifier=deal.id.key[1]
out.a=Deal:case{{n:is(),n.constant},default=0}
return out
"#,
        Value::Array(
            (1..=7)
                .map(|id| json!({"identifier":id,"a":if id>=5 {Value::Null} else {json!(0)}}))
                .collect(),
        ),
    );
}

#[test]
fn incompatible_non_null_arithmetic_still_fails() {
    let source =
        format!("{MODEL}local out=Deal:with_namespace(O)\nout.a=deal.id.key[1]+'bad'\nreturn out\n");
    let model = Model::new(&[("demo/model.lua", source.as_str())]);
    assert_errors(
        &model.rebuild(),
        &["literal type String is incompatible with expected Integer"],
    );
}

/// A part predicate about the left role must not narrow a metric on the right.
#[test]
fn a_pointwise_union_metric_uses_only_its_receivers_part_assumptions() {
    rows(
        r#"
s.Gold=User:filter(user.id.key[1]:eq(42))
A.w=A:case{{A:is(s.Gold),1},default=2}
s.Left=tq.one_of{s.Gold,Bot}
s.Pair=tq.product{left=s.Left,right=User}
local P=s.Pair
local out=P:with_namespace(O)
out.bot=P.left:is(Bot)
out.l=P:case{{P.left:is(User),P.left.id.key[1]},{P.left:is(Bot),P.left.id.key[1]}}
out.r=P.right.id.key[1]
out.w=P.right.w
return out
"#,
        json!([
            {"bot":false,"l":42,"r":42,"w":1}, {"bot":false,"l":42,"r":7,"w":2},
            {"bot":true,"l":42,"r":42,"w":1}, {"bot":true,"l":42,"r":7,"w":2},
            {"bot":true,"l":8,"r":42,"w":1}, {"bot":true,"l":8,"r":7,"w":2}
        ]),
    );
}

/// A referenced user's subset metric must not see the referencing deal's base.
#[test]
fn a_pointwise_union_metric_uses_its_receivers_base_domain() {
    rows(
        r#"
s.Gold=User:filter(user.id.key[1]:eq(42))
s.Gold.v=s.Gold:case{{true,5}}
A.w=A:case{{A:is(User),s.Gold.v},default=2}
local out=Deal:with_namespace(O)
out.identifier=deal.id.key[1]
out.w=user.id.key[1]:inverse(deal.aid).w
return out
"#,
        json!([
            {"identifier":1,"w":5},{"identifier":2,"w":5},{"identifier":3,"w":5},
            {"identifier":4,"w":null},{"identifier":5,"w":null},{"identifier":6,"w":null},{"identifier":7,"w":null}
        ]),
    );
}

/// `f(null) = null`: a constant metric read through a missing or dangling
/// reference is null; the constant does not leak to deals without a user.
#[test]
fn a_constant_read_through_a_missing_or_dangling_reference_is_null() {
    rows(
        r#"
User.one=tq.value(tq.Integer,1)
local out=Deal:with_namespace(O)
out.identifier=deal.id.key[1]
out.one=user.id.key[1]:inverse(deal.aid).one
return out
"#,
        json!([
            {"identifier": 1, "one": 1}, {"identifier": 2, "one": 1}, {"identifier": 3, "one": 1}, {"identifier": 4, "one": 1},
            {"identifier": 5, "one": null}, {"identifier": 6, "one": null}, {"identifier": 7, "one": null}
        ]),
    );
}

#[test]
fn an_unconditionally_read_arithmetic_dag_has_linear_sql_growth() {
    let source = r#"
local x=deal.amt
for _=1,N do x=x+x end
local out=Deal:with_namespace(O)
out.x=x
return out
"#;
    let smaller = sql_of(&source.replace("N", "32")).len();
    let larger = sql_of(&source.replace("N", "64")).len();
    assert!(
        larger > smaller && larger < smaller * 4,
        "32={smaller}, 64={larger}"
    );
}

/// A `case` whose branches read aggregates grouped by different keys: each
/// fact reads the group of its own branch.
#[test]
fn case_branches_read_aggregates_of_their_own_groups() {
    rows(
        r#"
A.v=A:case{{A:is(User),deal.amt:sum{by=user.id.key[1]:inverse(deal.aid)}},{A:is(Bot),Deal:count{by=bot.id.key[1]:inverse(deal.aid)}}}
local out=A:with_namespace(O)
out.key=A:case{{A:is(User),user.id.key[1]},{A:is(Bot),bot.id.key[1]}}
out.bot=A:is(Bot)
out.v=A.v
return out
"#,
        json!([
            {"key": 42, "bot": false, "v": 60}, {"key": 7, "bot": false, "v": 40},
            {"key": 42, "bot": true, "v": 3}, {"key": 8, "bot": true, "v": 1}
        ]),
    );
}

/// An aggregate over values that read an aggregate of the same groups
/// (`max(amount / actor.total by actor)`) is computed after it.
#[test]
fn an_aggregate_over_an_aggregate_of_the_same_groups_is_computed_after_it() {
    rows(
        r#"
A.total=deal.amt:sum{by=ref}
A.top_share=(deal.amt/ref.total):max{by=ref}
local out=A:with_namespace(O)
out.key=A:case{{A:is(User),user.id.key[1]},{A:is(Bot),bot.id.key[1]}}
out.bot=A:is(Bot)
out.share=A.top_share
return out
"#,
        json!([
            {"key": 42, "bot": false, "share": 1}, {"key": 7, "bot": false, "share": 1},
            {"key": 42, "bot": true, "share": 0.6}, {"key": 8, "bot": true, "share": null}
        ]),
    );
}

/// `users.total` and `total:at(users)` are one operation: one SQL.
#[test]
fn a_group_read_by_application_and_by_at_is_one_query() {
    let member = sql_of(
        r#"
User.total=deal.amt:sum{by=user.id.key[1]:inverse(deal.aid)}
local out=User:with_namespace(O)
out.total=User.total
return out
"#,
    );
    let at = sql_of(
        r#"
local total=deal.amt:sum{by=user.id.key[1]:inverse(deal.aid)}
local out=User:with_namespace(O)
out.total=total:at(User)
return out
"#,
    );
    assert_eq!(member, at);
}

/// T6: a fact of a stored image (recovered from its roles) is the key of the
/// computed image: a metric grouped by that key joins the stored facts, and a
/// stored fact without observations reads null.
#[test]
fn a_stored_image_fact_is_the_key_of_the_computed_image() {
    let source = r#"

local reports,deals,dwh=tq.namespace('reports'),tq.namespace('deals'),tq.namespace('dwh')
tq.set_default_namespace(reports)
deals.Deal=tq.dimension{key=tq.Integer}
local deal=deals.Deal:with_namespace(deals)

deal:declare('amount',tq.Number)
deal:declare('country',tq.String)
deal:declare('day',tq.String)
local d=tq.catalog{schema=deals.Deal,rows={{ID=1,AMOUNT=10,COUNTRY='RU',DAY='d1'},{ID=2,AMOUNT=5,COUNTRY='RU',DAY='d1'},{ID=3,AMOUNT=7,COUNTRY='US',DAY='d1'}}}
d.ID=deal.id.key[1];d.AMOUNT=deal.amount;d.COUNTRY=deal.country;d.DAY=deal.day
dwh.DEALS=d
deal:require_storage{from={dwh.DEALS}}
local key=tq.tuple{day=deal.day,country=deal.country}
local Days=key:image()
Days.revenue=deal.amount:sum{by=key}
reports.DailyRevenue=Days
local Daily=reports.DailyRevenue
local daily=Daily:with_namespace(reports)
local t=tq.catalog{schema=Daily,rows={{DAY='d1',COUNTRY='RU',REVENUE=15},{DAY='d1',COUNTRY='US',REVENUE=7},{DAY='d2',COUNTRY='DE',REVENUE=1}}}
t.DAY=daily.day;t.COUNTRY=daily.country;t.REVENUE=daily.revenue
dwh.DAILY=t
daily:require_storage{from={dwh.DAILY}}
local shown=tq.file_namespace('shown')
local view=Daily:with_namespace(shown)
view.day=daily.day;view.country=daily.country;view.revenue=daily.revenue
view.deals=deal.id.key[1]:count{by=key}
return Daily:with_namespace(shown)
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let packet = json!({"selector":{"path":model.0.join("demo/model.lua")}});
    let query = model.rpc(
        "typeql/explorer",
        json!({"args":["--compile",packet.to_string()]}),
    );
    let sql = query["sql"].as_str().expect("SQL document");
    assert_eq!(
        sql_execution::check(
            &json!({"tables": [], "queries": [{"name": "stored image", "sql": sql, "parameters": [], "expected": [
                {"day": "d1", "country": "RU", "revenue": 15, "deals": 2},
                {"day": "d1", "country": "US", "revenue": 7, "deals": 1},
                {"day": "d2", "country": "DE", "revenue": 1, "deals": null}]}]}),
            false
        ),
        1,
        "{sql}"
    );
}

/// T7: a fact compared with a raw value of its identity's kind is an error of
/// the model, never a comparison of their SQL carriers.
#[test]
fn a_fact_compared_with_a_raw_identity_value_is_a_model_error() {
    let source = format!("{MODEL}local out=Deal:with_namespace(O)\nout.same=user.id.key[1]:inverse(deal.aid):eq(42)\nreturn out\n");
    let model = Model::new(&[("demo/model.lua", source.as_str())]);
    assert_errors(
        &model.rebuild(),
        &["= received incompatible metric types s.User and 42"],
    );
}

/// A product of two unions of parts has one select per pair of parts, and
/// each role is read from the rows of its own part.
#[test]
fn a_product_of_two_unions_of_parts_reads_each_role_in_its_own_part() {
    rows(
        r#"
local P=tq.product{a=A,b=A}
P.isb=P.a:is(Bot)
P.isb2=P.b:is(Bot)
return P
"#,
        json!([
            {"a": 42, "b": 42, "isb": false, "isb2": false}, {"a": 42, "b": 42, "isb": false, "isb2": true},
            {"a": 42, "b": 42, "isb": true, "isb2": false}, {"a": 42, "b": 42, "isb": true, "isb2": true},
            {"a": 42, "b": 7, "isb": false, "isb2": false}, {"a": 42, "b": 7, "isb": true, "isb2": false},
            {"a": 42, "b": 8, "isb": false, "isb2": true}, {"a": 42, "b": 8, "isb": true, "isb2": true},
            {"a": 7, "b": 42, "isb": false, "isb2": false}, {"a": 7, "b": 42, "isb": false, "isb2": true},
            {"a": 7, "b": 7, "isb": false, "isb2": false}, {"a": 7, "b": 8, "isb": false, "isb2": true},
            {"a": 8, "b": 42, "isb": true, "isb2": false}, {"a": 8, "b": 42, "isb": true, "isb2": true},
            {"a": 8, "b": 7, "isb": true, "isb2": false}, {"a": 8, "b": 8, "isb": true, "isb2": true}
        ]),
    );
}

/// A union of a filtered base and a declared subset of it counts each fact
/// once.
#[test]
fn a_union_of_a_filtered_base_and_its_declared_subset_counts_each_fact_once() {
    rows(
        r#"
s.Vip=tq.dimension(User)
local V=s.Vip:with_namespace(s)
local vt=tq.catalog{schema=s.Vip,rows={{ID=7,NAME='v'}}}
vt.ID=V.id.key[1];vt.NAME=V.name;dwh.VIPS=vt
V:require_storage{from={dwh.VIPS}}
local out=tq.Unit:with_namespace(O)
out.n=(User:filter(user.id.key[1]:gt(10))|s.Vip):count()
out.reverse=(s.Vip|User:filter(user.id.key[1]:gt(10))):count()
return out
"#,
        json!([{"n": 2, "reverse": 2}]),
    );
}

/// `top` over a union of parts ranks the values of all parts together.
#[test]
fn top_over_a_union_of_parts_ranks_all_parts_together() {
    rows(
        r#"
local key=A:case{{A:is(User),user.id.key[1]},{A:is(Bot),bot.id.key[1]}}
local out=A:with_namespace(O)
out.key=key
out.top=key:top{by=key,limit=2}
return out
"#,
        json!([{"key": 42, "top": 42}, {"key": 42, "top": 42}, {"key": 7, "top": null}, {"key": 8, "top": 8}]),
    );
}

/// A union of images that may share values holds each value once.
#[test]
fn a_union_of_overlapping_images_holds_each_value_once() {
    rows(
        r#"
local out=tq.Unit:with_namespace(O)
out.n=(user.id.key[1]:image()|bot.id.key[1]:image()):count()
return out
"#,
        json!([{"n": 3}]),
    );
}

/// Over the parts of a union, an aggregate over values that read an
/// aggregate of the same groups is computed after it, on a union of the same
/// parts of its own.
#[test]
fn an_aggregate_over_parts_that_reads_an_aggregate_of_the_same_groups_is_computed_after_it() {
    rows(
        r#"
local key=A:case{{A:is(User),user.id.key[1]},{A:is(Bot),bot.id.key[1]}}
local g=key:gt(10)
local G=g:image()
G.total=key:sum{by=g}
s.G=G
G.top=(key+g.total):max{by=g}
return G
"#,
        json!([{"total": 84, "top": 126}, {"total": 15, "top": 23}]),
    );
}

/// Two declared subsets of one base that overlap with neither containing
/// the other are not parts of their union: it holds each fact once.
#[test]
fn a_union_of_overlapping_declared_subsets_holds_each_fact_once() {
    rows(
        r#"
local Person,person=base('Person',tq.Integer,{name=tq.String},{{ID=42,NAME='u'},{ID=7,NAME='v'},{ID=9,NAME='vip'}})
local function subset(name, rows)
  s[name]=tq.dimension(Person)
  local v=s[name]:with_namespace(s)
  local t=tq.catalog{schema=s[name],rows=rows}
  t.ID=v.id.key[1];t.NAME=v.name;dwh[name:upper()]=t
  v:require_storage{from={dwh[name:upper()]}}
end
subset('Vip',{{ID=42,NAME='u'},{ID=9,NAME='vip'}})
subset('Gold',{{ID=42,NAME='u'},{ID=7,NAME='v'}})
s.Both=s.Vip|s.Gold
local out=s.Both:with_namespace(O)
out.identifier=person.id.key[1]
out.name=person.name
return out
"#,
        json!([{"identifier": 42, "name": "u"}, {"identifier": 7, "name": "v"}, {"identifier": 9, "name": "vip"}]),
    );
}

/// R2: rebinding a product means reading its new fact, including when the
/// same rows already carry a fact of that product population.
#[test]
fn a_flipped_product_reads_metrics_on_the_flipped_fact() {
    rows(
        r#"
s.Pair=tq.product{left=User,right=User}
local P=s.Pair
P.left_name=P.left.name
P.flipped=tq.tuple{left=P.right,right=P.left}:as_type(P)
local out=P:with_namespace(O)
out.l=P.left.name;out.r=P.right.name;out.x=P.flipped.left_name
return out
"#,
        json!([
            {"l":"u","r":"u","x":"u"}, {"l":"u","r":"v","x":"v"},
            {"l":"v","r":"u","x":"u"}, {"l":"v","r":"v","x":"v"}
        ]),
    );
}

/// R1/Q4: three dependency levels must not make cyclic CTEs.
#[test]
fn three_aggregate_levels_follow_transitive_dependencies() {
    rows(
        r#"
local buyer=user.id.key[1]:inverse(deal.aid)
User.total=deal.amt:sum{by=buyer}
User.m=(deal.amt/buyer.total):max{by=buyer}
User.n=(deal.amt/buyer.m):max{by=buyer}
local out=User:with_namespace(O)
out.identifier=user.id.key[1];out.n=User.n
return out
"#,
        json!([{"identifier":42,"n":60},{"identifier":7,"n":40}]),
    );
}

/// Q2: a fact and a raw value remain distinct inside a well-typed union.
#[test]
fn a_fact_or_raw_value_compares_by_typed_identity() {
    rows(
        r#"
local out=Deal:with_namespace(O)
out.identifier=deal.id.key[1]
out.same=deal.isu:choose(user.id.key[1]:inverse(deal.aid),deal.aid):eq(42)
return out
"#,
        json!([
            {"identifier":1,"same":false},{"identifier":2,"same":true},{"identifier":3,"same":true},
            {"identifier":4,"same":false},{"identifier":5,"same":null},{"identifier":6,"same":null},{"identifier":7,"same":null}
        ]),
    );
}

/// R5: excluding every part preserves the empty-set aggregate semantics.
#[test]
fn aggregating_a_population_with_no_selected_parts_returns_null() {
    rows(
        r#"
A.kind=A:case{{A:is(User),"u"},{A:is(Bot),"b"}}
local E=A:filter(A.kind:eq("absent"))
local out=tq.Unit:with_namespace(O)
out.n=E:count()
return out
"#,
        json!([{"n":null}]),
    );
}

/// R11: filters of computed members use the same distinct-fact union.
#[test]
fn a_union_accepts_a_filtered_computed_image() {
    rows(
        r#"
local I=user.id.key[1]:image{"key"}
local J=bot.id.key[1]:image{"key"}
local out=tq.Unit:with_namespace(O)
out.n=(I:filter(I.key:gt(10))|J):count()
return out
"#,
        json!([{"n":2}]),
    );
}

/// P-I: false is defined; a null Boolean is not a fact of Defined(f).
#[test]
fn a_defined_boolean_retains_false_facts() {
    rows(
        r#"
local out=Deal:with_namespace(O)
out.identifier=deal.id.key[1];out.fact=deal.isu:defined()
return out
"#,
        json!([
            {"identifier":1,"fact":actor_id("Deal",1)},{"identifier":2,"fact":actor_id("Deal",2)},{"identifier":3,"fact":actor_id("Deal",3)},
            {"identifier":4,"fact":actor_id("Deal",4)},{"identifier":5,"fact":actor_id("Deal",5)},{"identifier":6,"fact":actor_id("Deal",6)},{"identifier":7,"fact":null}
        ]),
    );
}

/// N1: a single-base reference next to a union reference keeps its payload
/// when the tuple's identity is laid out and read back through an image.
#[test]
fn tuple_image_roles_keep_both_single_and_multiple_base_references() {
    rows(
        r#"
local key=tq.tuple{a=ref,b=bot.id.key[1]:inverse(deal.aid)}
local I=key:image()
I.n=Deal:count{by=key}
I.bb=I.b.name
return I
"#,
        json!([
            {"a":actor_id("User",42),"b":actor_id("Bot",42),"bb":"b","n":1},
            {"a":actor_id("Bot",42),"b":actor_id("Bot",42),"bb":"b","n":2},
            {"a":actor_id("User",7),"b":null,"bb":null,"n":1},
            {"a":null,"b":null,"bb":null,"n":2},
            {"a":null,"b":actor_id("Bot",8),"bb":"c","n":1}
        ]),
    );
}

/// N2: a metric on a derived union is null outside its exact domain.
#[test]
fn a_metric_of_a_filtered_union_keeps_its_domain_through_a_reference() {
    rows(
        r#"
s.VB=User:filter(user.id.key[1]:gt(10))|Bot
local V=s.VB
V.k=V:case{{V:is(User),user.id.key[1]},{V:is(Bot),bot.id.key[1]*1000}}
local out=Deal:with_namespace(O)
out.identifier=deal.id.key[1];out.k=ref.k
return out
"#,
        json!([
            {"identifier":1,"k":42},{"identifier":2,"k":42000},{"identifier":3,"k":42000},
            {"identifier":4,"k":null},{"identifier":5,"k":null},{"identifier":6,"k":null},{"identifier":7,"k":null}
        ]),
    );
}

/// N3: reading through the union-valued role of an image preserves the
/// base, including equal payloads from different independent bases.
#[test]
fn a_union_role_of_an_image_reads_the_metric_of_its_fact() {
    rows(
        r#"
A.k=A:case{{A:is(User),user.id.key[1]},{A:is(Bot),bot.id.key[1]*1000}}
local I=tq.tuple{a=ref,t=deal.isu}:image()
I.ak=I.a.k
return I
"#,
        json!([
            {"a":actor_id("User",42),"t":true,"ak":42},{"a":actor_id("Bot",42),"t":false,"ak":42000},
            {"a":actor_id("User",7),"t":true,"ak":7},{"a":null,"t":true,"ak":null},
            {"a":null,"t":false,"ak":null},{"a":null,"t":null,"ak":null}
        ]),
    );
}

/// R4: an outer window orders already computed inner-window values.
#[test]
fn a_window_over_a_window_uses_a_separate_stage() {
    rows(
        r#"
A.k=A:case{{A:is(User),user.id.key[1]*10},{A:is(Bot),bot.id.key[1]*10+1}}
A.r1=A.k:row_number{order_by=A.k}
A.r2=A.k:row_number{order_by=A.r1}
local out=A:with_namespace(O)
out.k=A.k;out.r=A.r2
return out
"#,
        json!([{"k":70,"r":1},{"k":81,"r":2},{"k":420,"r":3},{"k":421,"r":4}]),
    );
}

/// Q4: dependency depth also crosses different grouping keys.
#[test]
fn aggregate_dependencies_cross_grouping_keys_without_cycles() {
    rows(
        r#"
local buyer=user.id.key[1]:inverse(deal.aid)
User.total=deal.amt:sum{by=buyer}
s.Day=deal.isu:image{"day"}
s.Day.m=(deal.amt+buyer.total):max{by=deal.isu}
User.n=(deal.amt+deal.isu.m):max{by=buyer}
local out=User:with_namespace(O)
out.identifier=user.id.key[1];out.n=User.n
return out
"#,
        json!([{"identifier":42,"n":120},{"identifier":7,"n":120}]),
    );
}

/// A population error occurs before any display column is read.
#[test]
fn a_population_failure_does_not_blame_the_first_display_column() {
    let source = r#"

local s=tq.namespace('s')
tq.use(s)
s.Missing=tq.dimension{key=tq.Integer}
s.Missing:with_namespace(s).identifier=s.Missing.id.key[1]
return s.Missing
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let output = model.command(&["sql", "demo/model.lua"]);
    assert!(!output.status.success());
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(message.contains("no storage is selected"), "{message}");
    assert!(!message.contains("display column"), "{message}");
    assert!(message.contains("model.lua:5"), "{message}");
    assert!(!message.contains("__typeql_"), "{message}");
}

/// R3: the first key component may be null in a successful tuple lookup.
#[test]
fn a_nullable_tuple_key_finds_a_fact_in_each_recovered_part() {
    rows(
        r#"
s.Event=tq.dimension{key=tq.Integer}
local e=s.Event:with_namespace(s)
e:declare('identifier',tq.product{a=tq.String|nil,b=tq.Integer},{inverse=true})
e:declare('kind',tq.value(tq.String,'p1')|tq.value(tq.String,'p2'))
e:declare('day',tq.Integer)
local sources={}
for i,route in ipairs{'p1','p2'} do
 local Part=s.Event:filter(e.kind:eq(route))
 local t=tq.catalog{schema=Part,rows={{RID=i,ID=i,DAY=i*10},{RID=i+10,ID=i+10,A='x',DAY=i*100}}}
 t.RID=e.id.key[1];t.ID=e.identifier.b;t.A=e.identifier.a;t.DAY=e.day
 dwh['E'..i]=t;sources[#sources+1]=dwh['E'..i]
end
e:require_storage{from=sources}
s.Event.key=e.identifier
local out=Deal:with_namespace(O)
out.identifier=deal.id.key[1]
out.day=s.Event.key:inverse(tq.tuple{a=tq.value(tq.String|nil,nil),b=deal.id.key[1]}).day
return out
"#,
        json!([{"identifier":1,"day":10},{"identifier":2,"day":20},{"identifier":3,"day":null},
        {"identifier":4,"day":null},{"identifier":5,"day":null},{"identifier":6,"day":null},{"identifier":7,"day":null}]),
    );
}

/// Recovered facts keep their identity when an image discards their original lookup rows.
#[test]
fn an_image_role_reads_a_metric_of_a_recovered_union() {
    rows(
        r#"
s.Event=tq.dimension{key=tq.Integer}
local e=s.Event:with_namespace(s)
e:declare('identifier',tq.product{a=tq.String|nil,b=tq.Integer},{inverse=true})
e:declare('kind',tq.value(tq.String,'p1')|tq.value(tq.String,'p2'))
e:declare('day',tq.Integer)
local sources={}
for i,route in ipairs{'p1','p2'} do
 local Part=s.Event:filter(e.kind:eq(route))
 local t=tq.catalog{schema=Part,rows={{RID=i,ID=i,DAY=i*10},{RID=i+10,ID=i+10,A='x',DAY=i*100}}}
 t.RID=e.id.key[1];t.ID=e.identifier.b;t.A=e.identifier.a;t.DAY=e.day
 dwh['E'..i]=t;sources[#sources+1]=dwh['E'..i]
end
e:require_storage{from=sources}
s.Event.key=e.identifier
local found=s.Event.identifier:inverse(tq.tuple{a=tq.value(tq.String|nil,nil),b=deal.id.key[1]})
local I=tq.tuple{event=found,serial=deal.id.key[1]}:image()
I.day=I.event.day
return I
"#,
        json!([
            {"event":actor_id("Event",1),"serial":1,"day":10},{"event":actor_id("Event",2),"serial":2,"day":20},
            {"event":null,"serial":3,"day":null},{"event":null,"serial":4,"day":null},
            {"event":null,"serial":5,"day":null},{"event":null,"serial":6,"day":null},
            {"event":null,"serial":7,"day":null}
        ]),
    );
}

/// N5: a local prepared metric reports its own saved assignment location.
#[test]
fn a_local_prepared_tuple_is_displayed_as_json() {
    let source = format!(
        "{MODEL}local I=user.id.key[1]:image{{'key'}}\nI.bad=tq.tuple{{a=I.key,b=I.key}}\nreturn I\n"
    );
    let model = Model::new(&[("demo/model.lua", source.as_str())]);
    assert_errors(&model.rebuild(), &[]);
    let output = model.command(&["sql", "demo/model.lua"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// N1 also applies when a case selects the complete tuple.
#[test]
fn a_case_tuple_image_retains_a_single_base_reference_role() {
    rows(
        r#"
local key=Deal:case{{deal.id.key[1]:lte(3),tq.tuple{a=deal.isu,b=user.id.key[1]:inverse(deal.aid)}}}
local I=key:image()
I.bb=I.b.name
I.n=Deal:count{by=key}
return I
"#,
        json!([{"a":true,"b":actor_id("User",42),"bb":"u","n":1},{"a":false,"b":actor_id("User",42),"bb":"u","n":2}]),
    );
}

/// N4: scalar cases created by composite lowering are shared before windows.
#[test]
fn windows_reuse_the_lowered_composite_partition_key() {
    let sql = sql_of(
        r#"
local out=Deal:with_namespace(O)
out.identifier=deal.id.key[1]
out.rn=deal.amt:row_number{partition_by=ref,order_by=deal.amt}
out.lg=deal.amt:lag{partition_by=ref,order_by=deal.id.key[1]}
out.top=ref:top{by=deal.amt,limit=2}
return out
"#,
    );
    assert!(!sql.contains("PARTITION BY CASE"), "{sql}");
}

/// Computed overlapping members may have different scalar carriers.
#[test]
fn a_union_of_overlapping_computed_members_keeps_all_physical_kinds() {
    rows(
        r#"
local I=user.id.key[1]:image{'key'}
local J=Deal:case{{deal.isu,deal.aid},default=deal.amt:to_string()}:image{'key'}
local out=tq.Unit:with_namespace(O)
out.n=(I|J):count()
return out
"#,
        json!([{"n":7}]),
    );
}

/// A stored image may recover its typed key and fields from several parts.
#[test]
fn a_stored_image_recovers_its_fields_from_each_part() {
    rows(
        r#"
s.Event=tq.dimension{key=tq.Integer}
local E=s.Event
E:declare('route',tq.value(tq.String,'p1')|tq.value(tq.String,'p2'))
E:declare('native',tq.Integer)
s.I=tq.tuple{route=E.route,native=E.native}:image()
local I=s.I
I.value=I.native+10
local sources={}
for i,r in ipairs{'p1','p2'} do
 local P=I:filter(I.route:eq(r))
 local t=tq.catalog{schema=P,rows={{ID=i}}}
 t.ID=I.native
 dwh['P'..i]=t;sources[#sources+1]=dwh['P'..i]
end
I:require_storage{from=sources}
return I
"#,
        json!([{"native":1,"route":"p1","value":11},{"native":2,"route":"p2","value":12}]),
    );
}

/// An inverse of a filtered population searches only the retained facts.
#[test]
fn an_inverse_of_a_filtered_population_respects_its_filter() {
    rows(
        r#"
s.Vip=User:filter(user.id.key[1]:gt(10))
local V=s.Vip
V.key=user.id.key[1]
local out=Deal:with_namespace(O)
out.identifier=deal.id.key[1];out.name=V.key:inverse(deal.aid).name
return out
"#,
        json!([{"identifier":1,"name":"u"},{"identifier":2,"name":"u"},{"identifier":3,"name":"u"},
        {"identifier":4,"name":null},{"identifier":5,"name":null},{"identifier":6,"name":null},{"identifier":7,"name":null}]),
    );
}

#[test]
fn a_recovered_reference_checks_its_promised_subset_inside_the_presence_choice() {
    rows(
        r#"
s.PromisedVip=User:filter(user.id.key[1]:gt(10))
local V=s.PromisedVip
V.marker=1
s.Promised=tq.dimension{key=tq.Integer};local R=s.Promised:with_namespace(s)
R:declare('vip',V|nil)
local t=tq.catalog{schema=s.Promised,rows={
 {ID=1,VIP=42},{ID=2,VIP=7},{ID=3,VIP=999},{ID=4}}}
t.ID=R.id.key[1];t.VIP=R.vip.id.key[1];dwh.PROMISED=t;s.Promised:require_storage{from={dwh.PROMISED}}
local out=s.Promised:with_namespace(O)
out.identifier=R.id.key[1];out.vip=R.vip.id.key[1];out.name=R.vip.name;out.marker=R.vip.marker
return out
"#,
        json!([
            {"identifier":1,"vip":42,"name":"u","marker":1},
            {"identifier":2,"vip":null,"name":null,"marker":null},
            {"identifier":3,"vip":null,"name":null,"marker":null},
            {"identifier":4,"vip":null,"name":null,"marker":null},
        ]),
    );
}

#[test]
fn tagging_a_windowed_tuple_preserves_its_whole_null_for_equality() {
    rows(
        r#"
local prev=tq.tuple(ref,deal.id.key[1]):lag{order_by=deal.id.key[1]}
local out=Deal:with_namespace(O)
out.identifier=deal.id.key[1];out.previous=prev
out.equal=prev:eq(tq.tuple(user.id.key[1]:inverse(42),1))
return out
"#,
        json!([
            {"identifier":1,"previous":null,"equal":null},
            {"identifier":2,"previous":format!("[{},1]", actor_id("User",42)),"equal":true},
            {"identifier":3,"previous":format!("[{},2]", actor_id("Bot",42)),"equal":false},
            {"identifier":4,"previous":format!("[{},3]", actor_id("Bot",42)),"equal":false},
            {"identifier":5,"previous":format!("[{},4]", actor_id("User",7)),"equal":false},
            {"identifier":6,"previous":"[null,5]","equal":false},
            {"identifier":7,"previous":"[null,6]","equal":false},
        ]),
    );
}

/// Pruned parts must not translate fields unique to a retained base.
#[test]
fn a_filter_selecting_one_base_does_not_read_fields_on_excluded_bases() {
    rows(
        r#"
local Machine,machine=base('Machine',tq.Integer,{kind=tq.String},{{ID=42,KIND='b'},{ID=8,KIND='c'}})
local U=User|Machine
s.Selected=U:filter(U:is(Machine))
local out=s.Selected:with_namespace(O)
out.identifier=machine.id.key[1];out.kind=machine.kind
return out
"#,
        json!([{"identifier":42,"kind":"b"},{"identifier":8,"kind":"c"}]),
    );
}

/// Logical and physical row sharing must use different row aliases.
#[test]
fn repeated_reference_labels_do_not_alias_boolean_presence_columns() {
    rows(
        r#"
local L,l=base('L',tq.String,{},{{ID='42'}})
local R,r=base('R',tq.String,{kind=tq.String},{{ID='42',KIND='bot'}})
local x=deal.isu:choose(l.id.key[1]:inverse(deal.aid:to_string()),r.id.key[1]:inverse(deal.aid:to_string()))
local out=Deal:with_namespace(O)
out.identifier=deal.id.key[1];out.actor=x;out.kind=x.kind;out.again=x.kind
out.present=x:is_not()
return out
"#,
        json!([
            {"identifier":1,"actor":r#"{"type":{"@base":["s","L"]},"key":["42"]}"#,"kind":null,"again":null,"present":true},
            {"identifier":2,"actor":r#"{"type":{"@base":["s","R"]},"key":["42"]}"#,"kind":"bot","again":"bot","present":true},
            {"identifier":3,"actor":r#"{"type":{"@base":["s","R"]},"key":["42"]}"#,"kind":"bot","again":"bot","present":true},
            {"identifier":4,"actor":null,"kind":null,"again":null,"present":false},
            {"identifier":5,"actor":null,"kind":null,"again":null,"present":false},
            {"identifier":6,"actor":null,"kind":null,"again":null,"present":false},
            {"identifier":7,"actor":null,"kind":null,"again":null,"present":false}
        ]),
    );
}

/// Recovered identities are values, including an exactly decoded expression.
#[test]
fn an_image_reference_reads_a_fact_with_a_computed_stored_identity() {
    rows(
        r#"
s.Person=tq.dimension{key=tq.Integer}
local P=s.Person
P:declare('name',tq.String)
local t=tq.catalog{schema=P,rows={{ENC=101,NAME='one'},{ENC=102,NAME='two'}}}
t.ENC=P.id.key[1]+100;t.NAME=P.name;dwh.PERSONS=t
P:require_storage{from={dwh.PERSONS}}
local I=tq.tuple{person=P.id.key[1]:inverse(deal.id.key[1]),serial=deal.id.key[1]}:image()
I.label=I.person.name
return I
"#,
        json!([
            {"label":"one","person":actor_id("Person",1),"serial":1},
            {"label":"two","person":actor_id("Person",2),"serial":2},
            {"label":null,"person":null,"serial":3},
            {"label":null,"person":null,"serial":4},
            {"label":null,"person":null,"serial":5},
            {"label":null,"person":null,"serial":6},
            {"label":null,"person":null,"serial":7}
        ]),
    );
}

/// Vertical tables join on the decoded identity, including exact arithmetic.
#[test]
fn vertical_tables_join_by_a_computed_recovered_identity() {
    rows(
        r#"
s.Person=tq.dimension{key=tq.Integer}
local P=s.Person
P.identifier=P.id.key[1]
P:declare('name',tq.String);P:declare('score',tq.Integer)
local t=tq.catalog{schema=P,rows={{ID=1,NAME='one'},{ID=2,NAME='two'}}}
t.ID=P.id.key[1];t.NAME=P.name;dwh.NAMES=t
local u=tq.catalog{schema=P,rows={{ENC=101,SCORE=10},{ENC=102,SCORE=20}}}
u.ENC=P.id.key[1]+100;u.SCORE=P.score;dwh.SCORES=u
P:require_storage{from={dwh.NAMES,dwh.SCORES}}
return P
"#,
        json!([{"identifier":1,"name":"one","score":10},{"identifier":2,"name":"two","score":20}]),
    );
}

/// A physical-layout refusal is contextualized at the requested column.
#[test]
fn an_unsupported_stored_layout_names_the_column_and_its_declaration() {
    let source = r#"
local s,dwh=tq.namespace('s'),tq.namespace('dwh')
tq.use(s);tq.set_default_namespace(s)
s.Person=tq.dimension{key=tq.Integer}
local P=s.Person

P:declare('value',tq.product{a=tq.Integer,b=tq.Integer}|tq.product{x=tq.Integer,y=tq.Integer})
P.flag=P.value:is(tq.product{a=tq.Integer,b=tq.Integer})
local t=P:materialized_as{database='snowflake',table='MIXED'}
t.ID=P.id.key[1];t.VALUE=P.value;dwh.MIXED=t
P:require_storage{from={dwh.MIXED}}
local out=P:with_namespace(tq.file_namespace('output'))
out.flag=P.flag
return out
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.check();
    let diagnostics = report["errors"].as_array().unwrap();
    assert!(
        diagnostics.iter().any(
            |error| error["message"]
                .as_str()
                .is_some_and(|message| message.contains(
                    "SQL is not built for the column VALUE of values without a common layout"
                ))
                && error["line"].as_u64().is_some_and(|line| line > 0)
                && error["path"]
                    .as_str()
                    .is_some_and(|path| path.ends_with("model.lua"))
        ),
        "{report}"
    );
    let output = model.command(&["sql", "demo/model.lua"]);
    assert!(!output.status.success());
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(
        message.contains("SQL is not built for the column VALUE of values without a common layout"),
        "{message}"
    );
    assert!(
        message.contains("display column flag") && message.contains("model.lua:13"),
        "{message}"
    );
    assert!(!message.contains("__typeql_"), "{message}");
}

/// An unread column contributes neither a projection nor a layout requirement.
#[test]
fn an_unread_column_needs_no_supported_physical_layout() {
    rows(
        r#"
s.Person=tq.dimension{key=tq.Integer}
local P=s.Person

P:declare('value',tq.product{a=tq.Integer,b=tq.Integer}|tq.Integer)
local t=tq.catalog{schema=P,rows={{ID=1,VALUE=10},{ID=2,VALUE=20}}}
t.ID=P.id.key[1];t.VALUE=P.value;dwh.MIXED=t
P:require_storage{from={dwh.MIXED}}
local out=P:with_namespace(O)
out.identifier=P.id.key[1]
return out
"#,
        json!([{"identifier":1},{"identifier":2}]),
    );
}

/// A stored scalar and a stored product are distinguished by their native kinds.
#[test]
fn a_stored_scalar_or_tuple_keeps_its_kind_and_components() {
    let sql = sql_of(
        r#"
s.Person=tq.dimension{key=tq.Integer}
local P=s.Person
local Pair=tq.product{a=tq.Integer,b=tq.Integer}

P:declare('value',Pair|tq.Integer)
local t=P:materialized_as{database='fixture',table='MIXED'}
t.ID=P.id.key[1];t.VALUE=P.value;dwh.MIXED=t
P:require_storage{from={dwh.MIXED}}
local out=P:with_namespace(O)
out.identifier=P.id.key[1];out.is_int=P.value:is(tq.Integer)
out.a=P:case{{P.value:is(Pair),P.value.a}}
out.number=P:case{{P.value:is(tq.Integer),P.value}}
return out
"#,
    );
    let fixture = json!({"tables":[{"database":"fixture","name":"MIXED",
        "fields":[{"name":"ID","kind":"integer"},{"name":"VALUE","kind":"any"}],
        "rows":[{"ID":1,"VALUE":10},{"ID":2,"VALUE":[3,4]}]}],
        "queries":[{"name":"stored scalar or tuple","sql":sql,"selector":true,"parameters":[],
            "expected":[{"identifier":1,"is_int":true,"a":null,"number":10},
                {"identifier":2,"is_int":false,"a":3,"number":null}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1, "{sql}");
}

/// A filter's predicate is an aggregate dependency of every consumer of it.
#[test]
fn aggregate_levels_follow_dependencies_through_a_filtered_set() {
    rows(
        r#"
local Day,day=base('Day',tq.Integer,{},{{ID=1},{ID=2}})
local date=day.id.key[1]:inverse(deal.id.key[1]:lt(4):choose(1,2))
local buyer=user.id.key[1]:inverse(deal.aid)
Day.u=deal.amt:sum{by=date}
User.a=(deal.amt/date.u):sum{by=buyer}
local Big=Deal:filter(buyer.a:gt(0))
Day.t=Big.amt:sum{by=day.id.key[1]:inverse(Big.id.key[1]:lt(4):choose(1,2))}
User.c=(deal.amt/date.t):sum{by=buyer}
local out=User:with_namespace(O)
out.identifier=user.id.key[1];out.c=User.c
return out
"#,
        json!([{"identifier":42,"c":1},{"identifier":7,"c":1}]),
    );
}

#[test]
fn an_incomplete_case_aggregates_over_union_parts_without_a_key() {
    rows(
        r#"
local out=tq.Unit:with_namespace(O)
out.n=A:case{{A:is(User),1}}:sum()
return out
"#,
        json!([{"n":2}]),
    );
}

#[test]
fn an_incomplete_case_aggregates_over_boolean_groups() {
    rows(
        r#"
local k=A:is(Bot)
local I=k:image{'bot'}
I.n=A:case{{A:is(User),1}}:sum{by=k}
I.score=A:case{{A:is(User),user.id.key[1]}}:sum{by=k}
return I
"#,
        json!([{"bot":false,"n":2,"score":49},{"bot":true,"n":null,"score":null}]),
    );
}

#[test]
fn an_incomplete_case_aggregates_over_nullable_boolean_groups() {
    rows(
        r#"
local Svc,svc=base('Svc',tq.String,{},{{ID='42'}})
local X=tq.one_of{User,Bot,Svc}
local k=X:case{{X:is(User),user.id.key[1]},{X:is(Bot),bot.id.key[1]}}:gt(8)
local I=k:image{'big'}
I.n=X:case{{X:is(User),1}}:sum{by=k}
return I
"#,
        json!([{"big":false,"n":1},{"big":true,"n":1}]),
    );
}

#[test]
fn an_incomplete_case_aggregates_over_mixed_scalar_groups() {
    rows(
        r#"
local Svc,svc=base('Svc',tq.String,{},{{ID='42'}})
local X=tq.one_of{User,Bot,Svc}
local k=X:case{{X:is(User),user.id.key[1]},{X:is(Bot),bot.id.key[1]},{X:is(Svc),svc.id.key[1]}}
local I=k:image()
I.n=X:count{by=k}
I.b=X:case{{X:is(Bot),1}}:sum{by=k}
return I
"#,
        json!([{"b":1,"n":2},{"b":null,"n":1},{"b":1,"n":1},{"b":null,"n":1}]),
    );
}

#[test]
fn an_incomplete_case_aggregates_over_integer_and_number_groups() {
    rows(
        r#"
local k=A:case{{A:is(User),user.id.key[1]-7},{A:is(Bot),bot.id.key[1]*0.0}}
local I=k:image()
I.n=A:count{by=k}
I.b=A:case{{A:is(Bot),1}}:sum{by=k}
return I
"#,
        json!([{"b":null,"n":1},{"b":2,"n":3}]),
    );
}

#[test]
fn an_incomplete_case_aggregates_over_a_product_with_union_roles() {
    rows(
        r#"
local P=tq.product{actor=A,other=User}
local F=P:filter(P.actor:is(Bot))
local out=tq.Unit:with_namespace(O)
out.n=P:case{{P.actor:is(User),P.actor.id.key[1]}}:max()
out.b=F:case{{F.actor:is(Bot),F.actor.id.key[1]}}:max()
return out
"#,
        json!([{"n":42,"b":42}]),
    );
}

/// Two product bindings coexist; the inner permutation keeps its own fact.
#[test]
fn a_nested_permuted_product_reads_its_own_metrics() {
    rows(
        r#"
s.Pair=tq.product{left=User,right=User}
local P=s.Pair
P.left_name=P.left.name
P.flipped=tq.tuple{left=P.right,right=P.left}:as_type(P)
s.Other=tq.product{a=Bot,b=tq.Unit}
s.Outer=tq.product{other=s.Other,pair=P}
local Q=s.Outer
local out=Q:with_namespace(O)
out.l=Q.pair.left.name;out.r=Q.pair.right.name
out.b=Q.other.a.id.key[1];out.x=Q.pair.flipped.left_name
return out
"#,
        json!([
         {"l":"u","r":"u","b":42,"x":"u"},{"l":"u","r":"u","b":8,"x":"u"},
         {"l":"u","r":"v","b":42,"x":"v"},{"l":"u","r":"v","b":8,"x":"v"},
         {"l":"v","r":"u","b":42,"x":"u"},{"l":"v","r":"u","b":8,"x":"u"},
         {"l":"v","r":"v","b":42,"x":"v"},{"l":"v","r":"v","b":8,"x":"v"}
        ]),
    );
}

#[test]
fn a_union_metric_reference_reuses_one_lookup_per_reachable_part() {
    let sql = sql_of(
        r#"
A.amt=deal.amt:sum{by=ref}
local out=Deal:with_namespace(O)
out.identifier=deal.id.key[1];out.a=ref.amt;out.b=ref.amt+1
return out
"#,
    );
    // Two lookups find the original references, two read the aggregate on
    // the parts, and two read the resulting values. Both output expressions
    // read the same value of each part.
    assert_eq!(structural_joins(&sql), 6, "{sql}");
    assert_sql_rows(
        &sql,
        json!([
            {"identifier":1,"a":10,"b":11}, {"identifier":2,"a":50,"b":51},
            {"identifier":3,"a":50,"b":51}, {"identifier":4,"a":40,"b":41},
            {"identifier":5,"a":null,"b":null}, {"identifier":6,"a":null,"b":null},
            {"identifier":7,"a":null,"b":null}
        ]),
    );
}

#[test]
fn a_pointwise_union_metric_reads_no_declaration_population() {
    let source = r#"
A.w=A:case{{A:is(User),1},default=2}
local out=Deal:with_namespace(O)
out.identifier=deal.id.key[1];out.w=ref.w
return out
"#;
    let sql = sql_of(source);
    assert!(!sql.contains("_metric\" AS ("), "{sql}");
    // Only the two inverse references read rows; the constant adds no read.
    assert_eq!(
        sql.lines().filter(|line| line.contains("JOIN")).count(),
        2,
        "{sql}"
    );
    rows(
        source,
        json!([
          {"identifier":1,"w":1},{"identifier":2,"w":2},{"identifier":3,"w":2},{"identifier":4,"w":1},
          {"identifier":5,"w":null},{"identifier":6,"w":null},{"identifier":7,"w":null}
        ]),
    );
}

#[test]
fn a_partial_boolean_metric_keeps_null_outside_its_domain_in_case() {
    rows(
        r#"
User.yes=User:case{{true,true}}
local out=tq.Unit:with_namespace(O)
out.v=A:case{{User.yes,1},default=10}:sum()
return out
"#,
        json!([{"v":22}]),
    );
}

/// Equal upper types do not prove equal declaration populations.
#[test]
fn same_typed_function_domains_are_grouped_only_by_their_exact_recipe() {
    rows(
        r#"
User.never=User:case{{true,false}}
s.Gold=User:filter(user.id.key[1]:eq(42))
s.Gold.gold=s.Gold:case{{true,true}}
local out=A:with_namespace(O)
out.bot=A:is(Bot)
out.identifier=A:case{{A:is(User),user.id.key[1]},{A:is(Bot),bot.id.key[1]}}
out.v=A:case{{User.never,0},{User.gold,1},default=3}
return out
"#,
        json!([
            {"bot":false,"identifier":42,"v":1},{"bot":false,"identifier":7,"v":3},
            {"bot":true,"identifier":42,"v":3},{"bot":true,"identifier":8,"v":3}
        ]),
    );
}

/// Fields shared by local descriptors still report the displayed descriptor.
#[test]
fn prepared_tuple_fields_keep_the_displayed_descriptors_rows() {
    rows(
        r#"
local I=user.id.key[1]:image{'key'}
I.bad=tq.tuple{a=I.key,b=I.key}
local J=user.id.key[1]:image{'key'}
J.extra=J.key+1
J.bad=I.bad
return J
"#,
        json!([
        {"key":42,"extra":43,"bad":"{\"a\":42,\"b\":42}"},
        {"key":7,"extra":8,"bad":"{\"a\":7,\"b\":7}"}
        ]),
    );
}

#[test]
fn filtered_cube_constant_axis_reuses_the_inline_input_predicate() {
    let sql = sql_of(
        r#"
local report=tq.use('probe_cube').build
local function axes(rows) return {kind=rows.isu:is_not():choose('all','none')} end
return report(Deal:filter(deal.isu),s,axes,{'kind'},{{},{'kind'}},{
  total=function(rows,key) return rows.amt:sum{by=key} end,
})
"#,
    );
    assert_eq!(sql.matches("GROUP BY GROUPING SETS").count(), 1, "{sql}");
    assert_eq!(sql.matches("SUM(").count(), 1, "{sql}");
    assert_sql_rows(
        &sql,
        json!([
            {"kind":"all","level":"","total":100},
            {"kind":"all","level":"kind","total":100}
        ]),
    );
}

#[test]
fn nested_case_uses_the_proven_last_arm_after_earlier_tests() {
    let sql = sql_of(
        r#"
local test=deal.isu:eq(deal.id.key[1]:gt(2))
local inner=Deal:case{{test,deal.amt},default=0}
local out=Deal:with_namespace(O)
out.v=Deal:case{{test,inner},default=deal.amt}
return out
"#,
    );
    assert!(!sql.contains("CASE ") && !sql.contains("\"ISU\""), "{sql}");
    assert_sql_rows(
        &sql,
        json!([
            {"v":10},{"v":20},{"v":30},{"v":40},{"v":50},{"v":60},{"v":70}
        ]),
    );

    // The test before the known TRUE still wins. A false or missing flag
    // takes the outer default, including on rows with an invalid cast.
    rows(
        r#"
local D,d=base('Guarded',tq.Integer,{b=tq.Bool|nil,raw=tq.String},{
 {ID=1,B=true,RAW='bad'},{ID=2,B=true,RAW='42'},
 {ID=3,B=false,RAW='bad'},{ID=4,RAW='bad'}})
local U,u=base('Account',tq.Number,{name=tq.String},{{ID=42,NAME='u'}})
local first=d.id.key[1]:eq(1)
local inner=D:case{{first,7},{d.b,11},default=13}
local key=D:case{{first,0},{d.b,d.raw:to_number()},default=17}
local out=D:with_namespace(O)
out.identifier=d.id.key[1]
out.v=D:case{{d.b,inner},default=5}
out.user=D:case{{d.b,u.id.key[1]:inverse(key).name},default='none'}
return out
"#,
        json!([
            {"identifier":1,"v":7,"user":null},{"identifier":2,"v":11,"user":"u"},
            {"identifier":3,"v":5,"user":"none"},{"identifier":4,"v":5,"user":"none"}
        ]),
    );
}

#[test]
fn a_nested_case_keeps_its_values_when_another_column_reads_its_input() {
    let common = r#"
local inner=A:case{{A:is(User),user.id.key[1]},{A:is(Bot),bot.id.key[1]}}
local outer=A:case{{A:is(User),inner+1},default=inner*2}
local out=A:with_namespace(O)
out.x=outer
"#;
    rows(
        &format!("{common}return out"),
        json!([{"x":43},{"x":8},{"x":84},{"x":16}]),
    );
    rows(
        &format!("{common}out.a=inner\nreturn out"),
        json!([
            {"a":42,"x":43},{"a":7,"x":8},{"a":42,"x":84},{"a":8,"x":16}
        ]),
    );
}

#[test]
fn a_reference_image_reads_a_metric_on_a_wider_union() {
    rows(
        r#"
A.w=5
local I=user.id.key[1]:inverse(deal.aid):image()
s.RefImage=I
local out=s.RefImage:with_namespace(O)
out.identifier=I.id.key[1];out.w=I.w;out.next=I.w+1
return out
"#,
        json!([{"identifier":42,"w":5,"next":6},{"identifier":7,"w":5,"next":6}]),
    );
}

#[test]
fn a_tuple_reference_image_groups_by_a_wider_union_metric() {
    rows(
        r#"
A.k=A:case{{A:is(User),user.id.key[1]},{A:is(Bot),bot.id.key[1]*1000}}
local I=tq.tuple{actor=ref,flag=deal.isu}:image()
local J=I.actor:image()
J.n=I:count{by=I.actor}
local K=J.k:image{"key"}
K.n=J.n:sum{by=J.k}
return K
"#,
        json!([{"key":42,"n":1},{"key":42000,"n":1},{"key":7,"n":1}]),
    );
}

#[test]
fn product_roles_have_distinct_aliases_beyond_the_first_relation() {
    rows(
        r#"
local P=tq.product{l=A,r=Bot,z=Bot}
local out=tq.Unit:with_namespace(O)
out.n=P:count();out.s=(P.r.id.key[1]+P.z.id.key[1]):sum()
return out
"#,
        json!([{"n":16,"s":800}]),
    );
}

#[test]
fn nested_product_roles_of_the_same_base_keep_their_own_bindings() {
    rows(
        r#"
A.k=A:case{{A:is(User),user.id.key[1]},{A:is(Bot),bot.id.key[1]}}
local P=tq.product{p=tq.product{l=A,r=A},z=Bot}
local K=P.z.id.key[1]:image{"key"}
K.n=P:count{by=P.z.id.key[1]}
K.s=(P.p.l.k+P.p.r.k):sum{by=P.z.id.key[1]}
return K
"#,
        json!([{"key":42,"n":16,"s":792},{"key":8,"n":16,"s":792}]),
    );
}

#[test]
fn all_six_aggregates_over_exact_null_have_no_observations() {
    rows(
        r#"
local v=Deal:case{{deal.aid:is(),deal.aid*2}}
local out=tq.Unit:with_namespace(O)
out.s=v:sum();out.a=v:avg();out.c=v:count()
out.u=v:uniq();out.lo=v:min();out.hi=v:max();out.n=Deal:count()
return out
"#,
        json!([{"s":null,"a":null,"c":null,"u":null,"lo":null,"hi":null,"n":7}]),
    );
}

#[test]
fn exact_null_aggregates_keep_their_group_keys() {
    rows(
        r#"
local v=Deal:case{{deal.aid:is(),deal.aid*2}}
local I=deal.isu:image{"key"}
I.s=v:sum{by=deal.isu};I.a=v:avg{by=deal.isu}
I.c=v:count{by=deal.isu};I.u=v:uniq{by=deal.isu}
I.lo=v:min{by=deal.isu};I.hi=v:max{by=deal.isu}
I.n=Deal:count{by=deal.isu}
return I
"#,
        json!([{"key":true,"s":null,"a":null,"c":null,"u":null,"lo":null,"hi":null,"n":3},
{"key":false,"s":null,"a":null,"c":null,"u":null,"lo":null,"hi":null,"n":3}]),
    );
}

#[test]
fn a_guard_narrows_computed_operands_before_binary_literal_validation() {
    rows(
        r#"
local k=A:case{{A:is(User),user.id.key[1]}}
local out=A:with_namespace(O)
out.s=A:case{{A:is(Bot),k..'a'},default='u'}
out.l=A:case{{A:is(Bot),'a'..k},default='u'}
out.a=A:case{{A:is(Bot),k+'bad'},default=1}
out.b=A:case{{A:is(Bot),'bad'-k},default=2}
out.c=A:case{{A:is(Bot),k*'bad'},default=3}
out.d=A:case{{A:is(Bot),'bad'/k},default=4}
return out
"#,
        json!([{"s":"u","l":"u","a":1,"b":2,"c":3,"d":4},
{"s":"u","l":"u","a":1,"b":2,"c":3,"d":4},
{"s":null,"l":null,"a":null,"b":null,"c":null,"d":null},
{"s":null,"l":null,"a":null,"b":null,"c":null,"d":null}]),
    );
}

#[test]
fn a_tuple_identity_allows_an_explicit_scalar_projection_in_a_union() {
    rows(
        r#"
s.K=tq.dimension{key=tq.product{a=tq.Integer,b=tq.String}}
local K=s.K
local k=K:with_namespace(s)

local t=tq.catalog{schema=K,rows={{A=42,B='x'}}}
t.A=k.id.key.a; t.B=k.id.key.b
dwh.K=t; k:require_storage{from={dwh.K}}
local out=Deal:with_namespace(O)
local found=k.id.key:inverse(tq.tuple{a=deal.aid,b=deal.id.key[1]:literal('x',tq.String)})
out.m=deal.isu:choose(found.id.key.a*2,deal.amt)
return out
"#,
        json!([{"m":84},{"m":20},{"m":30},{"m":null},{"m":null},{"m":60},{"m":null}]),
    );
}

#[test]
fn a_day_among_instants_is_widened_to_a_timestamp_in_the_projection() {
    rows(
        r#"
local out=Deal:with_namespace(O)
out.m=deal.isu:choose(deal.id.key[1]:literal('2024-05-01',tq.Day),
    deal.id.key[1]:literal('2024-05-01T12:30:00Z',tq.Time))
return out
"#,
        json!([{"m":"2024-05-01T00:00:00Z"},{"m":"2024-05-01T12:30:00Z"},
            {"m":"2024-05-01T12:30:00Z"},{"m":"2024-05-01T00:00:00Z"},
            {"m":"2024-05-01T00:00:00Z"},{"m":"2024-05-01T12:30:00Z"},{"m":null}]),
    );
}

#[test]
fn mixed_boolean_and_calendar_image_roles_keep_each_scalar_kind() {
    rows(
        r#"
local day=deal.id.key[1]:literal('2024-05-01',tq.Day)
local time=deal.id.key[1]:literal('2024-05-01T12:30:00Z',tq.Time)
local key=tq.tuple{identifier=deal.id.key[1],
    day=Deal:case{{deal.isu,deal.id.key[1]:eq(2)},default=day},
    time=Deal:case{{deal.isu,deal.id.key[1]:eq(2)},default=time}}
return key:image()
"#,
        json!([{"identifier":1,"day":"false","time":"false"},
            {"identifier":2,"day":"2024-05-01","time":"2024-05-01T12:30:00.000000000+00:00"},
            {"identifier":3,"day":"2024-05-01","time":"2024-05-01T12:30:00.000000000+00:00"},
            {"identifier":4,"day":"false","time":"false"},{"identifier":5,"day":"false","time":"false"},
            {"identifier":6,"day":"2024-05-01","time":"2024-05-01T12:30:00.000000000+00:00"},
            {"identifier":7,"day":"2024-05-01","time":"2024-05-01T12:30:00.000000000+00:00"}]),
    );
}

#[test]
fn a_reference_with_a_tuple_identity_is_displayed_as_json() {
    let source = format!(
        "{MODEL}{}",
        r#"
s.K=tq.dimension{key=tq.product{a=tq.Integer,b=tq.String}}
local K=s.K
local k=K:with_namespace(s)

local t=tq.catalog{schema=K,rows={{A=42,B='x'}}}
t.A=k.id.key.a; t.B=k.id.key.b
dwh.K=t; k:require_storage{from={dwh.K}}
local out=Deal:with_namespace(O)
out.bad=deal.isu:choose(k.id.key:inverse(tq.tuple{a=deal.aid,b=deal.id.key[1]:literal('x',tq.String)}),deal.amt)
return out
"#
    );
    let model = Model::new(&[("demo/model.lua", source.as_str())]);
    assert_errors(&model.rebuild(), &[]);
    let output = model.command(&["sql", "demo/model.lua"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn mixed_nominal_and_scalar_display_distinguishes_id_and_primitive() {
    rows(
        r#"
local out=Deal:with_namespace(O)
out.m=deal.isu:choose(user.id.key[1]:inverse(deal.aid),deal.amt)
out.n=deal.isu:choose(user.id.key[1]:inverse(deal.aid),deal.amt/2)
return out
"#,
        json!([{"m":actor_id("User",42),"n":actor_id("User",42)},{"m":"20","n":"10"},{"m":"30","n":"15"},
            {"m":actor_id("User",7),"n":actor_id("User",7)},{"m":null,"n":null},{"m":"60","n":"30"},{"m":null,"n":null}]),
    );
}

#[test]
fn mixed_display_is_preserved_in_image_roles_without_merging_typed_keys() {
    rows(
        r#"
local v=deal.isu:choose(user.id.key[1]:inverse(deal.aid),deal.aid)
local key=tq.tuple{v=v,flag=deal.id.key[1]:literal(true,tq.Bool)}
local I=key:image()
I.n=Deal:count{by=key}
return I
"#,
        json!([{"v":actor_id("User",42),"flag":true,"n":1},{"v":"42","flag":true,"n":2},
            {"v":actor_id("User",7),"flag":true,"n":1},{"v":null,"flag":true,"n":3}]),
    );
}

#[test]
fn mixed_partial_published_display_reads_the_id_and_scalar() {
    rows(
        r#"
Bot.mix=bot.id.key[1]:eq(42):choose(user.id.key[1]:inverse(bot.id.key[1]),bot.id.key[1])
local out=A:with_namespace(O)
out.m=A.mix
return out
"#,
        json!([{"m":null},{"m":null},{"m":actor_id("User",42)},{"m":"8"}]),
    );
}

#[test]
fn partial_nominal_union_display_uses_the_identity_carrier() {
    rows(
        r#"
Bot.mirror=bot.id.key[1]:eq(42):choose(user.id.key[1]:inverse(bot.id.key[1]),bot.id.key[1]:inverse(bot.id.key[1]))
local out=A:with_namespace(O)
out.m=A.mirror
return out
"#,
        json!([{"m":null},{"m":null},{"m":actor_id("User",42)},{"m":actor_id("Bot",8)}]),
    );
}

#[test]
fn total_nominal_union_display_keeps_distinct_system_ids() {
    rows(
        r#"
local out=Deal:with_namespace(O)
out.m=ref
return out
"#,
        json!([{"m":actor_id("User",42)},{"m":actor_id("Bot",42)},{"m":actor_id("Bot",42)},{"m":actor_id("User",7)},{"m":null},{"m":null},{"m":null}]),
    );
}

#[test]
fn a_partial_union_valued_display_column_keeps_null_outside_its_receiver() {
    rows(
        r#"
s.Eligible=User:filter(user.id.key[1]:gt(10))
local E=s.Eligible
E.label=E:case{{user.id.key[1]:eq(42),'u'},default=tq.unit}
return A:with_namespace(s:only{'label'})
"#,
        json!([{"label":"u"},{"label":null},{"label":null},{"label":null}]),
    );
}

#[test]
fn a_population_failure_locates_the_returned_local_set() {
    let source = r#"

local s=tq.namespace('s')
tq.use(s)
s.Missing=tq.dimension{key=tq.Integer}
s.Missing:with_namespace(s).identifier=s.Missing.id.key[1]
local I=s.Missing:filter(s.Missing.id.key[1]:gt(0))
local J=s.Missing:filter(s.Missing.id.key[1]:gt(1))
return J
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.check();
    assert!(
        messages(&report["errors"]).any(|message| message.contains("no storage is selected")),
        "{report}"
    );
    let reply = model.rpc_reply(
        "typeql/explorer",
        json!({"args":["--compile",json!({
        "selector":{"path":model.0.join("demo/model.lua")}
    }).to_string()]}),
    );
    let message = reply["error"]["message"]
        .as_str()
        .expect("population error");
    assert!(message.contains("no storage is selected"), "{message}");
    assert!(message.contains("model.lua:5"), "{message}");
    assert!(
        message.contains("returned at demo/model.lua:9"),
        "{message}"
    );
    assert!(!message.contains("model.lua:7"), "{message}");
    assert!(!message.contains("display column"), "{message}");
}

#[test]
fn year_to_number_returns_the_calendar_year_and_preserves_null() {
    rows(
        r#"
local Y,y=base('Years',tq.Integer,{year=tq.Year|nil},{
  {ID=1,YEAR='2026-01-01'},{ID=2,YEAR='1999-01-01'},{ID=3}})
local out=Y:with_namespace(O)
out.identifier=y.id.key[1]
out.year_number=y.year:to_number()
return out
"#,
        json!([{"identifier":1,"year_number":2026},{"identifier":2,"year_number":1999},{"identifier":3,"year_number":null}]),
    );
}

#[test]
fn tuple_display_encodes_named_positional_nested_and_null_values() {
    rows(
        r#"
local out=User:with_namespace(O)
out.identifier=user.id.key[1]
out.named=tq.tuple{buyer=user.id.key[1],amount=7.5}
out.positional=tq.tuple(user.id.key[1],'a"\\b')
out.nested=tq.tuple{key=tq.tuple(user.id.key[1],false),missing=user.name:literal(nil)}
out.unit=tq.tuple(tq.unit,user.id.key[1])
return out
"#,
        json!([
        {"identifier":42,"named":"{\"amount\":7.5,\"buyer\":42}","positional":"[42,\"a\\\"\\\\b\"]","nested":"{\"key\":[42,false],\"missing\":null}","unit":"[\"all\",42]"},
        {"identifier":7,"named":"{\"amount\":7.5,\"buyer\":7}","positional":"[7,\"a\\\"\\\\b\"]","nested":"{\"key\":[7,false],\"missing\":null}","unit":"[\"all\",7]"}
        ]),
    );
}

#[test]
fn tuple_display_preserves_reference_ids_and_typed_group_keys() {
    rows(
        r#"
local key=tq.tuple{actor=ref,amount=deal.amt}
local I=key:image()
I.total=deal.amt:sum{by=key}
I.json=tq.tuple{actor=I.actor,amount=I.amount}
O:with_fields_in(O).Groups=I
return O.Groups:with_namespace(O)
"#,
        json!([
        {"actor":actor_id("User",42),"amount":10,"json":format!(r#"{{"actor":{},"amount":10}}"#,actor_id("User",42)),"total":10},
        {"actor":actor_id("Bot",42),"amount":20,"json":format!(r#"{{"actor":{},"amount":20}}"#,actor_id("Bot",42)),"total":20},
        {"actor":actor_id("Bot",42),"amount":30,"json":format!(r#"{{"actor":{},"amount":30}}"#,actor_id("Bot",42)),"total":30},
        {"actor":actor_id("User",7),"amount":40,"json":format!(r#"{{"actor":{},"amount":40}}"#,actor_id("User",7)),"total":40},
        {"actor":null,"amount":50,"json":"{\"actor\":null,\"amount\":50}","total":50},
        {"actor":null,"amount":60,"json":"{\"actor\":null,\"amount\":60}","total":60},
        {"actor":null,"amount":70,"json":"{\"actor\":null,\"amount\":70}","total":70}
        ]),
    );
}

#[test]
fn returned_view_check_recomputes_after_another_modules_storage_changes() {
    let schema = "\nlocal s=tq.namespace('s'); s.D=tq.dimension{key=tq.Integer}\ns.D:with_namespace(s).identifier=s.D.id.key[1]\nreturn true\n";
    let storage = "\nlocal s=tq.use('s');local d=tq.namespace('dwh')\nlocal D=s.D:with_namespace(s)\nlocal t=tq.catalog{schema=s.D,rows={{ID=1}}};t.ID=D.id.key[1]\nd.D=t;D:require_storage{from={d.D}}\nreturn true\n";
    let view = "\n\nlocal s=tq.use('s')\nreturn s.D\n";
    let model = Model::new(&[
        ("demo/schema.lua", schema),
        ("demo/storage.lua", storage),
        ("demo/model.lua", view),
    ]);
    assert_errors(&model.rebuild(), &[]);
    model.save("demo/storage.lua", "return true\n");
    let broken = model.check();
    let errors = broken["errors"].as_array().unwrap();
    assert!(
        errors.iter().any(|error| error["path"]
            .as_str()
            .is_some_and(|path| path.ends_with("demo/model.lua"))
            && error["message"]
                .as_str()
                .is_some_and(|message| message.contains("no storage is selected"))),
        "{broken}"
    );
    assert_errors(&model.save("demo/storage.lua", storage), &[]);
}

#[test]
fn tuple_identities_recursively_display_reference_components() {
    {
        let actor = actor_id("User", 42);
        rows(
            r#"
s.K=tq.dimension{key=tq.Integer}
local K=s.K
local k=K:with_namespace(s)
k:declare('identifier',tq.product{actor=User,n=tq.Integer},{inverse=true})
local t=tq.catalog{schema=K,rows={{RID=1,A=42,N=1}}}
t.RID=k.id.key[1];t.A=k.identifier.actor.id.key[1];t.N=k.identifier.n
dwh.K=t;k:require_storage{from={dwh.K}}
local out=K:with_namespace(O)
out.identity=k.identifier
out.nested=tq.tuple{ok=true,ref=k.identifier:inverse(k.identifier):with_namespace(s).identifier}
return out
"#,
            json!([{"identity":format!("{{\"actor\":{actor},\"n\":1}}"),
                "nested":format!("{{\"ok\":true,\"ref\":{{\"actor\":{actor},\"n\":1}}}}") }]),
        );
    }
}

#[test]
fn tuple_choices_preserve_reference_components_and_identity_displays() {
    rows(
        r#"
local out=Deal:with_namespace(O)
out.identifier=deal.id.key[1]
out.mixed=deal.id.key[1]:eq(1):choose(tq.tuple{actor=ref,n=1},deal.id.key[1])
out.layouts=deal.id.key[1]:eq(1):choose(tq.tuple{actor=ref,n=1},tq.tuple{n=1,other=ref})
return out
"#,
        json!([
          {"identifier":1,"mixed":format!(r#"{{"actor":{},"n":1}}"#,actor_id("User",42)),"layouts":format!(r#"{{"actor":{},"n":1}}"#,actor_id("User",42))},
          {"identifier":2,"mixed":"2","layouts":format!(r#"{{"n":1,"other":{}}}"#,actor_id("Bot",42))},
          {"identifier":3,"mixed":"3","layouts":format!(r#"{{"n":1,"other":{}}}"#,actor_id("Bot",42))},
          {"identifier":4,"mixed":"4","layouts":format!(r#"{{"n":1,"other":{}}}"#,actor_id("User",7))},
          {"identifier":5,"mixed":"5","layouts":"{\"n\":1,\"other\":null}"},
          {"identifier":6,"mixed":"6","layouts":"{\"n\":1,\"other\":null}"},
          {"identifier":7,"mixed":"7","layouts":"{\"n\":1,\"other\":null}"}
        ]),
    );
    {
        let actor = actor_id("User", 42);
        rows(
            r#"
local out=Deal:with_namespace(O)
out.identifier=deal.id.key[1]
out.mixed=deal.id.key[1]:eq(1):choose(tq.tuple{actor=user.id.key[1]:inverse(deal.aid),n=1},deal.id.key[1])
return out
"#,
            json!([
              {"identifier":1,"mixed":format!("{{\"actor\":{actor},\"n\":1}}")},
              {"identifier":2,"mixed":"2"},{"identifier":3,"mixed":"3"},{"identifier":4,"mixed":"4"},
              {"identifier":5,"mixed":"5"},{"identifier":6,"mixed":"6"},{"identifier":7,"mixed":"7"}
            ]),
        );
    }
}

#[test]
fn tuple_display_encodes_dates_null_tuples_and_mixed_scalar_branches() {
    rows(
        r#"
local out=Deal:with_namespace(O)
local tuple=tq.tuple{date=deal.id.key[1]:literal('2026-01-01',tq.Day),flag=deal.isu}
out.identifier=deal.id.key[1]
out.key=deal.id.key[1]:eq(1):choose(tuple,deal.id.key[1])
out.null_tuple=deal.id.key[1]:eq(1):choose(tuple,nil)
return out
"#,
        json!([
        {"identifier":1,"key":"{\"date\":\"2026-01-01\",\"flag\":true}","null_tuple":"{\"date\":\"2026-01-01\",\"flag\":true}"},
        {"identifier":2,"key":"2","null_tuple":null},{"identifier":3,"key":"3","null_tuple":null},
        {"identifier":4,"key":"4","null_tuple":null},{"identifier":5,"key":"5","null_tuple":null},
        {"identifier":6,"key":"6","null_tuple":null},{"identifier":7,"key":"7","null_tuple":null}
        ]),
    );
}

#[test]
fn a_missing_ancestor_property_is_diagnosed_on_the_returned_view() {
    let source = format!(
        "{MODEL}{}",
        r#"
s.Small=tq.dimension(User)
local R=s.Small:with_namespace(s)
local t=tq.catalog{schema=s.Small,rows={{ID=42}}};t.ID=R.id.key[1];dwh.Small=t
R:with_namespace(s:only{'identifier'}):require_storage{from={dwh.Small}}
local out=s.Small:with_namespace(O)
out.name=R.name
return out
"#
    );
    let model = Model::new(&[("demo/model.lua", &source)]);
    let report = model.check();
    let errors = report["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 1, "{report}");
    assert!(
        errors[0]["message"]
            .as_str()
            .unwrap()
            .contains("property name, which is not stored for this set"),
        "{report}"
    );
    assert!(
        errors[0]["path"].as_str().unwrap().ends_with("model.lua"),
        "{report}"
    );
    assert_eq!(
        errors[0]["line"],
        source
            .lines()
            .position(|line| line == "out.name=R.name")
            .unwrap()
            + 1
    );
}

#[test]
fn a_computed_ancestor_property_uses_the_subsets_stored_key() {
    rows(
        r#"
User.bump=user.id.key[1]+1
s.Small=tq.dimension(User)
local R=s.Small:with_namespace(s)
local t=tq.catalog{schema=s.Small,rows={{ID=42}}};t.ID=R.id.key[1];dwh.Small=t
R:with_namespace(s:only{'identifier'}):require_storage{from={dwh.Small}}
local out=s.Small:with_namespace(O)
out.bump=R.bump
return out
"#,
        json!([{"bump":43}]),
    );
}

#[test]
fn an_inverse_over_product_rows_requires_a_proven_injective_metric() {
    let source = format!(
        "{MODEL}{}",
        r#"
local P=tq.product{user=User,bot=Bot}
local k=tq.tuple(P.user,P.bot)
local found=k:inverse(tq.tuple(user.id.key[1]:inverse(deal.aid),bot.id.key[1]:inverse(deal.aid)))
local out=Deal:with_namespace(O);out.found=found
return out
"#
    );
    let model = Model::new(&[("demo/model.lua", &source)]);
    let report = model.rebuild();
    assert!(
        messages(&report["errors"]).any(|message| message == "metric is not invertible"),
        "{report}"
    );
    assert!(
        report["errors"]
            .as_array()
            .unwrap()
            .iter()
            .all(|error| error["path"]
                .as_str()
                .is_some_and(|path| path.ends_with("model.lua"))
                && error["line"].as_u64().is_some_and(|line| line > 0)),
        "{report}"
    );
}

#[test]
fn every_checked_returned_view_in_the_phase_boundary_corpus_builds_sql() {
    for (body, accepted) in [
        ("return User:with_namespace(s:only{'identifier'})",true),
        ("local out=User:with_namespace(O);out.tuple=tq.tuple(user.id.key[1],user.name);return out",true),
        ("local I=tq.tuple{buyer=user.id.key[1],note=user.name}:image();I.count=user.id.key[1]:count{by=tq.tuple{buyer=user.id.key[1],note=user.name}};return I",true),
        ("s.Unbound=tq.dimension{key=tq.Integer};s.Unbound:with_namespace(s):declare('key',tq.Integer,{inverse=true});return s.Unbound",false),
    ] {
        let source=format!("{MODEL}\n{body}\n");
        let model=Model::new(&[("demo/model.lua", &source)]);
        let check=model.command(&["check"]);
        assert_eq!(check.status.success(),accepted,"{body}: {} {}",String::from_utf8_lossy(&check.stdout),String::from_utf8_lossy(&check.stderr));
        let sql=model.command(&["sql", "demo/model.lua"]);
        assert_eq!(sql.status.success(),accepted,"{body}: {}",String::from_utf8_lossy(&sql.stderr));
    }
    let sdk = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    for (files, entry) in [
        (
            vec![
                (
                    "examples/dimensions/schema.lua",
                    "examples/dimensions/schema.lua",
                ),
                (
                    "examples/dimensions/storage.lua",
                    "examples/dimensions/storage.lua",
                ),
                (
                    "examples/dimensions/main.lua",
                    "examples/dimensions/main.lua",
                ),
            ],
            "return tq.namespace('dimension_queries').profiles:with_namespace(tq.namespace('dimension_query.profiles'))".to_owned(),
        ),
        (
            vec![("support.lua", "spec/snowflake_conformance/support.lua")],
            fs::read_to_string(
                sdk.join("spec/snowflake_conformance/models/52_tuple_json_display.lua"),
            )
            .unwrap(),
        ),
    ] {
        let owned = files
            .into_iter()
            .map(|(target, source)| {
                (
                    target.to_owned(),
                    fs::read_to_string(sdk.join(source)).unwrap(),
                )
            })
            .chain(std::iter::once(("demo/model.lua".to_owned(), entry)))
            .collect::<Vec<_>>();
        let borrowed = owned
            .iter()
            .map(|(path, source)| (path.as_str(), source.as_str()))
            .collect::<Vec<_>>();
        let model = Model::new(&borrowed);
        let check = model.command(&["check"]);
        assert!(
            check.status.success(),
            "{} {}",
            String::from_utf8_lossy(&check.stdout),
            String::from_utf8_lossy(&check.stderr)
        );
        let sql = model.command(&["sql", "demo/model.lua"]);
        assert!(
            sql.status.success(),
            "{}",
            String::from_utf8_lossy(&sql.stderr)
        );
    }
}

#[test]
fn a_fact_of_an_unheld_population_is_diagnosed_on_return() {
    for value in ["Bot", "user.id.key[1]:image()"] {
        let source =
            format!("{MODEL}\nlocal out=User:with_namespace(O)\nout.fact={value}\nreturn out\n");
        let model = Model::new(&[("demo/model.lua", &source)]);
        let report = model.check();
        let errors = report["errors"].as_array().unwrap();
        assert_eq!(errors.len(), 1, "{report}");
        assert!(
            errors[0]["message"]
                .as_str()
                .unwrap()
                .contains("a fact from a set unavailable in this view"),
            "{report}"
        );
        assert!(
            errors[0]["path"].as_str().unwrap().ends_with("model.lua"),
            "{report}"
        );
        assert_eq!(
            errors[0]["line"],
            source
                .lines()
                .position(|line| line.starts_with("out.fact="))
                .unwrap()
                + 1
        );
    }
}

#[test]
fn equal_tuple_json_labels_do_not_merge_typed_groups() {
    rows(
        r#"
local k=Deal:case{{deal.id.key[1]:eq(1),tq.tuple(tq.unit,0)},{deal.id.key[1]:eq(2),tq.tuple('all',0)}}
local I=k:image{'marker','zero'}
I.n=deal.id.key[1]:count{by=k}
I.json=tq.tuple(I.marker,I.zero)
return I
"#,
        json!([
        {"marker":"all","zero":0,"n":1,"json":"[\"all\",0]"},
        {"marker":"all","zero":0,"n":1,"json":"[\"all\",0]"}
        ]),
    );
}

const RECOVERED_SCALAR_WITH_IMAGE: &str = r#"
local I=user.id.key[1]:image{'key'}
I.double=I.key*2
s.Image=I
s.N=tq.dimension(tq.Integer)
local N=s.N:with_namespace(s)
N:declare('native',tq.Integer,{inverse=true})
local t=tq.catalog{schema=s.N,rows={{ID=42},{ID=7},{ID=8}}};t.ID=N.native;dwh.N=t
N:with_namespace(s:only{'native'}):require_storage{from={dwh.N}}
local out=s.N:with_namespace(O)
out.native=N.native
"#;

#[test]
fn a_visible_image_projection_is_not_the_identity_of_another_scalar_set() {
    rows(
        &format!("{RECOVERED_SCALAR_WITH_IMAGE}return out"),
        json!([{"native":42},{"native":7},{"native":8}]),
    );
}

#[test]
fn an_image_metric_on_recovered_scalar_rows_is_diagnosed_on_return() {
    let source = format!("{MODEL}{RECOVERED_SCALAR_WITH_IMAGE}out.result=N.double\nreturn out\n");
    let model = Model::new(&[("demo/model.lua", &source)]);
    let report = model.check();
    let errors = report["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 1, "{report}");
    assert!(
        errors[0]["message"]
            .as_str()
            .unwrap()
            .contains("a metric whose input set is unavailable in this view"),
        "{report}"
    );
    assert!(
        errors[0]["path"].as_str().unwrap().ends_with("model.lua"),
        "{report}"
    );
    assert_eq!(
        errors[0]["line"],
        source
            .lines()
            .position(|line| line == "out.result=N.double")
            .unwrap()
            + 1
    );
}

#[test]
fn an_inverse_of_a_filtered_partitioned_population_uses_every_target_scope() {
    rows(
        r#"
s.Event=tq.dimension{key=tq.Integer}
local e=s.Event:with_namespace(s)
e:declare('identifier',tq.product{a=tq.String|nil,b=tq.Integer},{inverse=true})
e:declare('kind',tq.value(tq.String,'p1')|tq.value(tq.String,'p2'))
e:declare('day',tq.Integer)
local sources={}
for i,route in ipairs{'p1','p2'} do
 local Part=s.Event:filter(e.kind:eq(route))
 local t=tq.catalog{schema=Part,rows={{RID=i,ID=i,DAY=i*10},{RID=i+10,ID=i+10,A='x',DAY=i*100}}}
 t.RID=e.id.key[1];t.ID=e.identifier.b;t.A=e.identifier.a;t.DAY=e.day
 dwh['E'..i]=t;sources[#sources+1]=dwh['E'..i]
end
e:require_storage{from=sources}
local F=s.Event:filter(e.day:gt(15))
local f=F:with_namespace(s)
local found=f.identifier:inverse(tq.tuple{a=tq.value(tq.String|nil,nil),b=deal.id.key[1]})
local out=Deal:with_namespace(O)
out.identifier=deal.id.key[1]
out.found=found
return out
"#,
        json!([
        {"identifier":1,"found":null},{"identifier":2,"found":actor_id("Event",2)},{"identifier":3,"found":null},
        {"identifier":4,"found":null},{"identifier":5,"found":null},{"identifier":6,"found":null},{"identifier":7,"found":null}
        ]),
    );
}

#[test]
fn an_aggregate_lookup_preserves_the_filtered_parts_row_layout() {
    rows(
        r#"
local a,b,c=tq.value(tq.String,'a'),tq.value(tq.String,'b'),tq.value(tq.String,'c')
s.Event=tq.dimension{key=tq.product{route=a|b|c,native=tq.Integer}}
local e=s.Event:with_namespace(s)
e:declare('amount',tq.Integer)
local sources={}
for i,route in ipairs{'a','b','c'} do
 local part=s.Event:filter(e.id.key.route:eq(route))
 local t=tq.catalog{schema=part,rows={{ID=i,AMOUNT=10},{ID=i+1,AMOUNT=20}}}
 t.ID=e.id.key.native;t.AMOUNT=e.amount
 dwh['Event'..i]=t
 sources[i]=dwh['Event'..i]
end
e:require_storage{from=sources}
s.Big=s.Event:filter(e.amount:gt(15))
local big=s.Big:with_namespace(s)
local key=tq.tuple{route=deal.id.key[1]:literal('a',a),native=deal.id.key[1]}
local found=big.id.key:inverse(key)
local out=Deal:with_namespace(O)
out.identifier=deal.id.key[1]
out.n=Deal:count{by=found}:at(found)
out.has=found:is_not()
return out
"#,
        json!([
            {"identifier":1,"n":null,"has":false},{"identifier":2,"n":1,"has":true},
            {"identifier":3,"n":null,"has":false},{"identifier":4,"n":null,"has":false},
            {"identifier":5,"n":null,"has":false},{"identifier":6,"n":null,"has":false},
            {"identifier":7,"n":null,"has":false}
        ]),
    );
}

#[test]
fn physical_read_facts_and_partial_union_inverses_fail_before_sql() {
    for (body, message) in [
        (
            r#"
local raw
local t=User:materialized_as{database='db',table='LEAK'}
t.ID=user.id.key[1]
t:with_inverse(function(rows) raw=rows; return rows:filter(rows.ID:gt(0)) end)
dwh.LEAK=t
local out=User:with_namespace(O)
out.fact=raw
return out
"#,
            "expected a scalar expression",
        ),
        (
            r#"
local U=tq.one_of{User,Bot}
local only=tq.file_namespace('user_key')
User:with_namespace(only).key=user.id.key[1]
local key=U:with_namespace(only).key
local out=Deal:with_namespace(O)
out.found=key:inverse(deal.aid)
return out
"#,
            "metric is not invertible",
        ),
    ] {
        let source = format!("{MODEL}{body}");
        let model = Model::new(&[("demo/model.lua", &source)]);
        let report = model.check();
        assert_errors(&report, &[message]);
        let error = &report["errors"][0];
        assert!(
            error["path"].as_str().unwrap().ends_with("model.lua"),
            "{report}"
        );
        assert!(error["line"].as_u64().unwrap() > 0, "{report}");
    }
}

#[test]
fn non_year_temporal_to_number_is_rejected_at_declaration() {
    for (kind, literal) in [
        ("Day", "2026-05-01"),
        ("Date", "2026-05-01"),
        ("Time", "2026-05-01T01:00:00+00:00"),
        ("DateTime", "2026-05-01T01:00:00+00:00"),
        ("Month", "2026-05-01"),
        ("Hour", "2026-05-01T01:00:00+00:00"),
        ("Week", "2026-05-04"),
        ("Quarter", "2026-04-01"),
    ] {
        for expression in [
            "d.v".to_owned(),
            format!("d.id.key[1]:literal('{literal}',tq.{kind})"),
        ] {
            let source = format!("{MODEL}\nlocal D,d=base('Temporal',tq.Integer,{{v=tq.{kind}}},{{}})\nlocal out=D:with_namespace(O)\nout.bad={expression}:to_number()\nreturn out\n");
            let model = Model::new(&[("demo/model.lua", &source)]);
            let check = model.check();
            let errors = check["errors"].as_array().unwrap();
            assert!(
                errors.iter().any(|e| e["line"]
                    == source
                        .lines()
                        .position(|l| l.starts_with("out.bad="))
                        .unwrap()
                        + 1
                    && e["message"].as_str().unwrap().contains("has no to_number")),
                "{kind}, {expression}: {check}"
            );
        }
    }
}

#[test]
fn tuple_inverse_disjoint_scalar_roles_can_only_match_on_two_nulls() {
    rows(
        r#"
s.Pair = tq.dimension{key=tq.Integer}
local p = s.Pair:with_namespace(s)
p:declare("key", tq.product{rack=tq.Integer,slot=tq.Integer|nil}, {inverse=true})
p:declare("label", tq.String)
local t = tq.catalog{schema=s.Pair, rows={{R=1,S=9,L="number"},{R=1,L="missing"}}}
t.R=p.key.rack
t.S=p.key.slot
t.L=p.label
dwh.PAIRS=t
local D,d = base("Input",tq.Integer,{rack=tq.Integer,slot=tq.String|nil},{
    {ID=1,RACK=1,SLOT="9"},{ID=2,RACK=1},{ID=3,RACK=1,SLOT="text"},{ID=4,RACK=2}
})
local found = p.key:inverse(tq.tuple{rack=d.rack,slot=d.slot})
local out = D:with_namespace(O)
out.identifier = d.id.key[1]
out.label = found:with_namespace(s).label
return out
"#,
        json!([
            {"identifier":1,"label":null},{"identifier":2,"label":"missing"},
            {"identifier":3,"label":null},{"identifier":4,"label":null}
        ]),
    );
}

#[test]
fn tuple_inverse_is_null_outside_the_image_including_nullable_components() {
    rows(
        r#"
s.K=tq.dimension{key=tq.Integer}
local k=s.K:with_namespace(s)
k:declare('identifier',tq.product{a=tq.Integer|nil,b=tq.String|nil},{inverse=true})
local t=tq.catalog{schema=s.K,rows={{RID=1,A=1,B='x'}}}
t.RID=k.id.key[1];t.A=k.identifier.a;t.B=k.identifier.b;dwh.K=t;k:require_storage{from={dwh.K}}
local D,d=base('Probe',tq.Integer,{a=tq.Integer|nil,b=tq.String|nil},{
 {ID=1,A=1,B='x'},{ID=2,A=2,B='x'},{ID=3,A=3},{ID=4}})
local ref=k.identifier:inverse(tq.tuple{a=d.a,b=d.b})
local out=D:with_namespace(O)
local value=ref:with_namespace(s).identifier
out.identifier=d.id.key[1];out.ref=value;out.json=tq.tuple(value,d.id.key[1])
return out
"#,
        json!([
        {"identifier":1,"ref":"{\"a\":1,\"b\":\"x\"}","json":"[{\"a\":1,\"b\":\"x\"},1]"},
        {"identifier":2,"ref":null,"json":"[null,2]"},
        {"identifier":3,"ref":null,"json":"[null,3]"},
        {"identifier":4,"ref":null,"json":"[null,4]"}
        ]),
    );
}

#[test]
fn lag_of_union_reference_preserves_identity_for_equality_and_tuple_display() {
    rows(
        r#"
local prev=ref:lag{order_by=deal.id.key[1]}
local out=Deal:with_namespace(O)
out.identifier=deal.id.key[1];out.ref=prev;out.eq=prev:eq(user.id.key[1]:inverse(42));out.json=tq.tuple(prev,deal.id.key[1])
return out
"#,
        json!([
        {"identifier":1,"ref":null,"eq":null,"json":"[null,1]"},
        {"identifier":2,"ref":actor_id("User",42),"eq":true,"json":format!("[{},2]",actor_id("User",42))},
        {"identifier":3,"ref":actor_id("Bot",42),"eq":false,"json":format!("[{},3]",actor_id("Bot",42))},
        {"identifier":4,"ref":actor_id("Bot",42),"eq":false,"json":format!("[{},4]",actor_id("Bot",42))},
        {"identifier":5,"ref":actor_id("User",7),"eq":false,"json":format!("[{},5]",actor_id("User",7))},
        {"identifier":6,"ref":null,"eq":null,"json":"[null,6]"},
        {"identifier":7,"ref":null,"eq":null,"json":"[null,7]"}
        ]),
    );
}

#[test]
fn tuple_union_reference_preserves_each_alternatives_json_type() {
    rows(
        r#"
local out=Deal:with_namespace(O)
out.identifier=deal.id.key[1];out.ref=ref;out.json=tq.tuple(ref,deal.id.key[1])
return out
"#,
        json!([
        {"identifier":1,"ref":actor_id("User",42),"json":format!("[{},1]",actor_id("User",42))},
        {"identifier":2,"ref":actor_id("Bot",42),"json":format!("[{},2]",actor_id("Bot",42))},
        {"identifier":3,"ref":actor_id("Bot",42),"json":format!("[{},3]",actor_id("Bot",42))},
        {"identifier":4,"ref":actor_id("User",7),"json":format!("[{},4]",actor_id("User",7))},
        {"identifier":5,"ref":null,"json":"[null,5]"},
        {"identifier":6,"ref":null,"json":"[null,6]"},
        {"identifier":7,"ref":null,"json":"[null,7]"}
        ]),
    );
}

#[test]
fn catalog_nul_strings_build_executable_sql_and_valid_tuple_json() {
    let body = r#"
local D,d=base('Nul',tq.Integer,{v=tq.String},{{ID=1,V='a\0b'}})
local out=D:with_namespace(O);out.v=d.v;out.json=tq.tuple(d.v,d.id.key[1]);return out
"#;
    assert!(!sql_of(body).contains('\0'));
    rows(body, json!([{"v":"a\0b","json":"[\"a\\u0000b\",1]"}]));
}

#[test]
fn year_number_uses_utc_on_both_sides_of_the_year_boundary() {
    rows(
        r#"
local out=User:with_namespace(O)
out.before=user.id.key[1]:literal('2026-01-01T00:30:00+02:00',tq.DateTime):to_year():to_number()
out.after=user.id.key[1]:literal('2025-12-31T23:30:00-02:00',tq.DateTime):to_year():to_number()
return out
"#,
        json!([{"before":2025,"after":2026},{"before":2025,"after":2026}]),
    );
}

#[test]
fn declaration_errors_do_not_hide_independent_returned_view_diagnostics() {
    let model=Model::new(&[
        ("demo/model.lua", "return true"),
        ("demo/bad.lua", "local ns=tq.namespace('bad');ns.X=nil;return true"),
        ("demo/view.lua", "local ns=tq.namespace('view');ns.Items=tq.dimension{key=tq.Integer};return ns.Items"),
    ]);
    let report = model.check();
    let errors = report["errors"].as_array().unwrap();
    assert!(
        errors
            .iter()
            .any(|e| e["path"].as_str().unwrap().ends_with("demo/bad.lua")),
        "{report}"
    );
    assert!(
        errors
            .iter()
            .any(|e| e["path"].as_str().unwrap().ends_with("demo/view.lua")
                && e["message"]
                    .as_str()
                    .unwrap()
                    .contains("no storage is selected")),
        "{report}"
    );
}

#[test]
fn year_number_observes_utc_year_boundaries() {
    rows(
        r#"
local D,d=base('Instants',tq.Integer,{at=tq.DateTime},{
 {ID=1,AT='2026-01-01T00:30:00+02:00'},
 {ID=2,AT='2025-12-31T23:30:00-02:00'},
 {ID=3,AT='2000-01-01T00:00:00+00:00'}})
local out=D:with_namespace(O);out.identifier=d.id.key[1];out.year=d.at:to_year():to_number();return out
"#,
        json!([{"identifier":1,"year":2025},{"identifier":2,"year":2026},{"identifier":3,"year":2000}]),
    );
}

#[test]
fn duplicate_file_namespace_exports_hide_the_wire_key() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"
local ns=tq.file_namespace('output')
ns.Rows=tq.dimension{key=tq.Integer}
ns.Rows=tq.dimension{key=tq.Integer}
return true"#,
    )]);
    let report = model.check();
    let errors = report["errors"].as_array().unwrap();
    assert!(
        errors.iter().any(|e| e["message"]
            .as_str()
            .unwrap()
            .contains("duplicate export file namespace \"output\".Rows")),
        "{report}"
    );
    for e in errors {
        let message = e["message"].as_str().unwrap();
        assert!(
            !message.contains("file-named:") && !message.contains("/home/"),
            "{message}"
        );
    }
}

#[test]
fn tuple_native_numeric_text_preserves_json_numbers() {
    let sql = sql_of(
        r#"
local D,d=base('Numbers',tq.Integer,{n=tq.Number},{
 {ID=1,N=7.5},{ID=2,N=1e30},{ID=3,N=1e-10},{ID=4,N=-0.5},{ID=5,N=0}})
local out=D:with_namespace(O);out.identifier=d.id.key[1];out.json=tq.tuple(d.n,d.id.key[1]);return out
"#,
    );
    let expected = json!([
    {"identifier":1,"json":"[7.5,1]"},
    {"identifier":2,"json":"[1000000000000000000000000000000,2]"},
    {"identifier":3,"json":"[0.0000000001,3]"},
    {"identifier":4,"json":"[-0.5,4]"},
    {"identifier":5,"json":"[0,5]"}
    ]);
    assert_eq!(
        sql_execution::check(
            &json!({"tables":[],"queries":[{"name":"native numeric JSON", "sql":sql, "selector":true,"parameters":[],"native_numeric_json_columns":["json"],"expected":expected}]}),
            false
        ),
        1
    );
}

#[test]
fn a_builtin_without_enumerable_storage_does_not_expose_sdk_paths() {
    let model = Model::new(&[(
        "demo/model.lua",
        "return tq.Integer",
    )]);
    let check = model.check();
    let errors = check["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 1, "{check}");
    let message = errors[0]["message"].as_str().unwrap();
    assert!(
        message.contains("Integer") || message.contains("Number"),
        "{message}"
    );
    assert!(
        !message.contains("/home/")
            && !message.contains("lua/typeql/")
            && !message.contains("typeql/dimensions/"),
        "{message}"
    );
    assert_eq!(errors[0]["line"], 1);
}

#[test]
fn tuple_inverse_absence_survives_counts_groups_and_images() {
    rows(
        r#"
s.K=tq.dimension{key=tq.Integer}
local k=s.K:with_namespace(s)
k:declare('identifier',tq.product{a=tq.Integer|nil,b=tq.String|nil},{inverse=true})
local t=tq.catalog{schema=s.K,rows={{RID=1,A=1,B='x'}}}
t.RID=k.id.key[1];t.A=k.identifier.a;t.B=k.identifier.b;dwh.K=t;k:require_storage{from={dwh.K}}
local D,d=base('Probes',tq.Integer,{a=tq.Integer|nil,b=tq.String|nil},{
 {ID=1,A=1,B='x'},{ID=2,A=2,B='x'},{ID=3,A=3},{ID=4}})
local ref=k.identifier:inverse(tq.tuple{a=d.a,b=d.b})
local out=tq.Unit:with_namespace(O)
out.n=ref:count();out.groups=D:count{by=ref}:count();out.image=ref:image():count()
return out
"#,
        json!([{"n":1,"groups":1,"image":1}]),
    );
}

#[test]
fn tuple_scalar_unions_preserve_json_kinds() {
    rows(
        r#"
local out=Deal:with_namespace(O)
out.identifier=deal.id.key[1]
out.number=tq.tuple(deal.id.key[1]:eq(1):choose(deal.amt,tq.unit),1)
out.boolean=tq.tuple(deal.id.key[1]:eq(1):choose(true,tq.unit),1)
out.mixed=tq.tuple(Deal:case{{deal.id.key[1]:eq(1),deal.amt},default=deal.id.key[1]:literal('x',tq.String)},1)
return out
"#,
        json!([
            {"identifier":1,"number":"[10,1]","boolean":"[true,1]","mixed":"[10,1]"},
            {"identifier":2,"number":"[\"all\",1]","boolean":"[\"all\",1]","mixed":"[\"x\",1]"},
            {"identifier":3,"number":"[\"all\",1]","boolean":"[\"all\",1]","mixed":"[\"x\",1]"},
            {"identifier":4,"number":"[\"all\",1]","boolean":"[\"all\",1]","mixed":"[\"x\",1]"},
            {"identifier":5,"number":"[\"all\",1]","boolean":"[\"all\",1]","mixed":"[\"x\",1]"},
            {"identifier":6,"number":"[\"all\",1]","boolean":"[\"all\",1]","mixed":"[\"x\",1]"},
            {"identifier":7,"number":"[\"all\",1]","boolean":"[\"all\",1]","mixed":"[\"x\",1]"}
        ]),
    );
}

#[test]
fn aggregates_read_window_results_from_an_earlier_stage() {
    rows(
        r#"
local out=tq.Unit:with_namespace(O)
local prev=deal.amt:lag{order_by=deal.id.key[1]}
out.c=prev:count()
out.s=prev:sum()
out.u=prev:uniq()
return out
"#,
        json!([{"c":6,"s":210,"u":6}]),
    );
}

#[test]
fn a_declaration_error_does_not_hide_an_independent_view_in_the_same_file() {
    let source =
        format!("{MODEL}\ns.Ghost=tq.dimension{{key=tq.Integer}}\nUser.bad=user.id.key[1]+'bad'\nreturn s.Ghost\n");
    let model = Model::new(&[("demo/model.lua", &source)]);
    let checked = model.check();
    let messages = messages(&checked["errors"]).collect::<Vec<_>>();
    assert!(
        messages
            .iter()
            .any(|message| message.contains("no storage is selected for set Ghost")),
        "{checked}"
    );
    assert!(messages.len() >= 2, "{checked}");
}

#[test]
fn tuple_json_keeps_large_integer_digits() {
    rows(
        r#"
local Q,q=base('Huge',tq.Integer,{v=tq.Integer},{{ID=1,V=9007199254740993},{ID=2,V=2}})
local out=Q:with_namespace(O)
out.json=tq.tuple(q.v,q.id.key[1])
out.mixed=tq.tuple(Q:case{{q.id.key[1]:eq(1),q.v},default=q.id.key[1]:literal(2.5,tq.Number)},q.id.key[1])
return out
"#,
        json!([{"json":"[9007199254740993,1]","mixed":"[9007199254740993,1]"},{"json":"[2,2]","mixed":"[2.5,2]"}]),
    );
}

#[test]
fn repeated_division_tuple_formatting_returns_rows() {
    for number in [false, true] {
        let body = |operator| {
            let mut source = if number {
                String::from("local T,t=base('DecimalRows',tq.Integer,{x=tq.Number},{{ID=1,X=10},{ID=2,X=20},{ID=3,X=30},{ID=4,X=40},{ID=5,X=50},{ID=6,X=60},{ID=7,X=70}})\nlocal out=T:with_namespace(O)\n")
            } else {
                String::from("local out=Deal:with_namespace(O)\n")
            };
            let measure = if number { "t.x" } else { "deal.amt" };
            for i in 1..=50 {
                source.push_str(&format!("out.v{i}=tq.tuple({measure} {operator} 2,{i})\n"));
            }
            source.push_str("return out\n");
            source
        };
        let division = sql_of(&body("/"));
        let expected = (1..=7)
            .map(|id| {
                let mut row = serde_json::Map::new();
                for i in 1..=50 {
                    row.insert(format!("v{i}"), json!(format!("[{},{}]", id * 5, i)));
                }
                Value::Object(row)
            })
            .collect::<Vec<_>>();
        assert_eq!(
            sql_execution::check(
                &json!({"tables":[],"queries":[{"name":"repeated division", "sql":division,"parameters":[],"expected":expected}]}),
                false
            ),
            1
        );
    }
}

#[test]
fn forty_fallible_uses_keep_case_and_row_filter_guards() {
    for value in [
        "100/q.x",
        "q.raw:to_number()",
        "q.at:to_timezone(q.zone):to_year():to_number()",
    ] {
        for filtered in [false, true] {
            let mut source = String::from(
                r#"
local Q,q=base('Guarded',tq.Integer,{x=tq.Integer,raw=tq.String,ok=tq.Bool,at=tq.Time,zone=tq.String},{
 {ID=1,X=2,RAW='12',OK=true,AT=tq.value(tq.Time,'2026-01-01T10:00:00Z'),ZONE='UTC'},{ID=2,X=0,RAW='invalid',OK=false,AT=tq.value(tq.Time,'2026-01-01T10:00:00Z'),ZONE='Mars/Phobos'}})
"#,
            );
            source.push_str(if filtered {
                "s.GuardedKept=Q:filter(q.ok)\nlocal out=s.GuardedKept:with_namespace(O)\n"
            } else {
                "local out=Q:with_namespace(O)\n"
            });
            source.push_str(&format!(
                "local value={}\n",
                if filtered {
                    value.to_owned()
                } else {
                    format!("Q:case{{{{q.ok,{value}}}}}")
                }
            ));
            for i in 1..=40 {
                source.push_str(&format!("out.v{i}=value\n"));
            }
            source.push_str("return out\n");
            let mut good = serde_json::Map::new();
            let mut bad = serde_json::Map::new();
            for i in 1..=40 {
                good.insert(
                    format!("v{i}"),
                    json!(if value == "100/q.x" {
                        50
                    } else if value == "q.raw:to_number()" {
                        12
                    } else {
                        2026
                    }),
                );
                bad.insert(format!("v{i}"), Value::Null);
            }
            let mut expected = vec![Value::Object(good)];
            if !filtered {
                expected.push(Value::Object(bad));
            }
            rows(&source, Value::Array(expected));
        }
    }
}

#[test]
fn window_values_inside_grouping_keys_use_the_prior_row_stage() {
    rows(
        r#"
local out=Deal:with_namespace(O)
local previous=deal.amt:lag{order_by=deal.id.key[1]}
local actor=ref:lag{order_by=deal.id.key[1]}
local key=tq.tuple(previous,deal.isu)
local actor_key=tq.tuple(actor,deal.isu)
out.identifier=deal.id.key[1]
out.scalar=Deal:count{by=previous}:at(previous)
out.tuple=Deal:count{by=key}:at(key)
out.actor=Deal:count{by=actor}:at(actor)
out.actor_tuple=Deal:count{by=actor_key}:at(actor_key)
return out
"#,
        json!([
        {"identifier":1,"scalar":null,"tuple":1,"actor":null,"actor_tuple":1},
        {"identifier":2,"scalar":1,"tuple":1,"actor":1,"actor_tuple":1},
        {"identifier":3,"scalar":1,"tuple":1,"actor":2,"actor_tuple":1},
        {"identifier":4,"scalar":1,"tuple":1,"actor":2,"actor_tuple":1},
        {"identifier":5,"scalar":1,"tuple":1,"actor":1,"actor_tuple":1},
        {"identifier":6,"scalar":1,"tuple":1,"actor":null,"actor_tuple":1},
        {"identifier":7,"scalar":1,"tuple":1,"actor":null,"actor_tuple":1}
        ]),
    );
}

#[test]
fn timezone_calls_remain_under_their_case_or_row_filter() {
    use sqlparser::{
        ast::{Expr, Query, SelectItem, SetExpr, Statement, TableFactor, Visit, Visitor},
        dialect::SnowflakeDialect,
        parser::Parser,
    };
    struct OkColumn(bool);
    impl Visitor for OkColumn {
        type Break = ();
        fn pre_visit_expr(&mut self, expr: &Expr) -> std::ops::ControlFlow<()> {
            self.0 |= match expr {
                Expr::Identifier(id) => id.value == "OK",
                Expr::CompoundIdentifier(ids) => ids.last().is_some_and(|id| id.value == "OK"),
                _ => false,
            };
            std::ops::ControlFlow::Continue(())
        }
    }
    fn filtered(query: &Query, ctes: &std::collections::BTreeMap<String, &Query>) -> bool {
        let SetExpr::Select(select) = query.body.as_ref() else {
            return false;
        };
        let mut ok = OkColumn(false);
        if let Some(condition) = &select.selection {
            let _ = condition.visit(&mut ok);
        }
        if ok.0 {
            return true;
        }
        select.from.iter().any(|from| match &from.relation {
            TableFactor::Table { name, .. } => ctes
                .get(&name.to_string())
                .is_some_and(|query| filtered(query, ctes)),
            TableFactor::Derived { subquery, .. } => filtered(subquery, ctes),
            _ => false,
        })
    }
    struct Calls {
        case_depth: usize,
        calls: usize,
        unguarded: usize,
        filtered: bool,
    }
    impl Visitor for Calls {
        type Break = ();
        fn pre_visit_expr(&mut self, expr: &Expr) -> std::ops::ControlFlow<()> {
            if matches!(expr, Expr::Case { .. }) {
                self.case_depth += 1;
            }
            if matches!(expr,Expr::Function(function) if function.name.to_string().eq_ignore_ascii_case("CONVERT_TIMEZONE"))
            {
                self.calls += 1;
                if !self.filtered && self.case_depth == 0 {
                    self.unguarded += 1;
                }
            }
            std::ops::ControlFlow::Continue(())
        }
        fn post_visit_expr(&mut self, expr: &Expr) -> std::ops::ControlFlow<()> {
            if matches!(expr, Expr::Case { .. }) {
                self.case_depth -= 1;
            }
            std::ops::ControlFlow::Continue(())
        }
    }
    for row_filter in [false, true] {
        let mut source = String::from(
            r#"
local S,v=base('Sessions',tq.Integer,{at=tq.Time,zone=tq.String,ok=tq.Bool},{
 {ID=1,AT=tq.value(tq.Time,'2026-01-01T10:00:00Z'),ZONE='Europe/Berlin',OK=true},
 {ID=2,AT=tq.value(tq.Time,'2026-01-01T10:00:00Z'),ZONE='Mars/Phobos',OK=false}})
local loc=v.at:to_timezone(v.zone)
"#,
        );
        source.push_str(if row_filter {"s.Valid=S:filter(v.ok)\nlocal out=s.Valid:with_namespace(O)\nlocal value=loc:to_hour()\n"}else{"local out=S:with_namespace(O)\nlocal value=v.ok:choose(loc:to_hour(),nil)\n"});
        for i in 1..=40 {
            source.push_str(&format!("out.h{i}=value\n"));
        }
        source.push_str("return out\n");
        let sql = sql_of(&source);
        let ast = Parser::parse_sql(&SnowflakeDialect {}, &sql).unwrap();
        let Statement::Query(root) = &ast[0] else {
            panic!("query expected");
        };
        let ctes = root
            .with
            .iter()
            .flat_map(|with| &with.cte_tables)
            .map(|cte| (cte.alias.name.to_string(), cte.query.as_ref()))
            .collect::<std::collections::BTreeMap<_, _>>();
        let mut total = 0;
        for query in ctes.values().copied().chain(std::iter::once(root.as_ref())) {
            if let SetExpr::Select(select) = query.body.as_ref() {
                let mut calls = Calls {
                    case_depth: 0,
                    calls: 0,
                    unguarded: 0,
                    filtered: filtered(query, &ctes),
                };
                for item in &select.projection {
                    if let SelectItem::UnnamedExpr(expr) | SelectItem::ExprWithAlias { expr, .. } =
                        item
                    {
                        let _ = expr.visit(&mut calls);
                    }
                }
                assert_eq!(calls.unguarded, 0, "row_filter={row_filter}: {sql}");
                total += calls.calls;
            }
        }
        assert!(total > 0, "timezone call must survive lowering");
    }
}

#[test]
fn nested_cases_inside_json_preserve_the_required_operand() {
    let source = r#"
local D,d=base('Nested',tq.Integer,{v=tq.Integer|nil},{{ID=1,V=1},{ID=2}})
local e=d.v
for j=1,4 do e=d:case{{d.id.key[1]:gt(j),e+j},default=e*2} end
e=e*65536
local out=D:with_namespace(O)
out.identifier=d.id.key[1]
out.a=tq.tuple(e/1,1)
out.b=tq.tuple(e/2,2)
return out
"#;
    rows(
        &source,
        json!([{"identifier":1,"a":"[1048576,1]","b":"[524288,2]"},{"identifier":2,"a":"[null,1]","b":"[null,2]"}]),
    );
}

/// Count joins in the parsed query, independently of aliases and formatting.
fn structural_joins(sql: &str) -> usize {
    use sqlparser::{
        ast::{Query, SetExpr, Visit, Visitor},
        dialect::SnowflakeDialect,
        parser::Parser,
    };
    struct Joins(usize);
    impl Visitor for Joins {
        type Break = ();
        fn pre_visit_query(&mut self, query: &Query) -> std::ops::ControlFlow<()> {
            if let SetExpr::Select(select) = query.body.as_ref() {
                self.0 += select
                    .from
                    .iter()
                    .map(|from| from.joins.len())
                    .sum::<usize>();
            }
            std::ops::ControlFlow::Continue(())
        }
    }
    let ast = Parser::parse_sql(&SnowflakeDialect {}, sql).unwrap();
    let mut joins = Joins(0);
    let _ = ast.visit(&mut joins);
    joins.0
}

#[test]
fn different_inverse_probes_share_one_key_boundary_and_one_join_each() {
    let mut boundaries = None;
    for count in [10, 50, 100] {
        let mut source = String::from("local out=Deal:with_namespace(O)\nout.identifier=deal.id.key[1]\n");
        for i in 1..=count {
            source.push_str(&format!(
                "out.c{i:03}=user.id.key[1]:inverse(deal.aid+{i}):with_namespace(s).name\n"
            ));
        }
        source.push_str("return out\n");
        let sql = sql_of(&source);
        assert_eq!(structural_joins(&sql), count, "{sql}");
        let ctes = sql_execution::sql_metrics(&sql)["ctes"];
        assert_eq!(*boundaries.get_or_insert(ctes), ctes, "{sql}");
        // Linear in the number of probes; size in words, so readable names
        // cost nothing.
        let words = sql.split_whitespace().count();
        assert!(words <= 25 * count + 300, "{count}: {words} words");
        if count <= 50 {
            let mut expected = Vec::new();
            for (id, aid) in [
                (1, Some(42)),
                (2, Some(42)),
                (3, Some(42)),
                (4, Some(7)),
                (5, Some(99)),
                (6, None),
                (7, Some(8)),
            ] {
                let mut row = serde_json::Map::new();
                row.insert("identifier".into(), json!(id));
                for i in 1..=count {
                    let name = match aid.map(|aid| aid + i) {
                        Some(42) => json!("u"),
                        Some(7) => json!("v"),
                        _ => Value::Null,
                    };
                    row.insert(format!("c{i:03}"), name);
                }
                expected.push(Value::Object(row));
            }
            assert_eq!(
                sql_execution::check(
                    &json!({"tables":[],"queries":[{"name":"inverse stage","sql":sql,"selector":true,"parameters":[],"expected":expected}]}),
                    false
                ),
                1
            );
        }
    }
}

#[test]
fn independent_text_lookup_probes_do_not_repeat_their_presence_join() {
    let mut samples = Vec::new();
    let mut boundaries = None;
    for count in [8, 16, 32] {
        let mut source = String::from(
            r#"
local Svc,svc=base('Svc',tq.String,{name=tq.String},{{ID='43',NAME='found'}})
local out=Deal:with_namespace(O)
out.identifier=deal.id.key[1]
"#,
        );
        for index in 1..=count {
            source.push_str(&format!(
                "out.c{index}=svc.id.key[1]:inverse((deal.aid+{index}):to_string()):with_namespace(s).name\n"
            ));
        }
        source.push_str("return out\n");
        let sql = sql_of(&source);
        let ctes = sql_execution::sql_metrics(&sql)["ctes"];
        assert_eq!(*boundaries.get_or_insert(ctes), ctes, "{sql}");
        assert_eq!(structural_joins(&sql), count, "{sql}");
        samples.push((count, sql_execution::expression_nodes(&sql)));
        let mut expected = Vec::new();
        for id in 1..=7 {
            let mut row = serde_json::Map::new();
            row.insert("identifier".into(), json!(id));
            for index in 1..=count {
                row.insert(
                    format!("c{index}"),
                    if id <= 3 && index == 1 {
                        json!("found")
                    } else {
                        Value::Null
                    },
                );
            }
            expected.push(Value::Object(row));
        }
        rows(&source, json!(expected));
    }
    assert_linear_expression_nodes(&samples);
}

#[test]
fn homogeneous_case_lookup_arms_grow_linearly() {
    let mut samples = Vec::new();
    for count in [8, 16, 32] {
        let source = format!(
            r#"
local D,d=base('D',tq.Integer,{{ds=tq.String}},{{{{ID=1,DS='2026-01-01'}},{{ID=2,DS='bad'}}}})
local Cal,cal=base('Cal',tq.Day,{{label=tq.String}},{{{{ID='2026-01-01',LABEL='u'}}}})
local arms={{}}
for i=1,{count} do arms[i]={{d.id.key[1]:eq(100+i),cal.id.key[1]:inverse(d.ds:to_date()).label}} end
arms[#arms+1]={{d.id.key[1]:eq(1),cal.id.key[1]:inverse(d.ds:to_date()).label}}
local out=D:with_namespace(O)
out.identifier=d.id.key[1]
out.label=D:case(arms)
return out
"#
        );
        let sql = sql_of(&source);
        samples.push((count, sql_execution::expression_nodes(&sql)));
        assert_eq!(structural_joins(&sql), 1, "{sql}");
        rows(&source, json!([{"identifier":1,"label":"u"},{"identifier":2,"label":null}]));
    }
    assert_linear_expression_nodes(&samples);
}

#[test]
fn nested_case_arms_keep_the_same_lookup_keys_at_every_depth() {
    const SOURCE: &str =
        include_str!("../../../spec/snowflake_conformance/models/probe_f_ucase6.lua");
    const SEED: &str = include_str!("../../../spec/snowflake_conformance/probe_rows.lua");
    let expected = json!([{"x":"u1"},{"x":"BOT"},{"x":"ubig"},{"x":"BOT"},{"x":"u1"}]);
    let compile_and_compare = |source: &str| {
        let model = Model::new(&[("demo/model.lua", source), ("probe_rows.lua", SEED)]);
        let result = model.command(&["sql", "demo/model.lua"]);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let sql = String::from_utf8(result.stdout).unwrap();
        assert_eq!(structural_joins(&sql), 3, "{sql}");
        sql_execution::validate_verified_query(&sql);
        assert_eq!(
            sql_execution::check(
                &json!({"tables":[],"queries":[{"name":"nested CASE",
                    "sql":sql,"selector":true,"parameters":[],"expected":expected}]}),
                false
            ),
            1,
            "{sql}"
        );
        sql
    };
    compile_and_compare(SOURCE);
    let (setup, _) = SOURCE.split_once("\ne = Deal:case").unwrap();
    let mut samples = Vec::new();
    for depth in [2, 4, 8, 16] {
        let mut source = setup.to_owned();
        for threshold in 2..2 + depth {
            source.push_str(&format!(
                "\ne = Deal:case{{{{Deal.buyer:is(Bot), e:upper()}}, \
                {{Deal.amount:gt({threshold}), e:lower()}}, default = e}}"
            ));
        }
        source.push_str("\nv.x = e\nreturn v\n");
        let sql = compile_and_compare(&source);
        samples.push((depth, sql_execution::expression_nodes(&sql)));
    }
    assert_linear_expression_nodes(&samples);
}

#[test]
fn independent_lookup_keys_are_not_limited_by_join_width() {
    for count in [129, 200] {
        let body = format!(r#"
local out=Deal:with_namespace(O)
for i=1,{count} do
  out['c'..i]=user.id.key[1]:inverse(deal.aid+i):with_namespace(s).name
end
return out
"#);
        let sql = sql_of(&body);
        assert_eq!(structural_joins(&sql), count);
    }
}

#[test]
fn mutually_guarded_total_lookups_share_their_keys() {
    let sql = sql_of(
        r#"
local D,d=base('D',tq.Integer,{p=tq.Bool,q=tq.Bool,a=tq.String,b=tq.String},{
 {ID=1,P=true,Q=false,A='2026-01-03',B='bad'},
 {ID=2,P=false,Q=true,A='bad',B='2026-01-03'},
 {ID=3,P=true,Q=true,A='2026-01-01',B='2026-01-02'}})
local C,c=base('Calendar',tq.Day,{label=tq.String},{
 {ID='2026-01-01',LABEL='one'},{ID='2026-01-02',LABEL='two'}})
local a=c.id.key[1]:inverse(d.a:to_date()).label
local b=c.id.key[1]:inverse(d.b:to_date()).label
local out=D:with_namespace(O)
out.identifier=d.id.key[1]
out.x=d.p:choose(a:is_not():choose(b,nil),nil)
out.y=d.q:choose(b:is_not():choose(a,nil),nil)
return out
"#,
    );
    assert_eq!(structural_joins(&sql), 2, "{sql}");
    assert_sql_rows(
        &sql,
        json!([
            {"identifier":1,"x":null,"y":null},
            {"identifier":2,"x":null,"y":null},
            {"identifier":3,"x":"two","y":"one"}
        ]),
    );
}

#[test]
fn nested_mutual_guards_share_total_lookup_keys_at_each_depth() {
    let setup = r#"
local D,d=base('D',tq.Integer,{k=tq.Integer,a=tq.String,b=tq.String},{
 {ID=1,K=1,A='2026-01-01',B='2026-01-01'},
 {ID=2,K=1,A='bad',B='2026-01-02'},
 {ID=3,K=2,A='2026-01-01',B='2026-01-02'},
 {ID=4,K=2,A='2026-01-02',B='bad'},
 {ID=5,K=3,A='bad',B='bad'}})
local C,c=base('Calendar',tq.Day,{label=tq.String},{
 {ID='2026-01-01',LABEL='one'},{ID='2026-01-02',LABEL='two'}})
local a=c.id.key[1]:inverse(d.a:to_date()).label
local b=c.id.key[1]:inverse(d.b:to_date()).label
local out=D:with_namespace(O)
out.identifier=d.id.key[1]
out.c1=D:case{{d.k:eq(1),D:case{{b:eq('one'),a},default='n'}},default='-'}
out.c2=D:case{{d.k:eq(2),D:case{{a:eq('one'),b},default='n'}},default='-'}
local x=out.c1
"#;
    let mut samples = Vec::new();
    for depth in [3, 6] {
        let sql = sql_of(&format!(r#"{setup}
for i=1,{depth} do
 x=D:case{{{{d.k:eq(1),x:upper()}},{{d.k:eq(2),D:case{{{{a:eq('one'),b}},default=x}}}},default=x}}
end
out.x=x
return out
"#));
        assert_eq!(structural_joins(&sql), 2, "{sql}");
        samples.push((sql.len(), sql_execution::expression_nodes(&sql)));
        assert_sql_rows(&sql, json!([
            {"identifier":1,"c1":"one","c2":"-","x":"ONE"},
            {"identifier":2,"c1":"n","c2":"-","x":"N"},
            {"identifier":3,"c1":"-","c2":"two","x":"two"},
            {"identifier":4,"c1":"-","c2":"n","x":"-"},
            {"identifier":5,"c1":"-","c2":"-","x":"-"}
        ]));
    }
    let [(small_bytes, small_nodes), (large_bytes, large_nodes)] = samples[..] else {
        unreachable!();
    };
    assert!(large_bytes <= 2 * small_bytes, "{samples:?}");
    assert!(large_nodes <= 2 * small_nodes, "{samples:?}");
}

#[test]
fn four_cyclic_fallible_lookup_orders_use_their_required_stages() {
    let source = r#"
local data = {{ID=0,K=0,A=0,B=0,C=0,E=0}}
local fields = {'A','B','C','E'}
for i=1,4 do
 local success, broken = {ID=i,K=i}, {ID=i+4,K=i}
 for offset=0,3 do
   local field=fields[(i+offset-1)%4+1]
   success[field]=1
   broken[field]=({1,2,0,0})[offset+1]
 end
 data[#data+1]=success
 data[#data+1]=broken
end
local D,d=base('D',tq.Integer,{k=tq.Integer,a=tq.Integer,b=tq.Integer,c=tq.Integer,e=tq.Integer},data)
local C,c=base('Rates',tq.Number,{label=tq.String},{{ID=1,LABEL='one'}})
local function lookup(value) return c.id.key[1]:inverse(1/value).label end
local probes={lookup(d.a),lookup(d.b),lookup(d.c),lookup(d.e)}
local arms={}
for i=1,4 do
 local value=probes[(i+2)%4+1]
 for offset=2,0,-1 do
   local p=probes[(i+offset-1)%4+1]
   value=D:case{{p:eq('one'),value}}
 end
 arms[i]={d.k:eq(i),value}
end
local out=D:with_namespace(O)
out.identifier=d.id.key[1]
out.label=D:case(arms)
return out
"#;
    let sql = sql_of(source);
    assert_eq!(structural_joins(&sql), 16, "{sql}");
    let expected = (0..=8)
        .map(|id| json!({"identifier":id,"label":(1..=4).contains(&id).then_some("one")}))
        .collect::<Vec<_>>();
    assert_sql_rows(&sql, json!(expected));
}

#[test]
fn guarded_total_lookups_reuse_keys_in_nested_conditions() {
    let sql = sql_of(r#"
local E,e=base('Events',tq.Integer,{k=tq.Integer,a=tq.String,b=tq.String},{
 {ID=0,K=0,A='bad',B='bad'},
 {ID=1,K=1,A='2026-01-01',B='2026-01-01'},
 {ID=2,K=2,A='2026-01-01',B='2026-01-01'},
 {ID=3,K=1,A='2026-01-02',B='bad'},
 {ID=4,K=2,A='bad',B='2026-01-02'}})
local C,c=base('Calendar',tq.Day,{label=tq.String},{
 {ID='2026-01-01',LABEL='2026-01-01'}})
local a=c.id.key[1]:inverse(e.a:to_date()).label
local b=c.id.key[1]:inverse(e.b:to_date()).label
local day=tq.value(tq.Day,'2026-01-01')
local out=E:with_namespace(O)
out.identifier=e.id.key[1]
out.label=E:case{
 {e.k:eq(1),E:case{{a:to_date():eq(day),b}}},
 {e.k:eq(2),E:case{{b:to_date():eq(day),a}}},
}
return out
"#);
    assert_eq!(structural_joins(&sql), 2, "{sql}");
    assert_sql_rows(&sql, json!([
        {"identifier":0,"label":null},
        {"identifier":1,"label":"2026-01-01"},
        {"identifier":2,"label":"2026-01-01"},
        {"identifier":3,"label":null},
        {"identifier":4,"label":null}
    ]));
}

#[test]
fn absorbed_lookup_guard_keeps_its_independent_seed() {
    const SOURCE: &str = include_str!("../../../spec/probes/acceptance/cyclic_lookup_guards.lua");
    const WORLD: &str = include_str!("../../../spec/probes/shared/w9.lua");
    const SUPPORT: &str = include_str!("../../../spec/probes/shared/support.lua");
    const MANIFEST: &str = include_str!("../../../spec/probes/acceptance.json");
    let model = Model::new(&[("demo/model.lua", SOURCE), ("w9.lua", WORLD), ("support.lua", SUPPORT)]);
    let result = model.command(&["sql", "demo/model.lua"]);
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
    let sql = String::from_utf8(result.stdout).unwrap();
    assert_eq!(structural_joins(&sql), 2, "{sql}");
    let manifest: Value = serde_json::from_str(MANIFEST).unwrap();
    assert_sql_rows(&sql, manifest["cyclic_lookup_guards"]["rows"].clone());
}

const LOOKUP_SCHEDULE: &str = r#"
local props = {k=tq.Integer, t=tq.Bool, v=tq.Integer}
local data={}
for _,row in ipairs(sample_rows) do
 local item={ID=row,K=row,T=row~=0,V=row}
 for key=1,n do
   local name='d'..key
   props[name]=tq.String
   item[name:upper()]=row==0 and 'bad' or '2026-01-01'
 end
 data[#data+1]=item
end
local E,e=base('Events',tq.Integer,props,data)
local C,c=base('Calendar',tq.Day,{label=tq.String},{{ID='2026-01-01',LABEL='one'}})
local function key(a,i)
 return c.id.key[1]:inverse(a['d'..i]:to_date()):with_namespace(s).label
end
local out=E:with_namespace(O)
out.identifier=e.id.key[1]
"#;

fn lookup_schedule(n: usize, ids: impl IntoIterator<Item = usize>, body: &str) -> String {
    let ids = ids
        .into_iter()
        .map(|id| id.to_string())
        .collect::<Vec<_>>()
        .join(",");
    format!("local n={n}\nlocal sample_rows={{{ids}}}\n{LOOKUP_SCHEDULE}\n{body}")
}

#[test]
fn rings_of_total_lookups_share_one_join_per_key() {
    let ring = r#"
local function ring(start,width)
 local arms={}
 for i=0,width-1 do
   local first=key(e,start+i)
   local second=key(e,start+(i+1)%width)
   arms[#arms+1]={e.k:eq(start+i),E:case{{first:eq('one'),second},default='missing'}}
 end
 return E:case(arms)
end
"#;
    let mut samples = Vec::new();
    for width in 2..=8 {
        let source = lookup_schedule(width, [0, 1, width + 1], &format!("{ring}\nout.x=ring(1,n)\nreturn out"))
            .replace("local E,e=base", "data[3].K=1\ndata[3].D1='2026-01-02'\ndata[3].D2='bad'\nlocal E,e=base");
        let sql = sql_of(&source);
        assert_eq!(structural_joins(&sql), width, "width {width}\n{sql}");
        samples.push((width, sql_execution::expression_nodes(&sql)));
        assert_sql_rows(&sql, json!([{"identifier":0,"x":null},{"identifier":1,"x":"one"},{"identifier":width+1,"x":"missing"}]));
    }
    let stride = samples[2].1 - samples[1].1;
    for pair in samples[2..].windows(2) {
        assert!(pair[1].1 - pair[0].1 <= stride + 8, "{samples:?}");
    }
    for (first, second) in [(3, 2), (3, 3)] {
        let width = first + second;
        let sql = sql_of(&lookup_schedule(width, [0, 1, first + 1], &format!(
            "{ring}\nout.x=ring(1,{first})\nout.y=ring({}, {second})\nreturn out",
            first + 1,
        )));
        assert_eq!(structural_joins(&sql), width, "{sql}");
        assert_sql_rows(&sql, json!([
            {"identifier":0,"x":null,"y":null},
            {"identifier":1,"x":"one","y":null},
            {"identifier":first+1,"x":null,"y":"one"}
        ]));
    }
}

#[test]
fn lookup_filter_chain_reuses_the_first_lookup_in_its_output() {
    let body = r#"
local numbers={}
for i=1,n do numbers[i]={ID=i,LABEL='one'} end
local Num,num=base('Numbers',tq.Integer,{label=tq.String},numbers)
local V=E:filter(e.t:choose(key(e,1):eq('one'),false))
for i=2,n do
 local v=V:with_namespace(s)
 local found=num.id.key[1]:inverse(v.v*i+i-i*v.v):with_namespace(s).label
 V=V:filter(STEP)
end
s.FilteredEvents=V
local v=s.FilteredEvents:with_namespace(s)
local output=s.FilteredEvents:with_namespace(O)
output.identifier=v.id.key[1]
output.x=key(v,1)
return output
"#;
    for step in ["found:eq('one')", "v.k:ne(n+1):and_(found:eq('one'))"] {
        let body = body.replace("STEP", step);
        for width in 3..=8 {
            let sql = sql_of(&lookup_schedule(width, 0..=width, &body));
            assert_eq!(structural_joins(&sql), width, "width {width}\n{sql}");
            let expected = (1..=width)
                .map(|id| json!({"identifier":id,"x":"one"}))
                .collect::<Vec<_>>();
            assert_sql_rows(&sql, json!(expected));
        }
    }
}

#[test]
fn disjunction_of_guarded_lookups_keeps_shared_keys() {
    let body = r#"
local function test(i) return E:case{{e.t,key(e,i)}}:eq('one') end
local any=test(1)
for i=2,n do any=any:or_(test(i)) end
local V=E:filter(any)
s.FilteredEvents=V
local v=s.FilteredEvents:with_namespace(s)
local output=s.FilteredEvents:with_namespace(O)
output.identifier=v.id.key[1]
for i=1,n do output['x'..i]=key(v,i) end
return output
"#;
    for width in 2..=6 {
        let sql = sql_of(&lookup_schedule(width, 0..=width, body));
        assert_eq!(structural_joins(&sql), width, "width {width}\n{sql}");
        let expected = (1..=width).map(|id| {
            let mut row = serde_json::Map::new();
            row.insert("identifier".into(), json!(id));
            for key in 1..=width {
                row.insert(format!("x{key}"), json!("one"));
            }
            Value::Object(row)
        }).collect::<Vec<_>>();
        assert_sql_rows(&sql, json!(expected));
    }
}


#[test]
fn alternating_filters_keep_their_evaluation_order() {
    for count in [8, 16, 32] {
        let source = format!(
            r#"
local D,d=base('D',tq.Integer,{{k=tq.Integer,ok=tq.Bool,ds=tq.String}},{{{{ID=1,K=0,OK=true,DS='2026-01-01'}},{{ID=2,K=1,OK=false,DS='bad'}}}})
local F=D:filter(d.ok)
for i=1,{count} do
 local v=F:with_namespace(s)
 F=F:filter(v.k:ne(i))
 local g=F:with_namespace(s)
 F=F:filter(g.ds:to_date():gt(tq.value(tq.Day,'2000-01-01')))
end
s.Valid=F
local out=s.Valid:with_namespace(O)
out.identifier=d.id.key[1]
out.day=d.ds:to_date()
return out
"#
        );
        rows(&source, json!([{"day":"2026-01-01","identifier":1}]));
    }
}

#[test]
fn json_union_preserves_each_payload() {
    let branches = [
        "{d.k:eq(1),d.n}",
        "{d.k:eq(2),d.ds}",
        "{d.k:eq(3),d.ds:to_date()}",
        "{d.k:eq(4),d.ok}",
    ];
    for count in 2..=4 {
        let arms = branches[..count].join(",");
        let source = format!(
            r#"
local D,d=base('D',tq.Integer,{{k=tq.Integer,n=tq.Number,ds=tq.String,ok=tq.Bool}},{{{{ID=1,K=1,N=8,DS='bad',OK=true}},{{ID=2,K=2,N=9,DS='007',OK=false}}}})
local out=D:with_namespace(O)
out.v=tq.tuple(D:case{{{arms}}},'tag')
return out
"#
        );
        rows(
            &source,
            json!([{"v":"[8,\"tag\"]"},{"v":"[\"007\",\"tag\"]"}]),
        );
    }
}

#[test]
fn aggregates_read_the_same_derived_values() {
    for depth in [4, 8, 16] {
        let source = format!(
            r#"
local D,d=base('D',tq.Integer,{{k=tq.Integer}},{{{{ID=1,K=4}},{{ID=2,K=4}}}})
local value=d.id.key[1]
for i=1,{depth} do value=value+value*2 end
local key=d.k
local image=key:image{{'key'}}
image.sum=value:sum{{by=key}}
image.peak=value:max{{by=key}}
return image
"#
        );
        let scale = 3_i64.pow(depth as u32);
        rows(&source, json!([{"key":4,"sum":3*scale,"peak":2*scale}]));
    }
}

#[test]
fn tuple_divisions_respect_their_guard() {
    for choose in [false, true] {
        let mut body = String::from("local out=Deal:with_namespace(O)\nout.identifier=deal.id.key[1]\n");
        let mut expected = Vec::new();
        for (id, amt, ok) in [
            (1, 10, Some(true)),
            (2, 20, Some(false)),
            (3, 30, Some(false)),
            (4, 40, Some(true)),
            (5, 50, Some(true)),
            (6, 60, Some(false)),
            (7, 70, None),
        ] {
            let mut row = serde_json::Map::new();
            row.insert("identifier".into(), json!(id));
            for i in 1..=60 {
                row.insert(
                    format!("c{i:03}"),
                    if ok == Some(true) {
                        json!(format!("[{},{}]", amt / 2, i))
                    } else {
                        Value::Null
                    },
                );
            }
            expected.push(Value::Object(row));
        }
        for i in 1..=60 {
            let expr = if choose {
                format!("deal.isu:choose(tq.tuple(deal.amt/2,{i}),nil)")
            } else {
                format!("Deal:case{{{{deal.isu,tq.tuple(deal.amt/2,{i})}}}}")
            };
            body.push_str(&format!("out.c{i:03}={expr}\n"));
        }
        body.push_str("return out\n");
        let sql = sql_of(&body);
        assert_eq!(
            sql_execution::check(
                &json!({"tables":[],"queries":[{"name":"guarded JSON","sql":sql,"selector":true,"parameters":[],"expected":expected}]}),
                false
            ),
            1
        );
    }
}

#[test]
fn top_stages_windows_in_both_value_and_weight() {
    for body in [
        r#"local D,d=base('Events',tq.Integer,{tag=tq.String,w=tq.Integer},{
 {ID=1,TAG='a',W=1},{ID=2,TAG='b',W=2},{ID=3,TAG='a',W=3},{ID=4,TAG='c',W=4}})
local out=D:with_namespace(O)
out.identifier=d.id.key[1]
out.v=d.tag:top{by=d.w:lag{order_by=d.id.key[1]},limit=1,other="Other"}
return out"#,
        r#"local D,d=base('Events',tq.Integer,{tag=tq.String,w=tq.Integer},{
 {ID=1,TAG='a',W=1},{ID=2,TAG='b',W=2},{ID=3,TAG='c',W=3},{ID=4,TAG='a',W=4}})
local out=D:with_namespace(O)
out.identifier=d.id.key[1]
out.v=d.tag:lag{order_by=d.id.key[1]}:top{by=d.w,limit=1,other="Other"}
return out"#,
    ] {
        rows(
            body,
            if body.contains("out.v=d.tag:top") {
                json!([{"identifier":1,"v":"Other"},{"identifier":2,"v":"Other"},{"identifier":3,"v":"Other"},{"identifier":4,"v":"c"}])
            } else {
                json!([{"identifier":1,"v":null},{"identifier":2,"v":"Other"},{"identifier":3,"v":"Other"},{"identifier":4,"v":"c"}])
            },
        );
    }
}

#[test]
fn inverse_window_probe_sees_only_the_filtered_population() {
    rows(
        r#"
local D,d=base('Events',tq.Integer,{aid=tq.Integer,ok=tq.Bool},{
 {ID=1,AID=42,OK=true},{ID=2,AID=99,OK=false},{ID=3,AID=7,OK=true},
 {ID=4,AID=-1,OK=false},{ID=5,AID=42,OK=true}})
s.Valid=D:filter(d.ok)
local v=s.Valid:with_namespace(s)
local out=s.Valid:with_namespace(O)
out.identifier=v.id.key[1]
out.name=user.id.key[1]:inverse(v.aid:lag{order_by=v.id.key[1]}):with_namespace(s).name
return out
"#,
        json!([{"identifier":1,"name":null},{"identifier":3,"name":"u"},{"identifier":5,"name":"v"}]),
    );
}

#[test]
fn a_fallible_nested_filter_is_evaluated_after_its_outer_filter() {
    rows(
        r#"
local D,d=base('Events',tq.Integer,{at=tq.Time,zone=tq.String,ok=tq.Bool},{
 {ID=1,AT=tq.value(tq.Time,'2026-01-01T10:00:00Z'),ZONE='UTC',OK=true},
 {ID=2,AT=tq.value(tq.Time,'2026-01-01T10:00:00Z'),ZONE='Mars/Phobos',OK=false}})
s.Valid=D:filter(d.ok)
local v=s.Valid:with_namespace(s)
s.Kept=s.Valid:filter(v.at:to_timezone(v.zone):to_hour():is_not())
local out=s.Kept:with_namespace(O)
out.identifier=d.id.key[1]
return out
"#,
        json!([{"identifier":1}]),
    );
}

#[test]
fn deep_filter_inclusion_keeps_all_surviving_facts() {
    rows(
        r#"
local F=Deal
for i=1,500 do F=F:filter(deal.id.key[1]:gt(i-500)) end
return F
"#,
        json!([
            {"identifier":1,"aid":42,"isu":true,"amt":10},
            {"identifier":2,"aid":42,"isu":false,"amt":20},
            {"identifier":3,"aid":42,"isu":false,"amt":30},
            {"identifier":4,"aid":7,"isu":true,"amt":40},
            {"identifier":5,"aid":99,"isu":true,"amt":50},
            {"identifier":6,"aid":null,"isu":false,"amt":60},
            {"identifier":7,"aid":8,"isu":null,"amt":70}
        ]),
    );
}

#[test]
fn a_composite_lookup_probe_keeps_the_filtered_population() {
    rows(
        r#"
local D,d=base('Events',tq.Integer,{at=tq.Time,zone=tq.String,ds=tq.String,ok=tq.Bool},{
 {ID=1,AT=tq.value(tq.Time,'2026-01-01T10:00:00Z'),ZONE='UTC',DS='2026-01-01',OK=true},
 {ID=2,AT=tq.value(tq.Time,'2026-01-01T10:00:00Z'),ZONE='Mars/Phobos',DS='bad',OK=false}})
s.Valid=D:filter(d.ok)
local v=s.Valid:with_namespace(s)
local key=tq.tuple(v.at:to_timezone(v.zone):to_day(),v.ds:to_date())
local out=s.Valid:with_namespace(O)
out.identifier=v.id.key[1];out.n=s.Valid:count{by=key}:at(key);out.key=key
return out
"#,
        json!([{"identifier":1,"n":1,"key":"[\"2026-01-01\",\"2026-01-01\"]"}]),
    );
}

#[test]
fn a_nullable_tuple_inverse_uses_one_lookup_per_row_scope() {
    let source = r#"
s.NK=tq.dimension{key=tq.Integer}
local nk=s.NK:with_namespace(s)
nk:declare('identifier',tq.product{a=tq.Integer,b=tq.String|nil},{inverse=true})
nk:declare('v',tq.Integer)
local table=tq.catalog{schema=s.NK,rows={{RID=1,A=1,B='x',V=10},{RID=2,A=2,V=20},{RID=3,A=3,B='',V=30}}}
table.RID=nk.id.key[1];table.A=nk.identifier.a;table.B=nk.identifier.b;table.V=nk.v;dwh.NK=table;nk:require_storage{from={dwh.NK}}
local D,d=base('Inputs',tq.Integer,{r=tq.Integer|nil,kb=tq.String|nil},{
 {ID=1,R=1,KB='x'},{ID=2,R=2},{ID=3,R=3,KB=''},{ID=4,R=3},{ID=5,R=2,KB='x'},{ID=6}})
local f=nk.identifier:inverse(tq.tuple{a=d.r*1+0,b=d.kb})
local out=D:with_namespace(O)
out.identifier=d.id.key[1];out.v=f:with_namespace(s).v;out.n=f:is(nil);out.c=D:count{by=f}:at(f)
return out
"#;
    let sql = sql_of(source);
    // One inverse in the output scope, one in the grouped scope, and the
    // lookup of that group. A presence test must not add another inverse.
    assert!(structural_joins(&sql) <= 3, "{sql}");
    rows(
        source,
        json!([
            {"identifier":1,"v":10,"n":false,"c":1},
            {"identifier":2,"v":20,"n":false,"c":1},
            {"identifier":3,"v":30,"n":false,"c":1},
            {"identifier":4,"v":null,"n":true,"c":null},
            {"identifier":5,"v":null,"n":true,"c":null},
            {"identifier":6,"v":null,"n":true,"c":null}
        ]),
    );
}

#[test]
fn nested_case_components_keep_the_enclosing_tuple_guard() {
    rows(
        r#"
local D,d=base('Nested',tq.Integer,{ok=tq.Bool,f=tq.Bool,ds=tq.String},{
 {ID=1,OK=true,F=true,DS='bad'},
 {ID=2,OK=false,F=false,DS='bad'},
 {ID=3,OK=true,F=false,DS='2026-01-03'}})
local out=D:with_namespace(O)
out.identifier=d.id.key[1]
out.c=D:case{{d.ok,tq.tuple(D:case{{d.f,tq.unit},{d.f:is(false),d.ds:to_date()}},d.id.key[1])}}
return out
"#,
        json!([
            {"identifier":1,"c":"[\"all\",1]"},
            {"identifier":2,"c":null},
            {"identifier":3,"c":"[\"2026-01-03\",3]"}
        ]),
    );
}

#[test]
fn a_mixed_date_component_keeps_its_json_values() {
    let source = r#"
local D,d=base('MixedDate',tq.Integer,{ok=tq.Bool,at=tq.Time,s=tq.String},{
 {ID=1,OK=true,AT=tq.value(tq.Time,'2026-01-01T10:00:00Z'),S='a'},
 {ID=2,OK=false,AT=tq.value(tq.Time,'2026-01-02T10:00:00Z'),S='b'}})
local x=D:case{{d.ok,d.at:to_day()},{d.ok:is(false),d.s}}
local out=D:with_namespace(O)
out.identifier=d.id.key[1];out.j=tq.tuple(x,d.id.key[1]);out.o=tq.tuple{v=x,w=tq.tuple(x,true)}
return out
"#;
    rows(
        source,
        json!([
            {"identifier":1,"j":"[\"2026-01-01\",1]","o":"{\"v\":\"2026-01-01\",\"w\":[\"2026-01-01\",true]}"},
            {"identifier":2,"j":"[\"b\",2]","o":"{\"v\":\"b\",\"w\":[\"b\",true]}"}
        ]),
    );
}

#[test]
fn narrowed_filter_receivers_keep_the_declaration_work_linear() {
    for date_filter in [false, true] {
        let source = format!(
            r#"
local G,g=base('Narrowed',tq.Integer,{{a=tq.Integer|nil,z=tq.Integer|nil,zone=tq.String|nil,at=tq.Time|nil,ok=tq.Bool|nil,s=tq.String|nil,ds=tq.String|nil,big=tq.Integer|nil,x=tq.Number|nil,k=tq.Integer|nil}},{{
 {{ID=1,OK=true,DS='2024-01-01'}},{{ID=2,OK=false,DS='bad'}}}})
s.F1=G:filter(g.ok)
local F=s.F1
for i=2,40 do
 local v=F:with_namespace(s)
 if i==40 and {date_filter} then s['F'..i]=F:filter(v.ds:to_date():is_not())
 else s['F'..i]=F:filter(v.id.key[1]:ne(100+i)) end
 F=s['F'..i]
end
local out=F:with_namespace(O)
local v=F:with_namespace(s)
out.identifier=v.id.key[1];out.d=v.ds:to_date()
return out
"#
        );
        // This fixture owns its roots. The generic MODEL also creates three
        // unrelated identity declarations and exceeds this budget on SDK-5 too.
        let setup = MODEL.split("local User,user=").next().unwrap();
        let source = format!("{setup}local O=tq.file_namespace('output')\nlocal Cal=base('Calendar',tq.Day,{{label=tq.String}},{{{{ID=tq.value(tq.Day,'2024-01-01'),LABEL='day'}}}})\n{source}");
        let model = Model::new(&[("demo/model.lua", &source)]);
        assert_errors(&model.rebuild(), &[]);
        let query = aggregate_sql(&model, "demo/model.lua");
        assert_eq!(
            sql_execution::check(
                &json!({"tables":[],"queries":[{
                    "name":"narrowed receivers", "sql":query["sql"], "parameters":query["parameters"],
                    "selector":true, "expected":[{"identifier":1,"d":"2024-01-01"}]
                }]}),
                false
            ),
            1
        );
    }
}

#[test]
fn aggregate_arguments_keep_the_filtered_population_guard() {
    for union in [false, true] {
        let source = format!(
            r#"
local D,d=base('AggregateGuard',tq.Integer,{{ok=tq.Bool,ds=tq.String,k=tq.Integer,n=tq.Integer}},{{
 {{ID=1,OK=true,DS='2026-01-01',K=1,N=3}},
 {{ID=2,OK=false,DS='bad',K=1,N=9223372036854775807}}}})
s.Valid=D:filter(d.ok)
local F=s.Valid
local E,e
if {union} then
 E,e=base('OtherAggregateGuard',tq.Integer,{{ok=tq.Bool,ds=tq.String,k=tq.Integer,n=tq.Integer}},{{
 {{ID=3,OK=true,DS='2026-01-02',K=1,N=4}},
 {{ID=4,OK=false,DS='bad',K=1,N=9223372036854775807}}}})
 s.Other=E:filter(e.ok); s.Both=tq.one_of{{s.Valid,s.Other}}; F=s.Both
end
local v=F:with_namespace(s)
local k,ds,n
if {union} then
 k=F:case{{{{F:is(D),d.k}},{{F:is(E),e.k}}}}
 ds=F:case{{{{F:is(D),d.ds}},{{F:is(E),e.ds}}}}
 n=F:case{{{{F:is(D),d.n}},{{F:is(E),e.n}}}}
else k,ds,n=v.k,v.ds,v.n end
local I=k:image{{'key'}}
I.day=ds:to_date():max{{by=k}}
I.square=(n*n):sum{{by=k}}
return I
"#
        );
        rows(
            &source,
            if union {
                json!([{"key":1,"day":"2026-01-02","square":25}])
            } else {
                json!([{"key":1,"day":"2026-01-01","square":9}])
            },
        );
    }
}

#[test]
fn wide_valid_case_source_proofs_keep_the_declaration_allowance() {
    let source = r#"
local n = tq.namespace('events')
tq.use(n)
local source = tq.namespace('fixture_tables')
local K = 128
local EXTRA = false
local HOMO = true
local function nt(i) if HOMO or i % 2 == 1 then return tq.Integer else return tq.String end end
local keys
for i = 1, K do
  local key = tq.product{origin = tq.value(tq.String, 'k'..i), native = nt(i)}
  keys = keys and (keys | key) or key
end
if EXTRA then keys = keys | tq.product{origin = tq.Integer, native = tq.Integer} end
n.Event = tq.dimension{key=tq.Integer}
local Event = n.Event:with_namespace(n)
Event:declare('identifier', keys, {inverse=true})
Event:declare('at', tq.Time | nil)
Event:declare('score', tq.Integer | nil)
local tables = {}
for i = 1, K do
  local stored = n.Event:filter(Event.identifier.origin:eq('k'..i)):materialized_as{database='fixture', table='T'..i, key={'ID'}}
  stored.AT = Event.at
  stored.SCORE = Event.score
  stored.ID = stored.identifier.native
  source['EVENT_'..i] = stored
  tables[#tables+1] = source['EVENT_'..i]
end
if EXTRA then
  local stored = n.Event:filter(Event.identifier.origin:is(tq.Integer)):materialized_as{database='fixture', table='TX', key={'O', 'ID'}}
  stored.AT = Event.at
  stored.SCORE = Event.score
  stored.O = stored.identifier.origin
  stored.ID = stored.identifier.native
  source.EVENT_X = stored
  tables[#tables+1] = source.EVENT_X
end
Event:require_storage{from=tables}
-- Arm value that type-checks only if Event.identifier is narrowed to parts of one native type.
local function val(i) if HOMO or i % 2 == 1 then return Event.identifier.native + i else return Event.identifier.native .. ('s'..i) end end
local function cond(i) return Event.identifier.origin:eq('k'..i) end
local out = tq.file_namespace('o')
local arms = {}
for b = 0, K // 4 - 1 do for o = 1, 2 do local i = 4*b + o; arms[#arms+1] = {Event.identifier.origin:is('k'..i, 'k'..(i+2)), val(i)} end end
local v = n.Event:with_namespace(out)
v.x = Event:case(arms)
return v
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.check(), &[]);
    let query = aggregate_sql(&model, "demo/model.lua");
    let profile = sql_execution::profile(query["sql"].as_str().unwrap());
    assert_eq!(profile.table_reads().len(), 128);
    assert!(profile.table_reads().values().all(|count| *count == 1));
    let tables=(1..=128).map(|i|json!({"database":"fixture","name":format!("T{i}"),"fields":[{"name":"ID","kind":"integer"}],"rows":[{"ID":1}]})).collect::<Vec<_>>();
    let expected = (1..=128)
        .map(|i| {
            let arm = if i % 4 == 0 || i % 4 == 3 { i - 2 } else { i };
            json!({"x":1+arm})
        })
        .collect::<Vec<_>>();
    assert_eq!(
        sql_execution::check(
            &json!({"tables":tables,"queries":[{"name":"wide valid view","sql":query["sql"],"parameters":query["parameters"],"selector":true,"expected":expected}]}),
            false
        ),
        1
    );
}

#[test]
fn scan_predicates_survive_later_fallible_filters_and_outputs() {
    for (first, later, fields, expected) in [
        (
            "E.moment:gte(start):and_(E.moment:lt(cutoff))",
            "s.Win:filter(E.text:to_date():gt(tq.value(tq.Day,'2000-01-01')))",
            "out.identifier=E.id.key[1]",
            json!([[2]]),
        ),
        (
            "E.status:eq('paid')",
            "s.Win:filter(E.text:to_date():gt(tq.value(tq.Day,'2000-01-01')))",
            "out.identifier=E.id.key[1]",
            json!([[2]]),
        ),
        (
            "E.moment:gte(start):and_(E.moment:lt(cutoff))",
            "s.Win",
            "out.identifier=E.id.key[1]; out.day=E.text:to_date()",
            json!([["2026-01-01", 2]]),
        ),
    ] {
        let body = format!(
            r#"
s.Events=tq.dimension{{key=tq.Integer}}
local E=s.Events

E:declare('moment',tq.Time)
E:declare('status',tq.String)
E:declare('text',tq.String)
local t=E:materialized_as{{database='fixture',table='events'}}
t.ID=t.id.key[1];t.MOMENT=t.moment;t.STATUS=t.status;t.TEXT=t.text
s.EventsTable=t;E:require_storage{{from={{s.EventsTable}}}}
local start=tq.value(tq.Time,'2026-01-01T00:00:00Z')
local cutoff=tq.value(tq.Time,'2026-01-02T00:00:00Z')
s.Win=E:filter({first})
s.Final={later}
local out=s.Final:with_namespace(O)
{fields}
return out
"#
        );
        let sql = sql_of(&body);
        let profile = sql_execution::profile(&sql);
        let predicate = if first.contains("status") {
            "STATUS:="
        } else {
            "MOMENT:>="
        };
        assert_eq!(
            profile.occurrences(&format!(
                "read_predicate:\"fixture\".\"events\":{predicate}"
            )),
            1,
            "{sql}"
        );
        if !first.contains("status") {
            assert_eq!(
                profile.occurrences("read_predicate:\"fixture\".\"events\":MOMENT:<"),
                1,
                "{sql}"
            );
        }
        sql_execution::check(
            &json!({"tables":[{"database":"fixture","name":"events","fields":[{"name":"ID","kind":"integer"},{"name":"MOMENT","kind":"datetime"},{"name":"STATUS","kind":"string"},{"name":"TEXT","kind":"string"}],"rows":[
            {"ID":1,"MOMENT":"2025-12-31T12:00:00Z","STATUS":"unpaid","TEXT":"bad"},
            {"ID":2,"MOMENT":"2026-01-01T12:00:00Z","STATUS":"paid","TEXT":"2026-01-01"},
            {"ID":3,"MOMENT":"2026-01-02T12:00:00Z","STATUS":"unpaid","TEXT":"bad"}
        ]}],"queries":[{"name":"scan guard","sql":sql,"parameters":[],"expected":expected}]}),
            false,
        );
    }
}

#[test]
fn fallible_lookup_filters_bind_each_previous_population_once() {
    let mut samples = Vec::new();
    for count in [6, 12, 24] {
        let body = format!(
            r#"
local D,d=base('D',tq.Integer,{{ok=tq.Bool,ds=tq.String}},{{
 {{ID=1,OK=true,DS='2026-01-01'}},{{ID=2,OK=false,DS='bad'}},{{ID=3,OK=true,DS='2026-01-02'}}}})
local C,c=base('Calendar',tq.Day,{{name=tq.String}},{{{{ID='2026-01-01',NAME='one'}},{{ID='2026-01-02',NAME='two'}}}})
local F=D:filter(d.ok)
for i=1,{count} do local v=F:with_namespace(s); F=F:filter(c.id.key[1]:inverse(v.ds:to_date()).name:ne('two'..i)) end
s.Final=F
local f=s.Final:with_namespace(s)
local out=s.Final:with_namespace(O)
out.identifier=f.id.key[1];out.n=c.id.key[1]:inverse(f.ds:to_date()).name
return out
"#
        );
        let sql = sql_of(&body);
        let profile = sql_execution::profile(&sql);
        assert_eq!(profile.occurrences("join:all"), 1, "{sql}");
        assert_eq!(profile.occurrences("function:TRY_TO_DATE"), 1, "{sql}");
        for i in 1..=count {
            assert_eq!(profile.occurrences(&format!("string:two{i}")), 1, "{sql}");
        }
        samples.push((count, sql_execution::expression_nodes(&sql)));
        assert_sql_rows(&sql, json!([{"identifier":1,"n":"one"},{"identifier":3,"n":"two"}]));
    }
    assert_linear_expression_nodes(&samples);
}

#[test]
fn multi_carrier_case_reads_its_selected_value() {
    for count in [10, 20, 40] {
        let body = format!(
            r#"
local D,d=base('D',tq.Integer,{{k=tq.Integer,z=tq.Integer,ds=tq.String}},{{
 {{ID=1,K=0,Z=0,DS='2026-01-01'}},{{ID=2,K=101,Z=2,DS='bad'}},{{ID=3,K=102,Z=0,DS='2026-01-02'}}}})
local arms={{}}
for i=1,{count} do
 if i%2==0 then arms[#arms+1]={{d.k:eq(100+i),d.ds:to_date()}}
 else arms[#arms+1]={{d.k:eq(100+i),d.id.key[1]/d.z}} end
end
arms[#arms+1]={{d.id.key[1]:eq(1),d.ds:to_date()}}
local out=D:with_namespace(O)
out.identifier=d.id.key[1];out.c=D:case(arms)
return out
"#
        );
        rows(
            &body,
            json!([{"c":"2026-01-01","identifier":1},{"c":"1","identifier":2},{"c":"2026-01-02","identifier":3}]),
        );
    }
}

fn assert_linear_expression_nodes(samples: &[(usize, usize)]) {
    // Equal added work per added input, independent of identifier/literal
    // spelling lengths. A quadratic tree cannot satisfy this equality.
    for triple in samples.windows(3) {
        let [(a, x), (b, y), (c, z)] = triple else {
            unreachable!()
        };
        assert_eq!(
            (z - y) * (b - a),
            (y - x) * (c - b),
            "expression node samples: {samples:?}"
        );
    }
}

#[test]
fn boolean_and_coalesce_keep_their_read_order() {
    for coalesce in [false, true] {
        for count in [2, 4, 8] {
            let expression = if coalesce {
                format!("local v=D:case{{{{d.id.key[1]:eq(1),tq.value(tq.Day,'2026-01-01')}}}}; for i=1,{count} do v=v:coalesce(d.ds:to_date()) end")
            } else {
                format!("local v=d.id.key[1]:eq(2); for i=1,{count} do v=v:and_(d.ds:to_date():gt(tq.value(tq.Day,'2000-01-01'))) end")
            };
            let body = format!(
                r#"
local D,d=base('D',tq.Integer,{{ds=tq.String}},{{{{ID=1,DS='bad'}},{{ID=2,DS='2026-01-02'}}}})
{expression}
local out=D:with_namespace(O)
out.identifier=d.id.key[1];out.v=v
return out
"#
            );
            rows(
                &body,
                if coalesce {
                    json!([{"identifier":1,"v":"2026-01-01"},{"identifier":2,"v":"2026-01-02"}])
                } else {
                    json!([{"identifier":1,"v":false},{"identifier":2,"v":true}])
                },
            );
        }
    }
}

#[test]
fn a_bound_scan_guard_is_the_same_group_key_and_output_expression() {
    let sql = sql_of(
        r#"
s.Event=tq.dimension{key=tq.Integer}
local E=s.Event

E:declare('active',tq.Bool|nil)
E:declare('at',tq.Time)
E:declare('amount',tq.Integer)
local t=E:materialized_as{database='fixture',table='grouped_events'}
t.ID=t.id.key[1];t.ACTIVE=t.active;t.MOMENT=t.at;t.AMOUNT=t.amount
s.Events=t;E:require_storage{from={s.Events}}
s.Observed=E:filter(E.active:is_not())
local e=s.Observed:with_namespace(s)
local key=tq.tuple{day=e.at:to_day(),active=e.active}
local I=key:image()
I.total=e.amount:sum{by=key}
return I
"#,
    );
    sql_execution::validate_grouped_projections(&sql);
    sql_execution::check(
        &json!({"tables":[{"database":"fixture","name":"grouped_events","fields":[
            {"name":"ID","kind":"integer"},{"name":"ACTIVE","kind":"boolean"},{"name":"MOMENT","kind":"datetime"},{"name":"AMOUNT","kind":"integer"}
        ],"rows":[
            {"ID":1,"ACTIVE":false,"MOMENT":"2026-01-01T12:00:00Z","AMOUNT":10},
            {"ID":2,"ACTIVE":true,"MOMENT":"2026-01-02T12:00:00Z","AMOUNT":20},
            {"ID":3,"MOMENT":"2026-01-03T12:00:00Z","AMOUNT":30}
        ]}],"queries":[{"name":"guarded grouping","sql":sql,"selector":true,"parameters":[],"expected":[
            {"active":false,"day":"2026-01-01","total":10},{"active":true,"day":"2026-01-02","total":20}
        ]}]}),
        false,
    );
}

#[test]
fn a_scan_filter_keeps_the_storage_inverses_population_boundary() {
    let sql = sql_of(
        r#"
s.Events=tq.dimension{key=tq.Integer}
local E=s.Events

E:declare('amount',tq.Number)
E:declare('tag',tq.String)
local Big=E:filter(E.amount:gt(15))
local t=Big:materialized_as{database='fixture',table='scoped_events',key={'ID'}}
t.ID=t.id.key[1];t.AMOUNT=t.amount;t.TAG=t.tag
 t:with_inverse(function(rows) return rows:filter(rows.AMOUNT:gt(15)) end)
s.ScopedEvents=t;Big:require_storage{from={s.ScopedEvents}}
O.Big=Big:filter(E.tag:eq('paid'))
local out=O.Big:with_namespace(O)
out.identifier=E.id.key[1]
return out
"#,
    );
    assert_eq!(
        sql_execution::check(
            &json!({"tables":[{"database":"fixture","name":"scoped_events","fields":[{"name":"ID","kind":"integer"},{"name":"AMOUNT","kind":"number"},{"name":"TAG","kind":"string"}],"rows":[{"ID":1,"AMOUNT":10,"TAG":"paid"},{"ID":2,"AMOUNT":20,"TAG":"paid"},{"ID":3,"AMOUNT":30,"TAG":"other"}]}],"queries":[{"name":"inherited source population","sql":sql,"selector":true,"parameters":[],"expected":[[2]]}]}),
            false
        ),
        1
    );
}

#[test]
fn explicit_text_and_json_preserve_values_before_lookups() {
    let source = r#"
local D,d=base('SharedText',tq.Integer,{ok=tq.Bool,ds=tq.String,x=tq.Number},{
 {ID=1,OK=true,DS='2026-01-01',X=3},
 {ID=2,OK=false,DS='bad',X=5}})
local date=D:case{{d.ok,d.ds:to_date()}}
local number=d.x/2
local out=D:with_namespace(O)
out.identifier=d.id.key[1]
out.text=date:to_string();out.json=tq.tuple(date,d.id.key[1])
out.number=number:to_string();out.numeric_json=tq.tuple(number,d.id.key[1])
out.n=Deal:count{by=deal.id.key[1]}:at(d.id.key[1])
return out
"#;
    let sql = sql_of(source);
    sql_execution::check(
        &json!({"tables":[],"queries":[{"name":"shared scalar text","sql":sql,"parameters":[],"expected":[
            {"identifier":1,"text":"2026-01-01","json":"[\"2026-01-01\",1]","number":"1.5","numeric_json":"[1.5,1]","n":1},
            {"identifier":2,"text":null,"json":"[null,2]","number":"2.5","numeric_json":"[2.5,2]","n":1}
        ]}]}),
        false,
    );
}
