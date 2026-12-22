//! Facts of independently declared bases are disjoint (semantics §3): the
//! identity of a fact of `User | Bot` is its base and its payload, so User 42
//! and Bot 42 are two facts in a lookup, a stage of aggregates, a window,
//! grouping, comparison, `uniq` and membership. Each test checks the rows.
use super::*;

/// Users 42 and 7, bots 42 and 8, and deals whose actor is a user or a bot
/// by the same key column.
const ACTORS: &str = r#"

local s,dwh=tq.namespace('s'),tq.namespace('dwh')
tq.use(s)
tq.set_default_namespace(s)
local function base(name, id, props, rows)
  s[name]=tq.dimension{key=id}
  local D=s[name]
  local v=D:with_namespace(s)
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
local User,user=base('User',tq.Integer,{p=tq.String},{{ID=42,P='12'},{ID=7,P='x'}})
local Bot,bot=base('Bot',tq.Integer,{p=tq.String},{{ID=42,P='abc'},{ID=8,P='5'}})
local Svc,svc=base('Svc',tq.String,{lvl=tq.Integer},{{ID='s1',LVL=3}})
local Deal,deal=base('Deal',tq.Integer,{aid=tq.Integer|nil,isu=tq.Bool|nil,amt=tq.Integer|nil},{
  {ID=1,AID=42,ISU=true,AMT=10},{ID=2,AID=42,ISU=false,AMT=20},{ID=3,AID=42,ISU=false,AMT=30},
  {ID=4,AID=7,ISU=true,AMT=40},{ID=5,AID=99,ISU=true,AMT=50},{ID=6,ISU=false,AMT=60},{ID=7,AID=8,AMT=70}})
local ref=deal.isu:choose(user.id.key[1]:inverse(deal.aid),bot.id.key[1]:inverse(deal.aid))
s.Actor=tq.one_of{User,Bot}
local A=s.Actor
local O=tq.file_namespace('output')
"#;

fn rows(body: &str, expected: Value) {
    let source = format!("{ACTORS}{body}");
    let model = Model::new(&[("demo/model.lua", source.as_str())]);
    assert_errors(&model.rebuild(), &[]);
    let packet = json!({"selector":{"path":model.0.join("demo/model.lua")}});
    let query = model.rpc(
        "typeql/explorer",
        json!({"args":["--compile",packet.to_string()]}),
    );
    let sql = query["sql"].as_str().expect("SQL document");
    assert_eq!(
        sql_execution::check(
            &json!({"tables": [], "queries": [{"name": "independent bases", "sql": sql, "selector": true,
                "parameters": [], "expected": expected}]}),
            false
        ),
        1,
        "{sql}"
    );
}

/// P-A: an aggregate grouped by a reference to `User | Bot`, read on a fact
/// of one base or of their union, is the group of that very fact.
#[test]
fn aggregates_by_a_reference_to_several_bases_read_the_group_of_the_fact() {
    rows(
        r#"
User.user_deals=Deal:count{by=ref}
User.spent=deal.amt:sum{by=ref}
A.deals=Deal:count{by=ref}
local out=A:with_namespace(O)
out.key=A:case{{A:is(User),user.id.key[1]},{A:is(Bot),bot.id.key[1]}}
out.bot=A:is(Bot)
out.deals=A.deals
out.user_deals=User.user_deals
out.spent=User.spent
return out
"#,
        json!([
            {"key": 42, "bot": false, "deals": 1, "user_deals": 1, "spent": 10},
            {"key": 7, "bot": false, "deals": 1, "user_deals": 1, "spent": 40},
            {"key": 42, "bot": true, "deals": 2, "user_deals": null, "spent": null},
            {"key": 8, "bot": true, "deals": null, "user_deals": null, "spent": null}
        ]),
    );
}

/// P-B: a window over the union of two bases keeps one row per fact.
#[test]
fn a_window_over_a_union_of_bases_keeps_one_row_per_fact() {
    rows(
        r#"
local key=A:case{{A:is(User),user.id.key[1]},{A:is(Bot),bot.id.key[1]}}
local out=A:with_namespace(O)
out.key=key
out.rn=key:row_number{order_by=key}
return out
"#,
        json!([
            {"key": 7, "rn": 1}, {"key": 8, "rn": 2}, {"key": 42, "rn": 3}, {"key": 42, "rn": 4}
        ]),
    );
}

/// P-C: a window published on the union and read through a reference is
/// the window over the union, the same on every deal of one fact.
#[test]
fn a_window_of_the_union_read_through_a_reference_ranks_the_union() {
    rows(
        r#"
A.key=A:case{{A:is(User),user.id.key[1]*10},{A:is(Bot),bot.id.key[1]*10+1}}
A.rn=A.key:row_number{order_by=A.key}
local out=Deal:with_namespace(O)
out.identifier=deal.id.key[1]
out.rn=ref.rn
out.k=ref.key
return out
"#,
        json!([
            {"identifier": 1, "rn": 3, "k": 420}, {"identifier": 2, "rn": 4, "k": 421}, {"identifier": 3, "rn": 4, "k": 421},
            {"identifier": 4, "rn": 1, "k": 70}, {"identifier": 5, "rn": null, "k": null},
            {"identifier": 6, "rn": null, "k": null}, {"identifier": 7, "rn": null, "k": null}
        ]),
    );
}

/// P-D: an Integer in one part and a Number in another is a Number column.
#[test]
fn integers_and_numbers_of_the_parts_are_one_number_column() {
    rows(
        r#"
local out=A:with_namespace(O)
out.num=A:case{{A:is(User),user.id.key[1]},{A:is(Bot),bot.p:to_number()}}
return out
"#,
        json!([{"num": 42}, {"num": 7}, {"num": null}, {"num": 5}]),
    );
}

/// P-E: membership of a reference to `User | Bot` in a filtered union, the
/// union and one base.
#[test]
fn membership_of_a_reference_to_several_bases_reads_its_base() {
    rows(
        r#"
local big=A:filter(A:case{{A:is(User),user.id.key[1]},{A:is(Bot),bot.id.key[1]}}:gt(10))
local out=Deal:with_namespace(O)
out.identifier=deal.id.key[1]
out.in_big=ref:is(big)
out.in_actor=ref:is(A)
out.in_user=ref:is(User)
return out
"#,
        json!([
            {"identifier": 1, "in_big": true, "in_actor": true, "in_user": true},
            {"identifier": 2, "in_big": true, "in_actor": true, "in_user": false},
            {"identifier": 3, "in_big": true, "in_actor": true, "in_user": false},
            {"identifier": 4, "in_big": false, "in_actor": true, "in_user": true},
            {"identifier": 5, "in_big": false, "in_actor": false, "in_user": false},
            {"identifier": 6, "in_big": false, "in_actor": false, "in_user": false},
            {"identifier": 7, "in_big": false, "in_actor": false, "in_user": false}
        ]),
    );
}

/// P-F: distinct tuples that contain a reference to `User | Bot`.
#[test]
fn distinct_tuples_with_a_reference_to_several_bases_count_both_bases() {
    rows(
        r#"
local out=tq.Unit:with_namespace(O)
out.u_tuple=tq.tuple(ref,deal.isu):uniq()
out.same_flag=tq.tuple(ref,deal.id.key[1]:gt(0)):uniq()
out.u_ref=ref:uniq()
return out
"#,
        json!([{"u_tuple": 6, "same_flag": 4, "u_ref": 3}]),
    );
}

/// P-G: the union of a filter of `User | Bot` with `User` holds each fact once.
#[test]
fn a_union_of_overlapping_populations_of_several_bases_holds_each_fact_once() {
    rows(
        r#"
local key=A:case{{A:is(User),user.id.key[1]},{A:is(Bot),bot.id.key[1]}}
local hi=A:filter(key:gt(10))
local U2=hi|User
local out=tq.Unit:with_namespace(O)
out.n_u2=U2:count()
out.n_hi=hi:count()
out.s_u2=U2:case{{U2:is(User),user.id.key[1]},{U2:is(Bot),bot.id.key[1]}}:sum()
return out
"#,
        json!([{"n_u2": 3, "n_hi": 2, "s_u2": 91}]),
    );
}

fn base_id(base: &str, key: impl Into<Value>) -> String {
    let key = key.into();
    format!(r#"{{"type":{{"@base":["s","{base}"]}},"key":[{key}]}}"#)
}

/// P-H: a product with a union of bases, and a union of bases with
/// identities of different kinds, are shown by their identities.
#[test]
fn products_and_unions_of_bases_show_their_identities() {
    rows(
        r#"
local P=tq.product{a=A,f=Svc}
P.lvl=P.f.lvl
P.isb=P.a:is(Bot)
return P
"#,
        json!([
            {"a":base_id("User",42), "f":base_id("Svc","s1"), "isb":false, "lvl":3},
            {"a":base_id("Bot",42), "f":base_id("Svc","s1"), "isb":true, "lvl":3},
            {"a":base_id("User",7), "f":base_id("Svc","s1"), "isb":false, "lvl":3},
            {"a":base_id("Bot",8), "f":base_id("Svc","s1"), "isb":true, "lvl":3}
        ]),
    );
    rows(
        r#"
s.Mixed=tq.one_of{User,Svc}
local out=s.Mixed:with_namespace(O)
out.me=s.Mixed
return out
"#,
        json!([{"me":base_id("User",42)}, {"me":base_id("User",7)}, {"me":base_id("Svc","s1")}]),
    );
}

/// P-I: a set read as a value on facts of the population it filters is the
/// fact itself where the fact belongs to it and null elsewhere (semantics
/// §2: `x ∉ A ⇒ f(x) = null`).
#[test]
fn a_defined_set_read_on_its_population_is_the_fact_where_it_belongs() {
    rows(
        r#"
local out=Deal:with_namespace(O)
out.identifier=deal.id.key[1]
out.has_aid=deal.aid:defined()
return out
"#,
        json!([
            {"identifier":1, "has_aid":base_id("Deal",1)},
            {"identifier":2, "has_aid":base_id("Deal",2)},
            {"identifier":3, "has_aid":base_id("Deal",3)},
            {"identifier":4, "has_aid":base_id("Deal",4)},
            {"identifier":5, "has_aid":base_id("Deal",5)},
            {"identifier":6, "has_aid":null},
            {"identifier":7, "has_aid":base_id("Deal",7)}
        ]),
    );
}
