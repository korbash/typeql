//! Rules of the SQL planner checked on the rows a query returns (and, for
//! the DAG of a formula, on the size of its SQL).
use super::*;

/// Users, bots and deals whose actor is a user or a bot.
const MODEL: &str = r#"
local tq=require('typeql')
local s,dwh=tq.namespace('s'),tq.namespace('dwh')
tq.use(s)
tq.set_default_namespace(s)
local function base(name, id, props, rows)
  s[name]=tq.dimension()
  local D=s[name]
  local v=D:with_namespace(s)
  v:declare('id',id,{inverse=true})
  local t=tq.catalog{schema=D,rows=rows}
  t.ID=v.id
  local names={}
  for k in pairs(props) do names[#names+1]=k end
  table.sort(names)
  for _,f in ipairs(names) do v:declare(f,props[f]); t[f:upper()]=v[f] end
  dwh[name:upper()]=t
  v:from{dwh[name:upper()]}
  return D,v
end
local User,user=base('User',tq.Integer,{name=tq.String},{{ID=42,NAME='u'},{ID=7,NAME='v'}})
local Bot,bot=base('Bot',tq.Integer,{name=tq.String},{{ID=42,NAME='b'},{ID=8,NAME='c'}})
local Deal,deal=base('Deal',tq.Integer,{aid=tq.Integer|nil,isu=tq.Bool|nil,amt=tq.Integer|nil},{
  {ID=1,AID=42,ISU=true,AMT=10},{ID=2,AID=42,ISU=false,AMT=20},{ID=3,AID=42,ISU=false,AMT=30},
  {ID=4,AID=7,ISU=true,AMT=40},{ID=5,AID=99,ISU=true,AMT=50},{ID=6,ISU=false,AMT=60},{ID=7,AID=8,AMT=70}})
local ref=deal.isu:choose(user.id:inverse(deal.aid),bot.id:inverse(deal.aid))
s.Actor=tq.one_of{User,Bot}
local A=s.Actor
local O=tq.file_namespace('output')
"#;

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
    let sql = sql_of(body);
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
local k=X:case{{X:is(User),user.id},{X:is(Bot),bot.id}}
"#;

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
out.id=deal.id
out.a=Deal:case{{deal.aid:is(),deal.aid+1},default=0}
return out
"#,
        json!([
            {"id":1,"a":0},{"id":2,"a":0},{"id":3,"a":0},{"id":4,"a":0},
            {"id":5,"a":0},{"id":6,"a":null},{"id":7,"a":0}
        ]),
    );
}

#[test]
fn exact_null_scalar_operations_keep_the_receivers_rows() {
    rows(
        r#"
local n=Deal:case{{true,nil}}
local out=Deal:with_namespace(O)
out.id=deal.id
out.add=n+1
out.sub=1-n
out.mul=n*2
out.div=2/n
out.concat=n..'a'
out.neg=-n
out.not_=n:not_()
out.eq=n:eq(deal.id)
out.ne=deal.id:ne(n)
out.lt=n:lt(3)
out.le=deal.id:lte(n)
out.gt=n:gt(3)
out.ge=deal.id:gte(n)
out.text=n:lower()
out.abs=n:abs()
out.round=deal.id:round(n)
out.part=deal.id:to_string():substring(n)
out.cast=n:to_number()
out.date=n:to_date()
out.options=n:to_date(nil)
out.constant=tq.Unit:case{{true,nil}}+deal.id
out.fallback=n:coalesce(5)
out.check=n:is()
return out
"#,
        Value::Array(
            (1..=7)
                .map(|id| {
                    let mut row = json!({"id":id,"fallback":5,"check":true});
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
local n=user.id:inverse(deal.aid)
local out=Deal:with_namespace(O)
out.id=deal.id
out.a=Deal:case{{n:is(),n.constant},default=0}
return out
"#,
        Value::Array(
            (1..=7)
                .map(|id| json!({"id":id,"a":if id>=5 {Value::Null} else {json!(0)}}))
                .collect(),
        ),
    );
}

#[test]
fn incompatible_non_null_arithmetic_still_fails() {
    let source =
        format!("{MODEL}local out=Deal:with_namespace(O)\nout.a=deal.id+'bad'\nreturn out\n");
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
s.Gold=User:filter(user.id:eq(42))
A.w=A:case{{A:is(s.Gold),1},default=2}
s.Left=tq.one_of{s.Gold,Bot}
s.Pair=tq.product{left=s.Left,right=User}
local P=s.Pair
local out=P:with_namespace(O)
out.bot=P.left:is(Bot)
out.l=P:case{{P.left:is(User),P.left.id},{P.left:is(Bot),P.left.id}}
out.r=P.right.id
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
s.Gold=User:filter(user.id:eq(42))
s.Gold.v=s.Gold:case{{true,5}}
A.w=A:case{{A:is(User),s.Gold.v},default=2}
local out=Deal:with_namespace(O)
out.id=deal.id
out.w=user.id:inverse(deal.aid).w
return out
"#,
        json!([
            {"id":1,"w":5},{"id":2,"w":5},{"id":3,"w":5},
            {"id":4,"w":null},{"id":5,"w":null},{"id":6,"w":null},{"id":7,"w":null}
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
out.id=deal.id
out.one=user.id:inverse(deal.aid).one
return out
"#,
        json!([
            {"id": 1, "one": 1}, {"id": 2, "one": 1}, {"id": 3, "one": 1}, {"id": 4, "one": 1},
            {"id": 5, "one": null}, {"id": 6, "one": null}, {"id": 7, "one": null}
        ]),
    );
}

/// The DAG of a formula is translated once per node: `x = x + x` 64 times
/// and a chain of 64 `case` that each read the previous one three times give
/// SQL linear in the size of the formula.
#[test]
fn a_shared_formula_dag_gives_sql_linear_in_its_size() {
    for source in [
        "local x=deal.amt\nfor _=1,N do x=x+x end\nlocal out=Deal:with_namespace(O)\nout.x=x\nreturn out",
        "local e=deal.amt\nfor i=1,N do e=Deal:case{{deal.id:gt(i),e+1},{deal.isu,e*2},default=e} end\nlocal out=Deal:with_namespace(O)\nout.e=e\nreturn out",
    ] {
        let smaller=sql_of(&source.replace("N", "32")).len();
        let larger=sql_of(&source.replace("N", "64")).len();
        assert!(larger > smaller * 3 / 2 && larger < smaller * 5 / 2, "32={smaller}, 64={larger}");
    }
}

/// A `case` whose branches read aggregates grouped by different keys: each
/// fact reads the group of its own branch.
#[test]
fn case_branches_read_aggregates_of_their_own_groups() {
    rows(
        r#"
A.v=A:case{{A:is(User),deal.amt:sum{by=user.id:inverse(deal.aid)}},{A:is(Bot),Deal:count{by=bot.id:inverse(deal.aid)}}}
local out=A:with_namespace(O)
out.key=A:case{{A:is(User),user.id},{A:is(Bot),bot.id}}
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
out.key=A:case{{A:is(User),user.id},{A:is(Bot),bot.id}}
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
User.total=deal.amt:sum{by=user.id:inverse(deal.aid)}
local out=User:with_namespace(O)
out.total=User.total
return out
"#,
    );
    let at = sql_of(
        r#"
local total=deal.amt:sum{by=user.id:inverse(deal.aid)}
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
local tq=require('typeql')
local reports,deals,dwh=tq.namespace('reports'),tq.namespace('deals'),tq.namespace('dwh')
tq.set_default_namespace(reports)
deals.Deal=tq.dimension()
local deal=deals.Deal:with_namespace(deals)
deal:declare('id',tq.Integer,{inverse=true})
deal:declare('amount',tq.Number)
deal:declare('country',tq.String)
deal:declare('day',tq.String)
local d=tq.catalog{schema=deals.Deal,rows={{ID=1,AMOUNT=10,COUNTRY='RU',DAY='d1'},{ID=2,AMOUNT=5,COUNTRY='RU',DAY='d1'},{ID=3,AMOUNT=7,COUNTRY='US',DAY='d1'}}}
d.ID=deal.id;d.AMOUNT=deal.amount;d.COUNTRY=deal.country;d.DAY=deal.day
dwh.DEALS=d
deal:from{dwh.DEALS}
local key=tq.tuple{day=deal.day,country=deal.country}
local Days=key:image()
Days.revenue=deal.amount:sum{by=key}
reports.DailyRevenue=Days
local Daily=reports.DailyRevenue
local daily=Daily:with_namespace(reports)
local t=tq.catalog{schema=Daily,rows={{DAY='d1',COUNTRY='RU',REVENUE=15},{DAY='d1',COUNTRY='US',REVENUE=7},{DAY='d2',COUNTRY='DE',REVENUE=1}}}
t.DAY=daily.day;t.COUNTRY=daily.country;t.REVENUE=daily.revenue
dwh.DAILY=t
daily:from{dwh.DAILY}
local shown=tq.file_namespace('shown')
local view=Daily:with_namespace(shown)
view.day=daily.day;view.country=daily.country;view.revenue=daily.revenue
view.deals=deal.id:count{by=key}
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
    let source = format!("{MODEL}local out=Deal:with_namespace(O)\nout.same=user.id:inverse(deal.aid):eq(42)\nreturn out\n");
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
vt.ID=V.id;vt.NAME=V.name;dwh.VIPS=vt
V:from{dwh.VIPS}
local out=tq.Unit:with_namespace(O)
out.n=(User:filter(user.id:gt(10))|s.Vip):count()
out.reverse=(s.Vip|User:filter(user.id:gt(10))):count()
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
local key=A:case{{A:is(User),user.id},{A:is(Bot),bot.id}}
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
out.n=(user.id:image()|bot.id:image()):count()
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
local key=A:case{{A:is(User),user.id},{A:is(Bot),bot.id}}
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
  t.ID=v.id;t.NAME=v.name;dwh[name:upper()]=t
  v:from{dwh[name:upper()]}
end
subset('Vip',{{ID=42,NAME='u'},{ID=9,NAME='vip'}})
subset('Gold',{{ID=42,NAME='u'},{ID=7,NAME='v'}})
s.Both=s.Vip|s.Gold
local out=s.Both:with_namespace(O)
out.id=person.id
out.name=person.name
return out
"#,
        json!([{"id": 42, "name": "u"}, {"id": 7, "name": "v"}, {"id": 9, "name": "vip"}]),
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
local buyer=user.id:inverse(deal.aid)
User.total=deal.amt:sum{by=buyer}
User.m=(deal.amt/buyer.total):max{by=buyer}
User.n=(deal.amt/buyer.m):max{by=buyer}
local out=User:with_namespace(O)
out.id=user.id;out.n=User.n
return out
"#,
        json!([{"id":42,"n":60},{"id":7,"n":40}]),
    );
}

/// Q2: a fact and a raw value remain distinct inside a well-typed union.
#[test]
fn a_fact_or_raw_value_compares_by_typed_identity() {
    rows(
        r#"
local out=Deal:with_namespace(O)
out.id=deal.id
out.same=deal.isu:choose(user.id:inverse(deal.aid),deal.aid):eq(42)
return out
"#,
        json!([
            {"id":1,"same":false},{"id":2,"same":true},{"id":3,"same":true},
            {"id":4,"same":false},{"id":5,"same":null},{"id":6,"same":null},{"id":7,"same":null}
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
local I=user.id:image{"key"}
local J=bot.id:image{"key"}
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
out.id=deal.id;out.fact=deal.isu:defined()
return out
"#,
        json!([
            {"id":1,"fact":1},{"id":2,"fact":2},{"id":3,"fact":3},
            {"id":4,"fact":4},{"id":5,"fact":5},{"id":6,"fact":6},{"id":7,"fact":null}
        ]),
    );
}

/// N1: a single-base reference next to a union reference keeps its payload
/// when the tuple's identity is laid out and read back through an image.
#[test]
fn tuple_image_roles_keep_both_single_and_multiple_base_references() {
    rows(
        r#"
local key=tq.tuple{a=ref,b=bot.id:inverse(deal.aid)}
local I=key:image()
I.n=Deal:count{by=key}
I.bb=I.b.name
return I
"#,
        json!([
            {"a":42,"b":42,"bb":"b","n":1},
            {"a":42,"b":42,"bb":"b","n":2},
            {"a":7,"b":null,"bb":null,"n":1},
            {"a":null,"b":null,"bb":null,"n":2},
            {"a":null,"b":8,"bb":"c","n":1}
        ]),
    );
}

/// N2: a metric on a derived union is null outside its exact domain.
#[test]
fn a_metric_of_a_filtered_union_keeps_its_domain_through_a_reference() {
    rows(
        r#"
s.VB=User:filter(user.id:gt(10))|Bot
local V=s.VB
V.k=V:case{{V:is(User),user.id},{V:is(Bot),bot.id*1000}}
local out=Deal:with_namespace(O)
out.id=deal.id;out.k=ref.k
return out
"#,
        json!([
            {"id":1,"k":42},{"id":2,"k":42000},{"id":3,"k":42000},
            {"id":4,"k":null},{"id":5,"k":null},{"id":6,"k":null},{"id":7,"k":null}
        ]),
    );
}

/// N3: reading through the union-valued role of an image preserves the
/// base, including equal payloads from different independent bases.
#[test]
fn a_union_role_of_an_image_reads_the_metric_of_its_fact() {
    rows(
        r#"
A.k=A:case{{A:is(User),user.id},{A:is(Bot),bot.id*1000}}
local I=tq.tuple{a=ref,t=deal.isu}:image()
I.ak=I.a.k
return I
"#,
        json!([
            {"a":42,"t":true,"ak":42},{"a":42,"t":false,"ak":42000},
            {"a":7,"t":true,"ak":7},{"a":null,"t":true,"ak":null},
            {"a":null,"t":false,"ak":null},{"a":null,"t":null,"ak":null}
        ]),
    );
}

/// R4: an outer window orders already computed inner-window values.
#[test]
fn a_window_over_a_window_uses_a_separate_stage() {
    rows(
        r#"
A.k=A:case{{A:is(User),user.id*10},{A:is(Bot),bot.id*10+1}}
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
local buyer=user.id:inverse(deal.aid)
User.total=deal.amt:sum{by=buyer}
s.Day=deal.isu:image{"day"}
s.Day.m=(deal.amt+buyer.total):max{by=deal.isu}
User.n=(deal.amt+deal.isu.m):max{by=buyer}
local out=User:with_namespace(O)
out.id=user.id;out.n=User.n
return out
"#,
        json!([{"id":42,"n":120},{"id":7,"n":120}]),
    );
}

/// A population error occurs before any display column is read.
#[test]
fn a_population_failure_does_not_blame_the_first_display_column() {
    let source = r#"
local tq=require('typeql')
local s=tq.namespace('s')
tq.use(s)
s.Missing=tq.dimension()
s.Missing:with_namespace(s):declare('id',tq.Integer,{inverse=true})
return s.Missing
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let output = model.command(&["sql"]);
    assert!(!output.status.success());
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(
        message.contains("logical dimension has no explicitly selected physical implementation"),
        "{message}"
    );
    assert!(!message.contains("display column"), "{message}");
    assert!(message.contains("model.lua:5"), "{message}");
    assert!(!message.contains("__typeql_"), "{message}");
}

/// R3: the first key component may be null in a successful tuple lookup.
#[test]
fn a_nullable_tuple_key_finds_a_fact_in_each_recovered_part() {
    rows(
        r#"
s.Event=tq.dimension()
local e=s.Event:with_namespace(s)
e:declare('id',tq.product{a=tq.String|nil,b=tq.Integer},{inverse=true})
e:declare('kind',tq.value(tq.String,'p1')|tq.value(tq.String,'p2'))
e:declare('day',tq.Integer)
local sources={}
for i,route in ipairs{'p1','p2'} do
 local Part=s.Event:filter(e.kind:eq(route))
 local t=tq.catalog{schema=Part,rows={{ID=i,DAY=i*10},{ID=i+10,A='x',DAY=i*100}}}
 t.ID=e.id.b;t.A=e.id.a;t.DAY=e.day
 dwh['E'..i]=t;sources[#sources+1]=dwh['E'..i]
end
e:from(sources)
s.Event.key=e.id
local out=Deal:with_namespace(O)
out.id=deal.id
out.day=s.Event.key:inverse(tq.tuple{a=tq.value(tq.String|nil,nil),b=deal.id}).day
return out
"#,
        json!([{"id":1,"day":10},{"id":2,"day":20},{"id":3,"day":null},
        {"id":4,"day":null},{"id":5,"day":null},{"id":6,"day":null},{"id":7,"day":null}]),
    );
}

/// Recovered facts keep their identity when an image discards their original lookup rows.
#[test]
fn an_image_role_reads_a_metric_of_a_recovered_union() {
    rows(
        r#"
s.Event=tq.dimension()
local e=s.Event:with_namespace(s)
e:declare('id',tq.product{a=tq.String|nil,b=tq.Integer},{inverse=true})
e:declare('kind',tq.value(tq.String,'p1')|tq.value(tq.String,'p2'))
e:declare('day',tq.Integer)
local sources={}
for i,route in ipairs{'p1','p2'} do
 local Part=s.Event:filter(e.kind:eq(route))
 local t=tq.catalog{schema=Part,rows={{ID=i,DAY=i*10},{ID=i+10,A='x',DAY=i*100}}}
 t.ID=e.id.b;t.A=e.id.a;t.DAY=e.day
 dwh['E'..i]=t;sources[#sources+1]=dwh['E'..i]
end
e:from(sources)
s.Event.key=e.id
s.Event._value=e.day
local found=s.Event.id:inverse(tq.tuple{a=tq.value(tq.String|nil,nil),b=deal.id})
local I=tq.tuple{event=found,serial=deal.id}:image()
I.day=I.event.day
return I
"#,
        json!([
            {"event":10,"serial":1,"day":10},{"event":20,"serial":2,"day":20},
            {"event":null,"serial":3,"day":null},{"event":null,"serial":4,"day":null},
            {"event":null,"serial":5,"day":null},{"event":null,"serial":6,"day":null},
            {"event":null,"serial":7,"day":null}
        ]),
    );
}

/// N5: a local prepared metric reports its own saved assignment location.
#[test]
fn a_local_prepared_display_error_has_its_assignment_location() {
    let source = format!(
        "{MODEL}local I=user.id:image{{'key'}}\nI.bad=tq.tuple{{a=I.key,b=I.key}}\nreturn I\n"
    );
    let line = source
        .lines()
        .position(|line| line.starts_with("I.bad="))
        .unwrap()
        + 1;
    let model = Model::new(&[("demo/model.lua", source.as_str())]);
    assert_errors(&model.rebuild(), &[]);
    let output = model.command(&["sql"]);
    assert!(!output.status.success());
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(
        message.contains("display column bad requires a common SQL scalar type")
            && message.contains(&format!("model.lua:{line}")),
        "{message}"
    );
}

/// N1 also applies when a case selects the complete tuple.
#[test]
fn a_case_tuple_image_retains_a_single_base_reference_role() {
    rows(
        r#"
local key=Deal:case{{deal.id:lte(3),tq.tuple{a=deal.isu,b=user.id:inverse(deal.aid)}}}
local I=key:image()
I.bb=I.b.name
I.n=Deal:count{by=key}
return I
"#,
        json!([{"a":true,"b":42,"bb":"u","n":1},{"a":false,"b":42,"bb":"u","n":2}]),
    );
}

/// N4: scalar cases created by composite lowering are shared before windows.
#[test]
fn windows_reuse_the_lowered_composite_partition_key() {
    let sql = sql_of(
        r#"
local out=Deal:with_namespace(O)
out.id=deal.id
out.rn=deal.amt:row_number{partition_by=ref,order_by=deal.amt}
out.lg=deal.amt:lag{partition_by=ref,order_by=deal.id}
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
local I=user.id:image{'key'}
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
s.Event=tq.dimension()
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
I:from(sources)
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
s.Vip=User:filter(user.id:gt(10))
local V=s.Vip
V.key=user.id
local out=Deal:with_namespace(O)
out.id=deal.id;out.name=V.key:inverse(deal.aid).name
return out
"#,
        json!([{"id":1,"name":"u"},{"id":2,"name":"u"},{"id":3,"name":"u"},
        {"id":4,"name":null},{"id":5,"name":null},{"id":6,"name":null},{"id":7,"name":null}]),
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
out.id=machine.id;out.kind=machine.kind
return out
"#,
        json!([{"id":42,"kind":"b"},{"id":8,"kind":"c"}]),
    );
}

/// Logical and physical row sharing must use different row aliases.
#[test]
fn repeated_reference_labels_do_not_alias_boolean_presence_columns() {
    rows(
        r#"
local L,l=base('L',tq.String,{},{{ID='42'}})
local R,r=base('R',tq.String,{kind=tq.String},{{ID='42',KIND='bot'}})
local x=deal.isu:choose(l.id:inverse(deal.aid:to_string()),r.id:inverse(deal.aid:to_string()))
local out=Deal:with_namespace(O)
out.id=deal.id;out.actor=x;out.kind=x.kind;out.again=x.kind
out.present=x:is_not()
return out
"#,
        json!([
            {"id":1,"actor":"42","kind":null,"again":null,"present":true},
            {"id":2,"actor":"42","kind":"bot","again":"bot","present":true},
            {"id":3,"actor":"42","kind":"bot","again":"bot","present":true},
            {"id":4,"actor":null,"kind":null,"again":null,"present":false},
            {"id":5,"actor":null,"kind":null,"again":null,"present":false},
            {"id":6,"actor":null,"kind":null,"again":null,"present":false},
            {"id":7,"actor":null,"kind":null,"again":null,"present":false}
        ]),
    );
}

/// Recovered identities are values, including an exactly decoded expression.
#[test]
fn an_image_reference_reads_a_fact_with_a_computed_stored_identity() {
    rows(
        r#"
s.Person=tq.dimension()
local P=s.Person
P:declare('id',tq.Integer,{inverse=true});P:declare('name',tq.String)
local t=tq.catalog{schema=P,rows={{ENC=101,NAME='one'},{ENC=102,NAME='two'}}}
t.ENC=P.id+100;t.NAME=P.name;dwh.PERSONS=t
P:from{dwh.PERSONS}
local I=tq.tuple{person=P.id:inverse(deal.id),serial=deal.id}:image()
I.label=I.person.name
return I
"#,
        json!([
            {"label":"one","person":1,"serial":1},
            {"label":"two","person":2,"serial":2},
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
s.Person=tq.dimension()
local P=s.Person
P:declare('id',tq.Integer,{inverse=true});P:declare('name',tq.String);P:declare('score',tq.Integer)
local t=tq.catalog{schema=P,rows={{ID=1,NAME='one'},{ID=2,NAME='two'}}}
t.ID=P.id;t.NAME=P.name;dwh.NAMES=t
local u=tq.catalog{schema=P,rows={{ENC=101,SCORE=10},{ENC=102,SCORE=20}}}
u.ENC=P.id+100;u.SCORE=P.score;dwh.SCORES=u
P:from{dwh.NAMES,dwh.SCORES}
return P
"#,
        json!([{"id":1,"name":"one","score":10},{"id":2,"name":"two","score":20}]),
    );
}

/// A physical-layout refusal is contextualized at the requested column.
#[test]
fn an_unsupported_stored_layout_names_the_column_and_its_declaration() {
    let source = r#"local tq=require('typeql')
local s,dwh=tq.namespace('s'),tq.namespace('dwh')
tq.use(s);tq.set_default_namespace(s)
s.Person=tq.dimension()
local P=s.Person
P:declare('id',tq.Integer,{inverse=true})
P:declare('value',tq.product{a=tq.Integer,b=tq.Integer}|tq.product{x=tq.Integer,y=tq.Integer})
P.flag=P.value:is(tq.product{a=tq.Integer,b=tq.Integer})
local t=P:materialized_as{database='snowflake',table='MIXED'}
t.ID=P.id;t.VALUE=P.value;dwh.MIXED=t
P:from{dwh.MIXED}
local out=P:with_namespace(tq.file_namespace('output'))
out.flag=P.flag
return out
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let output = model.command(&["sql"]);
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
s.Person=tq.dimension()
local P=s.Person
P:declare('id',tq.Integer,{inverse=true})
P:declare('value',tq.product{a=tq.Integer,b=tq.Integer}|tq.Integer)
local t=tq.catalog{schema=P,rows={{ID=1,VALUE=10},{ID=2,VALUE=20}}}
t.ID=P.id;t.VALUE=P.value;dwh.MIXED=t
P:from{dwh.MIXED}
local out=P:with_namespace(O)
out.id=P.id
return out
"#,
        json!([{"id":1},{"id":2}]),
    );
}

/// A stored scalar and a stored product are distinguished by their native kinds.
#[test]
fn a_stored_scalar_or_tuple_keeps_its_kind_and_components() {
    let sql = sql_of(
        r#"
s.Person=tq.dimension()
local P=s.Person
local Pair=tq.product{a=tq.Integer,b=tq.Integer}
P:declare('id',tq.Integer,{inverse=true})
P:declare('value',Pair|tq.Integer)
local t=P:materialized_as{database='fixture',table='MIXED'}
t.ID=P.id;t.VALUE=P.value;dwh.MIXED=t
P:from{dwh.MIXED}
local out=P:with_namespace(O)
out.id=P.id;out.is_int=P.value:is(tq.Integer)
out.a=P:case{{P.value:is(Pair),P.value.a}}
out.number=P:case{{P.value:is(tq.Integer),P.value}}
return out
"#,
    );
    let fixture = json!({"tables":[{"database":"fixture","name":"MIXED",
        "fields":[{"name":"ID","kind":"integer"},{"name":"VALUE","kind":"any"}],
        "rows":[{"ID":1,"VALUE":10},{"ID":2,"VALUE":[3,4]}]}],
        "queries":[{"name":"stored scalar or tuple","sql":sql,"selector":true,"parameters":[],
            "expected":[{"id":1,"is_int":true,"a":null,"number":10},
                {"id":2,"is_int":false,"a":3,"number":null}]}]});
    assert_eq!(sql_execution::check(&fixture, false), 1, "{sql}");
}

/// A filter's predicate is an aggregate dependency of every consumer of it.
#[test]
fn aggregate_levels_follow_dependencies_through_a_filtered_set() {
    rows(
        r#"
local Day,day=base('Day',tq.Integer,{},{{ID=1},{ID=2}})
local date=day.id:inverse(deal.id:lt(4):choose(1,2))
local buyer=user.id:inverse(deal.aid)
Day.u=deal.amt:sum{by=date}
User.a=(deal.amt/date.u):sum{by=buyer}
local Big=Deal:filter(buyer.a:gt(0))
Day.t=Big.amt:sum{by=day.id:inverse(Big.id:lt(4):choose(1,2))}
User.c=(deal.amt/date.t):sum{by=buyer}
local out=User:with_namespace(O)
out.id=user.id;out.c=User.c
return out
"#,
        json!([{"id":42,"c":1},{"id":7,"c":1}]),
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
I.score=A:case{{A:is(User),user.id}}:sum{by=k}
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
local k=X:case{{X:is(User),user.id},{X:is(Bot),bot.id}}:gt(8)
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
local k=X:case{{X:is(User),user.id},{X:is(Bot),bot.id},{X:is(Svc),svc.id}}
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
local k=A:case{{A:is(User),user.id-7},{A:is(Bot),bot.id*0.0}}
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
out.n=P:case{{P.actor:is(User),P.actor.id}}:max()
out.b=F:case{{F.actor:is(Bot),F.actor.id}}:max()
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
out.b=Q.other.a.id;out.x=Q.pair.flipped.left_name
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
fn a_union_metric_reference_uses_one_relation_and_one_lookup() {
    let sql = sql_of(
        r#"
A.amt=deal.amt:sum{by=ref}
local out=Deal:with_namespace(O)
out.id=deal.id;out.a=ref.amt;out.b=ref.amt+1
return out
"#,
    );
    assert_eq!(sql.matches("_metric\" AS (").count(), 1, "{sql}");
    assert_eq!(
        sql.lines()
            .filter(|line| line.contains("JOIN") && line.contains("_metric\" AS"))
            .count(),
        1,
        "{sql}"
    );
}

#[test]
fn a_pointwise_union_metric_reads_no_declaration_population() {
    let source = r#"
A.w=A:case{{A:is(User),1},default=2}
local out=Deal:with_namespace(O)
out.id=deal.id;out.w=ref.w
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
          {"id":1,"w":1},{"id":2,"w":2},{"id":3,"w":2},{"id":4,"w":1},
          {"id":5,"w":null},{"id":6,"w":null},{"id":7,"w":null}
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
s.Gold=User:filter(user.id:eq(42))
s.Gold.gold=s.Gold:case{{true,true}}
local out=A:with_namespace(O)
out.bot=A:is(Bot)
out.id=A:case{{A:is(User),user.id},{A:is(Bot),bot.id}}
out.v=A:case{{User.never,0},{User.gold,1},default=3}
return out
"#,
        json!([
            {"bot":false,"id":42,"v":1},{"bot":false,"id":7,"v":3},
            {"bot":true,"id":42,"v":3},{"bot":true,"id":8,"v":3}
        ]),
    );
}

/// Fields shared by local descriptors still report the displayed descriptor.
#[test]
fn a_prepared_field_location_belongs_to_the_displayed_descriptor() {
    let source=format!("{MODEL}\nlocal I=user.id:image{{'key'}}\nI.bad=tq.tuple{{a=I.key,b=I.key}}\nlocal J=user.id:image{{'key'}}\nJ.extra=J.key+1\nJ.bad=I.bad\nreturn J\n");
    let line = source
        .lines()
        .position(|line| line.starts_with("J.bad="))
        .unwrap()
        + 1;
    let model = Model::new(&[("demo/model.lua", source.as_str())]);
    assert_errors(&model.rebuild(), &[]);
    let output = model.command(&["sql"]);
    assert!(!output.status.success());
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(message.contains(&format!("model.lua:{line}")), "{message}");
}

#[test]
fn a_nested_case_keeps_its_values_when_another_column_reads_its_input() {
    let common = r#"
local inner=A:case{{A:is(User),user.id},{A:is(Bot),bot.id}}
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
local I=user.id:inverse(deal.aid):image()
s.RefImage=I
local out=s.RefImage:with_namespace(O)
out.id=I.id;out.w=I.w;out.next=I.w+1
return out
"#,
        json!([{"id":42,"w":5,"next":6},{"id":7,"w":5,"next":6}]),
    );
}

#[test]
fn a_tuple_reference_image_groups_by_a_wider_union_metric() {
    rows(
        r#"
A.k=A:case{{A:is(User),user.id},{A:is(Bot),bot.id*1000}}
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
out.n=P:count();out.s=(P.r.id+P.z.id):sum()
return out
"#,
        json!([{"n":16,"s":800}]),
    );
}

#[test]
fn nested_product_roles_of_the_same_base_keep_their_own_bindings() {
    rows(
        r#"
A.k=A:case{{A:is(User),user.id},{A:is(Bot),bot.id}}
local P=tq.product{p=tq.product{l=A,r=A},z=Bot}
local K=P.z.id:image{"key"}
K.n=P:count{by=P.z.id}
K.s=(P.p.l.k+P.p.r.k):sum{by=P.z.id}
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
local k=A:case{{A:is(User),user.id}}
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
fn a_tuple_identity_uses_its_scalar_display_setting_in_a_union() {
    rows(
        r#"
s.K=tq.dimension()
local K=s.K
local k=K:with_namespace(s)
k:declare('id',tq.product{a=tq.Integer,b=tq.String},{inverse=true})
local t=tq.catalog{schema=K,rows={{A=42,B='x'}}}
t.A=k.id.a; t.B=k.id.b
dwh.K=t; k:from{dwh.K}
K._value=k.id.a*2
local out=Deal:with_namespace(O)
out.m=deal.isu:choose(k.id:inverse(tq.tuple{a=deal.aid,b=deal.id:literal('x',tq.String)}),deal.amt)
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
out.m=deal.isu:choose(deal.id:literal('2024-05-01',tq.Day),
    deal.id:literal('2024-05-01T12:30:00Z',tq.Time))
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
local day=deal.id:literal('2024-05-01',tq.Day)
local time=deal.id:literal('2024-05-01T12:30:00Z',tq.Time)
local key=tq.tuple{id=deal.id,
    day=Deal:case{{deal.isu,deal.id:eq(2)},default=day},
    time=Deal:case{{deal.isu,deal.id:eq(2)},default=time}}
return key:image()
"#,
        json!([{"id":1,"day":"false","time":"false"},
            {"id":2,"day":"2024-05-01","time":"2024-05-01T12:30:00.000000000+00:00"},
            {"id":3,"day":"2024-05-01","time":"2024-05-01T12:30:00.000000000+00:00"},
            {"id":4,"day":"false","time":"false"},{"id":5,"day":"false","time":"false"},
            {"id":6,"day":"2024-05-01","time":"2024-05-01T12:30:00.000000000+00:00"},
            {"id":7,"day":"2024-05-01","time":"2024-05-01T12:30:00.000000000+00:00"}]),
    );
}

#[test]
fn a_reference_without_a_scalar_identity_locates_its_display_column() {
    let source = format!(
        "{MODEL}{}",
        r#"
s.K=tq.dimension()
local K=s.K
local k=K:with_namespace(s)
k:declare('id',tq.product{a=tq.Integer,b=tq.String},{inverse=true})
local t=tq.catalog{schema=K,rows={{A=42,B='x'}}}
t.A=k.id.a; t.B=k.id.b
dwh.K=t; k:from{dwh.K}
local out=Deal:with_namespace(O)
out.bad=deal.isu:choose(k.id:inverse(tq.tuple{a=deal.aid,b=deal.id:literal('x',tq.String)}),deal.amt)
return out
"#
    );
    let line = source
        .lines()
        .position(|line| line.starts_with("out.bad="))
        .unwrap()
        + 1;
    let model = Model::new(&[("demo/model.lua", source.as_str())]);
    assert_errors(&model.rebuild(), &[]);
    let output = model.command(&["sql"]);
    assert!(!output.status.success());
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(
        message.contains("display column bad requires a common SQL scalar type")
            && message.contains(&format!("model.lua:{line}")),
        "{message}"
    );
    assert!(!message.contains("display projection"), "{message}");
}

#[test]
fn mixed_nominal_and_scalar_display_uses_each_alternatives_scalar() {
    rows(
        r#"
local out=Deal:with_namespace(O)
out.m=deal.isu:choose(user.id:inverse(deal.aid),deal.amt)
out.n=deal.isu:choose(user.id:inverse(deal.aid),deal.amt/2)
return out
"#,
        json!([{"m":42,"n":42},{"m":20,"n":10},{"m":30,"n":15},
            {"m":7,"n":7},{"m":null,"n":null},{"m":60,"n":30},{"m":null,"n":null}]),
    );
}

#[test]
fn mixed_display_is_preserved_in_image_roles_without_merging_typed_keys() {
    rows(
        r#"
local v=deal.isu:choose(user.id:inverse(deal.aid),deal.aid)
local key=tq.tuple{v=v,flag=deal.id:literal(true,tq.Bool)}
local I=key:image()
I.n=Deal:count{by=key}
return I
"#,
        json!([{"v":42,"flag":true,"n":1},{"v":42,"flag":true,"n":2},
            {"v":7,"flag":true,"n":1},{"v":null,"flag":true,"n":3}]),
    );
}

#[test]
fn mixed_partial_published_display_reads_the_fact_setting_and_scalar() {
    rows(
        r#"
User._value=user.id*2
Bot.mix=bot.id:eq(42):choose(user.id:inverse(bot.id),bot.id)
local out=A:with_namespace(O)
out.m=A.mix
return out
"#,
        json!([{"m":null},{"m":null},{"m":84},{"m":8}]),
    );
}

#[test]
fn partial_nominal_union_display_uses_the_identity_carrier() {
    rows(
        r#"
Bot.mirror=bot.id:eq(42):choose(user.id:inverse(bot.id),bot.id:inverse(bot.id))
local out=A:with_namespace(O)
out.m=A.mirror
return out
"#,
        json!([{"m":null},{"m":null},{"m":42},{"m":8}]),
    );
}

#[test]
fn total_nominal_union_display_keeps_integer_identities() {
    rows(
        r#"
local out=Deal:with_namespace(O)
out.m=ref
return out
"#,
        json!([{"m":42},{"m":42},{"m":42},{"m":7},{"m":null},{"m":null},{"m":null}]),
    );
}

#[test]
fn a_partial_union_valued_display_column_keeps_null_outside_its_receiver() {
    rows(
        r#"
s.Eligible=User:filter(user.id:gt(10))
local E=s.Eligible
E.label=E:case{{user.id:eq(42),'u'},default=tq.unit}
return A:with_namespace(s:only{'label'})
"#,
        json!([{"label":"u"},{"label":null},{"label":null},{"label":null}]),
    );
}

#[test]
fn a_population_failure_locates_the_returned_local_set() {
    let source = r#"
local tq=require('typeql')
local s=tq.namespace('s')
tq.use(s)
s.Missing=tq.dimension()
s.Missing:with_namespace(s):declare('id',tq.Integer,{inverse=true})
local I=s.Missing:filter(s.Missing.id:gt(0))
local J=s.Missing:filter(s.Missing.id:gt(1))
return J
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let reply = model.rpc_reply(
        "typeql/explorer",
        json!({"args":["--compile",json!({
        "selector":{"path":model.0.join("demo/model.lua")}
    }).to_string()]}),
    );
    let message = reply["error"]["message"]
        .as_str()
        .expect("population error");
    assert!(
        message.contains("logical dimension has no explicitly selected physical implementation"),
        "{message}"
    );
    assert!(message.contains("model.lua:8"), "{message}");
    assert!(!message.contains("display column"), "{message}");
}
