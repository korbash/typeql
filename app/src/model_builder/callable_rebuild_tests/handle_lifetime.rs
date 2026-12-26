use super::*;

const DEALS: &str = r#"
local ns=tq.namespace('shop')
tq.set_default_namespace(ns)
tq.use(ns)
local Deal=tq.dimension{key=tq.Integer}
ns.Deal=Deal
Deal:declare('amount',tq.Integer)
local rows=Deal:materialized_as{database='example',table='deals',key={'ID'}}
rows.ID=Deal.id.key[1]
rows.AMOUNT=Deal.amount
ns.Deals=rows
"#;

const FACTORY: &str = r#"
local shop=tq.use('shop')
local Deal=shop.Deal
local x=Deal.amount+1
local function add(k) return x+k end
local methods={add=add}
methods.self=methods
tq.namespace('factory').make=function(k) return methods.self.add(k) end
"#;

fn consumer(k: usize) -> String {
    format!(
        r#"
collectgarbage('collect')
local shop=tq.use('shop')
local factory=tq.use('factory')
local ns=tq.namespace('report')
tq.use(ns)
shop.Deal:with_namespace(ns).total=factory.make({k})
return shop.Deal
"#
    )
}

#[test]
fn anonymous_captures_survive_without_a_consumer_and_are_replaced_with_the_provider() {
    let mut warm = Project::new();
    warm.write("deals.lua", Some(DEALS));
    warm.write("factory.lua", Some(FACTORY));
    // Nothing outside the closure uses the anonymous expression at this commit.
    assert_eq!(warm.model().rebuild(|| false).unwrap()["errors"], json!([]));
    let changed = FACTORY.replace("amount+1", "amount+7");
    for (provider, k) in [(FACTORY, 3), (FACTORY, 4), (&changed, 4), (&changed, 9)] {
        warm.write("factory.lua", Some(provider));
        warm.write("project.lua", Some(&consumer(k)));
        let actual = warm.observation();
        assert!(actual.0.is_empty(), "{actual:?}");
        assert!(actual.1["sql"].is_string(), "{actual:?}");
        let mut cold = Project::new();
        cold.write("deals.lua", Some(DEALS));
        cold.write("factory.lua", Some(provider));
        cold.write("project.lua", Some(&consumer(k)));
        assert_eq!(actual, cold.observation());
    }

    warm.write("factory.lua", None);
    assert!(!warm.observation().0.is_empty());
    warm.write("factory.lua", Some(FACTORY));
    assert!(warm.observation().0.is_empty());
}

#[test]
fn revised_receivers_and_their_types_survive_reexport() {
    let mut project = Project::new();
    let provider = format!(
        r#"{DEALS}
Deal.margin=Deal.amount+1
ns.make=function(k)
  local product=Deal*tq.Unit
  return Deal.margin+k,product
end"#
    );
    project.write("deals.lua", Some(&provider));
    project.write(
        "relay.lua",
        Some("local shop=tq.use('shop'); tq.namespace('factory').make=shop.make"),
    );
    assert_eq!(
        project.model().rebuild(|| false).unwrap()["errors"],
        json!([])
    );
    for k in [1, 2] {
        project.write("project.lua", Some(&consumer(k)));
        let report = project.model().rebuild(|| false).unwrap();
        assert_eq!(report["errors"], json!([]), "{report}");
        assert_eq!(report["attempt"]["modules"], json!(["project"]), "{report}");
    }
}

#[test]
fn restored_memo_output_needs_no_transport_address_or_live_provider() {
    let mut project = Project::new();
    project.write("deals.lua", Some(DEALS));
    project.write(
        "provider.lua",
        Some("tq.use('shop'); tq.namespace('shared').make=function(Deal) return Deal.amount+1 end"),
    );
    let consumer = r#"
local shop=tq.use('shop')
local shared=tq.use('shared')
local x=shared.make(shop.Deal)
local out=shop.Deal:with_namespace(tq.namespace('report'))
out.final=x+1
return out
"#;
    project.write("project.lua", Some(consumer));
    assert_eq!(
        project.model().rebuild(|| false).unwrap()["errors"],
        json!([])
    );
    project.restart();
    project.write("project.lua", Some(&consumer.replace("x+1", "x+2")));
    let report = project.model().rebuild(|| false).unwrap();
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(report["attempt"]["modules"], json!(["project"]), "{report}");
    assert_eq!(report["attempt"]["memo_hits"], 1, "{report}");
}

#[test]
fn captured_declaration_follows_its_domain_when_an_alias_is_rebound() {
    let factory = r#"
local n=tq.namespace('factory')
local shop=tq.use('shop')
local m=shop.U:with_namespace(n):declare('cost',tq.Integer)
n.make=function(k) return m+k end
n.get=function() return {cost=m} end
"#;
    let consumer = |k| {
        format!(
            r#"
local n=tq.use('factory')
local shop=tq.use('shop')
local output=shop.U:with_namespace(n)
output.total=n.make({k})
output.final=n.get().cost+{k}
return shop.U
"#
        )
    };
    check_rebound_domain(factory, consumer);
}

#[test]
fn memoized_declaration_on_a_captured_receiver_follows_the_new_domain() {
    let factory = r#"
local n=tq.namespace('factory')
local U=tq.use('shop').U
n.get=function() return U:with_namespace(n):declare('cost',tq.Integer) end
"#;
    check_rebound_domain(factory, |k| {
        format!(
            r#"
local n=tq.use('factory')
local shop=tq.use('shop')
shop.U:with_namespace(n).final=n.get()+{k}
return shop.U
"#
        )
    });
}

fn check_rebound_domain(factory: &str, consumer: impl Fn(i32) -> String) {
    let mut warm = Project::new();
    let types = "local ns=tq.namespace('types'); ns.A=tq.dimension{key=tq.Integer}; ns.B=tq.dimension{key=tq.Integer}";
    let schema = "local t=tq.use('types'); tq.namespace('shop').U=t.B";
    warm.write("types.lua", Some(types));
    warm.write("schema.lua", Some(&schema.replace("t.B", "t.A")));
    warm.write("factory.lua", Some(factory));
    warm.write("project.lua", Some(&consumer(1)));
    assert_eq!(warm.model().rebuild(|| false).unwrap()["errors"], json!([]));
    warm.write("schema.lua", Some(schema));
    let rebound = warm.model().rebuild(|| false).unwrap();
    assert_eq!(rebound["errors"], json!([]), "{rebound}");
    assert_eq!(
        rebound["attempt"]["modules"],
        json!(["schema"]),
        "{rebound}"
    );
    for k in [2, 3] {
        let project = consumer(k);
        warm.write("project.lua", Some(&project));
        let actual = warm.model().rebuild(|| false).unwrap();
        assert_eq!(actual["errors"], json!([]), "{actual}");
        assert_eq!(actual["attempt"]["modules"], json!(["project"]), "{actual}");
        assert_eq!(actual["attempt"]["memo_hits"], 1, "{actual}");
        let mut cold = Project::new();
        cold.write("types.lua", Some(types));
        cold.write("schema.lua", Some(schema));
        cold.write("factory.lua", Some(factory));
        cold.write("project.lua", Some(&project));
        let expected = cold.model().rebuild(|| false).unwrap();
        assert_eq!(expected["errors"], json!([]), "{expected}");
        assert_eq!(actual["cells"], expected["cells"]);
        assert_eq!(warm.saved_names(), cold.saved_names());
    }
}

#[test]
fn a_declaration_argument_is_not_its_public_name() {
    let factory = "tq.namespace('fx').mk=function(x) return x+1 end";
    let source = r#"
local s=tq.use('shop')
local fx=tq.use('fx')
local D=s.Deal:with_namespace(s)
local cost=D:declare('cost',tq.Integer)
D.total=fx.mk(cost)
D.other=fx.mk(D.amount)
local rows=s.Deal:materialized_as{database='example',table='costs',key={'ID'}}
rows.ID=D.id.key[1]
rows.COST=cost
s.Costs=rows
return s.Deal
"#;
    let mut warm = Project::new();
    let mut saved = BTreeMap::from([
        ("a_deals.lua", DEALS.to_owned()),
        ("b_factory.lua", factory.to_owned()),
        ("project.lua", source.to_owned()),
    ]);
    for (name, body) in &saved {
        warm.write(name, Some(body));
    }
    let initial = assert_review_state(&mut warm, &saved, "integer cost");
    assert!(initial.0.is_empty(), "{initial:?}");
    for kind in ["String", "Integer"] {
        let project = source.replace("Integer", kind);
        warm.write("project.lua", Some(&project));
        saved.insert("project.lua", project);
        let report = warm.model().rebuild(|| false).unwrap();
        assert_eq!(report["attempt"]["memo_hits"], 1, "{report}");
        assert_eq!(report["attempt"]["constructor_calls"], 1, "{report}");
        let (errors, _) = assert_review_state(&mut warm, &saved, kind);
        if kind == "String" {
            assert!(
                errors
                    .iter()
                    .any(|e| e.contains("incompatible with expected String")),
                "{errors:?}"
            );
        } else {
            assert!(errors.is_empty(), "{errors:?}");
        }
    }
}

#[test]
fn memo_declarations_stay_distinct_when_two_domains_merge_then_separate() {
    for calls in ["fx.publish()", "fx.publish(2); fx.publish(3)"] {
        check_parked_calls(calls);
    }
}

fn check_parked_calls(calls: &str) {
    let distinct =
        "local s=tq.use('shop'); local a=tq.namespace('aliases'); a.Small=s.Deal:filter(s.Deal.amount:lte(5)); a.Big=s.Deal:filter(s.Deal.amount:gt(5))";
    // Small keeps its domain, and Big moves onto it.
    let equal =
        "local s=tq.use('shop'); local a=tq.namespace('aliases'); a.Small=s.Deal:filter(s.Deal.amount:lte(5)); a.Big=s.Deal:filter(s.Deal.amount:lte(5))";
    let factory = r#"
tq.use('shop')
local a=tq.use('aliases')
tq.namespace('fx').publish=function(k)
  local m=tq.namespace('metrics')
  if not k or k==2 then a.Small:with_namespace(m).v=a.Small.amount*2 end
  if not k or k==3 then a.Big:with_namespace(m).v=a.Big.amount*3 end
end
"#;
    let caller = format!("local fx=tq.use('fx'); {calls}");
    let report = "tq.use('metrics'); return tq.use('shop').Deal";
    let mut warm = Project::new();
    let mut saved = BTreeMap::from([
        ("a_deals.lua", DEALS.to_owned()),
        ("b_domains.lua", distinct.to_owned()),
        ("c_publish.lua", factory.to_owned()),
        ("d_caller.lua", caller.clone()),
        ("project.lua", report.to_owned()),
    ]);
    for (name, source) in &saved {
        warm.write(name, Some(source));
    }
    let initial = assert_review_state(&mut warm, &saved, "two distinct domains");
    assert!(initial.0.is_empty(), "{initial:?}");
    for (file, source, duplicate) in [
        ("b_domains.lua", equal, true),
        ("d_caller.lua", &format!("{caller}; local edit=1"), true),
        ("b_domains.lua", distinct, false),
        ("d_caller.lua", &format!("{caller}; local edit=2"), false),
        ("d_caller.lua", &format!("{caller}; {calls}"), true),
        ("d_caller.lua", caller.as_str(), false),
    ] {
        saved.insert(file, source.to_owned());
        warm.write(file, Some(source));
        let result = assert_review_state(&mut warm, &saved, source);
        assert_eq!(
            result.0.iter().any(|e| e.contains("duplicate export")),
            duplicate,
            "{result:?}"
        );
        if !duplicate {
            assert!(result.0.is_empty(), "{result:?}");
        }
    }
}

#[test]
fn replay_uses_the_parked_declaration_site_and_current_documentation() {
    check_replayed_publication(true);
    check_replayed_publication(false);
}

fn check_replayed_publication(restart: bool) {
    use typeql_core::read_model::InventoryScope;
    let factory = r#"
local s=tq.use('shop')
local a=tq.use('aliases')
tq.namespace('fx').publish=function(k)
  local m=tq.namespace('metrics')
  --- Calculated label
  s.Deal:with_namespace(tq.namespace('fields')):declare('fee'..k,tq.Integer,{doc='Explicit label'})
  --- Old tax label
  s.Deal:with_namespace(tq.namespace('fields')):declare('tax'..k,tq.Integer)
  --- Deal amount doubled
  if not k or k==2 then a.Small:with_namespace(m).v=a.Small.amount*2 end
  --- Big amount tripled
  if not k or k==3 then a.Big:with_namespace(m).v=a.Big.amount*3 end
end
"#;
    let mut warm = Project::new();
    let mut saved = BTreeMap::from([
        ("a_deals.lua", DEALS.to_owned()),
        ("b_domains.lua", "local s=tq.use('shop'); local a=tq.namespace('aliases'); a.Small=s.Deal:filter(s.Deal.amount:lte(5)); a.Big=s.Deal:filter(s.Deal.amount:gt(5))".to_owned()),
        ("c_publish.lua", factory.to_owned()),
        ("d_caller.lua", "local fx=tq.use('fx'); fx.publish(2); fx.publish(3)".to_owned()),
        ("project.lua", "tq.use('metrics'); return tq.use('shop').Deal".to_owned()),
    ]);
    for (name, body) in &saved {
        warm.write(name, Some(body));
    }
    let initial = warm.model().rebuild(|| false).unwrap();
    assert_eq!(initial["errors"], json!([]), "{initial}");
    let equal = "local s=tq.use('shop'); local a=tq.namespace('aliases'); a.Small=s.Deal; a.Big=s.Deal";
    warm.write("b_domains.lua", Some(equal));
    saved.insert("b_domains.lua", equal.to_owned());
    let merged = warm.model().rebuild(|| false).unwrap();
    assert!(
        merged["errors"].to_string().contains("duplicate export"),
        "{merged}"
    );

    // First replay the parked call alone. Then edit the same publication
    // again when it is the holder. A new call on a live closure can still
    // run the original text just before the memo hit.
    for (edit, doc) in ["Updated triple amount", "New triple amount"]
        .into_iter()
        .enumerate()
    {
        let source = factory
            .replace(
                "  --- Big amount tripled",
                &format!("{}  --- {doc}", "\n".repeat(edit + 1)),
            )
            .replace("Calculated label", "Replacement label")
            .replace("Old tax label", "Updated tax label");
        warm.write("c_publish.lua", Some(&source));
        saved.insert("c_publish.lua", source.clone());
        let trivia = warm.model().rebuild(|| false).unwrap();
        assert_eq!(trivia["attempt"]["modules_executed"], 0, "{trivia}");
        let before = if restart {
            warm.restart();
            String::new()
        } else {
            format!("fx.publish({}); ", edit + 4)
        };
        let caller = format!("local fx=tq.use('fx'); {before}fx.publish(3); local edit={edit}");
        warm.write("d_caller.lua", Some(&caller));
        saved.insert("d_caller.lua", caller);
        let replay = warm.model().rebuild(|| false).unwrap();
        assert_eq!(replay["errors"], json!([]), "{replay}");
        assert_eq!(replay["attempt"]["memo_hits"], 1, "{replay}");
        assert_eq!(
            replay["attempt"]["constructor_calls"],
            usize::from(!restart),
            "{replay}"
        );
        let mut cold = Project::new();
        for (name, body) in &saved {
            cold.write(name, Some(body));
        }
        assert_same_builds(&mut warm, &mut cold, doc);
        let anchor = |project: &mut Project| {
            let names = project.model().host.published().unwrap().names().unwrap();
            let metric = |ns: &str, key: &str| {
                let (_, _, name) = names
                    .iter()
                    .find(|(scope, name, _)| {
                        matches!(scope,InventoryScope::Namespace(s) if s==ns)
                            && name.split('\0').next() == Some(key)
                    })
                    .unwrap();
                &name.metadata
            };
            assert_eq!(metric("fields", "fee3").doc(), Some("Explicit label"));
            assert_eq!(metric("fields", "tax3").doc(), Some("Updated tax label"));
            if !restart {
                assert_eq!(
                    metric("fields", &format!("tax{}", edit + 4)).doc(),
                    Some("Updated tax label")
                );
            }
            let metadata = metric("metrics", "v");
            assert_eq!(metadata.doc(), Some(doc));
            let anchor = serde_json::to_value(metadata).unwrap();
            anchor["provenance"]["Declaration"]["publication"]["anchor"]["Token"]
                .as_u64()
                .unwrap()
        };
        assert_eq!(anchor(&mut warm), anchor(&mut cold));
    }
}

#[test]
fn nested_memo_replays_each_read_after_its_metric_changes() {
    let metrics = r#"
local s=tq.use('shop')
s.Deal:with_namespace(tq.namespace('left')).v=s.Deal.amount*2
s.Deal:with_namespace(tq.namespace('right')).v=s.Deal.amount*3
"#;
    let read = r#"
local s=tq.use('shop')
tq.namespace('inner').total=function()
  local spaces={tq.namespace('left'),tq.namespace('right')}
  local values={}
  for i,ns in ipairs(spaces) do
    local deal=s.Deal:with_namespace(ns)
    values[i]=deal.v
  end
  return values[1]+values[2]
end
"#;
    let outer = r#"
local inner=tq.use('inner')
tq.namespace('factory').make=function(k) return inner.total()+k end
"#;
    let setup = |model: &Project, fields: &str, k| {
        model.write("a_deals.lua", Some(DEALS));
        model.write("b_metrics.lua", Some(fields));
        model.write("c_read.lua", Some(read));
        model.write("d_factory.lua", Some(outer));
        model.write("project.lua", Some(&consumer(k)));
    };
    let mut warm = Project::new();
    setup(&warm, metrics, 1);
    // The first namespace declaration must not suppress the one captured
    // by the inner memo. Remove it before the nested hit below.
    let with_namespace = format!("local unused=tq.namespace('left')\n{}", consumer(1));
    warm.write("project.lua", Some(&with_namespace));
    let initial = warm.model().rebuild(|| false).unwrap();
    assert_eq!(initial["errors"], json!([]), "{initial}");
    let changed = metrics.replace("amount*2", "amount*7");
    warm.write("b_metrics.lua", Some(&changed));
    let update = warm.model().rebuild(|| false).unwrap();
    assert_eq!(
        update["attempt"]["modules"],
        json!(["b_metrics"]),
        "{update}"
    );
    let mut cold = Project::new();
    setup(&cold, &changed, 1);
    cold.write("project.lua", Some(&with_namespace));
    assert_same_builds(&mut warm, &mut cold, "after replacing a metric");

    // A different argument forces a new outer call with a cached inner call.
    warm.write("project.lua", Some(&consumer(2)));
    let replay = warm.model().rebuild(|| false).unwrap();
    assert_eq!(replay["errors"], json!([]), "{replay}");
    assert_eq!(replay["attempt"]["memo_hits"], 1, "{replay}");
    assert_eq!(replay["attempt"]["constructor_calls"], 1, "{replay}");
    let mut cold = Project::new();
    setup(&cold, &changed, 2);
    assert_same_builds(&mut warm, &mut cold, "after an inner memo hit");
}

#[test]
fn a_call_publishing_a_closure_reinstalls_the_implementation() {
    let mut project = Project::new();
    project.write(
        "a.lua",
        Some("tq.namespace('a').install=function(ns) ns.get=function(k) return 7+k end end"),
    );
    let b = "local a=tq.use('a'); a.install(tq.namespace('b'))";
    project.write("b.lua", Some(b));
    project.write("project.lua", Some("assert(tq.use('b').get(1)==8)"));
    assert_eq!(
        project.model().rebuild(|| false).unwrap()["errors"],
        json!([])
    );
    project.write("b.lua", Some(&format!("{b}\nlocal unrelated=1")));
    project.write("project.lua", Some("assert(tq.use('b').get(2)==9)"));
    let report = project.model().rebuild(|| false).unwrap();
    assert_eq!(report["errors"], json!([]), "{report}");
    assert!(
        report["attempt"]["modules"]
            .as_array()
            .unwrap()
            .contains(&json!("b")),
        "{report}"
    );
    assert_eq!(report["attempt"]["memo_hits"], 0, "{report}");
}

#[test]
fn a_captured_local_nominal_can_be_published_by_the_caller() {
    let mut project = Project::new();
    project.write("factory.lua",Some("local D=tq.dimension(tq.Integer); tq.namespace('factory').get=function(opts) return D end"));
    assert_eq!(
        project.model().rebuild(|| false).unwrap()["errors"],
        json!([])
    );
    project.write(
        "project.lua",
        Some("local ns=tq.use('factory'); tq.namespace('report').D=ns.get({})"),
    );
    let report = project.model().rebuild(|| false).unwrap();
    assert_eq!(report["errors"], json!([]), "{report}");
}

#[test]
fn mutating_a_dimension_argument_only_disables_the_affected_memos() {
    let functions = r#"
local f=tq.namespace('f')
f.extend=function(d) d.double=d.a*2; return d end
f.extend_view=function(d) d.double=d.amount*2; return d end
f.identity=function(d) return d end
"#;
    let relay = r#"
local outer=tq.namespace('outer')
local f=tq.use('f')
tq.use('shop')
outer.extend=function(d) f.extend(d) end
outer.fresh=function(d)
  local x=d.amount:image{'a'}
  f.extend(x)
  return x
end
"#;
    let setup = |project: &Project, source: &str| {
        project.write("a_deals.lua", Some(DEALS));
        project.write("b_functions.lua", Some(functions));
        project.write("c_relay.lua", Some(relay));
        project.write("project.lua", Some(source));
    };
    for (mutation, executions, hits) in [
        ("local X=s.Deal.amount:image{'a'}; f.extend(X)", 1, 1),
        ("local X=s.Deal.amount:image{'a'}; outer.extend(X)", 2, 1),
        ("local X=s.Deal:with_namespace(s); f.extend_view(X)", 1, 1),
        // The nested write is private to fresh. Its caller receives the
        // resulting image without any changes to the argument s.Deal.
        ("local X=outer.fresh(s.Deal)", 0, 2),
    ] {
        let source = format!(
            r#"
local s=tq.use('shop')
local f=tq.use('f')
local outer=tq.use('outer')
{mutation}
local y=X.double
assert(rawequal(f.identity(X),X))
return X
"#
        );
        let mut warm = Project::new();
        setup(&warm, &source);
        let initial = warm.model().rebuild(|| false).unwrap();
        assert_eq!(initial["errors"], json!([]), "{mutation}: {initial}");

        // Force Lua to execute again with the same arguments. The identity
        // call can always be replayed, even for an already revised X.
        let edited = source.replace("return X", "local unrelated=1\nreturn X");
        warm.write("project.lua", Some(&edited));
        let replay = warm.model().rebuild(|| false).unwrap();
        assert_eq!(replay["errors"], json!([]), "{mutation}: {replay}");
        assert_eq!(replay["attempt"]["modules"], json!(["project"]), "{replay}");
        assert_eq!(
            replay["attempt"]["constructor_calls"], executions,
            "{replay}"
        );
        assert_eq!(replay["attempt"]["memo_hits"], hits, "{replay}");

        let mut cold = Project::new();
        setup(&cold, &edited);
        assert_same_builds(&mut warm, &mut cold, mutation);
    }
}

#[test]
fn a_wrapped_coroutine_cannot_escape_through_an_export() {
    let mut project = Project::new();
    project.write("deals.lua", Some(DEALS));
    project.write(
        "factory.lua",
        Some(
            r#"
local Deal=tq.use('shop').Deal
local x=Deal.amount+1
local step=coroutine.wrap(function() return x end)
local ns=tq.namespace('factory')
ns.make=function(k) return step()+k end
ns.ordinary=function(k)
  local next=coroutine.wrap(function() coroutine.yield(k); return k+1 end)
  return next()+next()
end
"#,
        ),
    );
    project.write(
        "project.lua",
        Some("assert(tq.use('factory').ordinary(1)==3)"),
    );
    let report = project.model().rebuild(|| false).unwrap();
    assert_eq!(report["errors"], json!([]), "{report}");
    for k in [2, 3] {
        project.write("project.lua", Some(&consumer(k)));
        let report = project.model().rebuild(|| false).unwrap();
        assert!(
            report["errors"]
                .to_string()
                .contains("exported Lua functions cannot capture coroutines"),
            "{report}"
        );
    }
}

#[test]
fn iterator_dynamic_helper_and_table_rows_are_fresh_for_each_call() {
    let mut project = Project::new();
    project.write("deals.lua", Some(DEALS));
    project.write(
        "factory.lua",
        Some(
            r#"
local Deal=tq.use('shop').Deal
local take=pairs({Deal.amount+1})
local wrap=load('local x=...; return function() return x end')(Deal.amount+1)
local t=Deal:materialized_as{database='example',table='another',key={'ID'}}
local r=t:row{X=tq.Integer}
tq.namespace('factory').make=function(k)
  local _,x=take()
  t[r.X+1]=Deal.amount
  t.ID=Deal.id.key[1]
  return x+wrap()+k
end
"#,
        ),
    );
    assert_eq!(
        project.model().rebuild(|| false).unwrap()["errors"],
        json!([])
    );
    for k in [2, 3] {
        project.write("project.lua", Some(&consumer(k)));
        let report = project.model().rebuild(|| false).unwrap();
        assert_eq!(report["errors"], json!([]), "{report}");
        assert_eq!(report["attempt"]["modules"], json!(["project"]), "{report}");
    }
}

#[test]
fn local_image_revisions_follow_the_reexporting_closure() {
    let mut project = Project::new();
    project.write("deals.lua", Some(DEALS));
    project.write("factory.lua",Some("local Deal=tq.use('shop').Deal; local X=Deal.amount:image{'a'}; tq.namespace('factory').get=function() return X end"));
    let relay="local n=tq.use('factory'); local Y=n.get(); Y.extra=Y.a+1; tq.namespace('relay').get=function() return Y end";
    project.write("relay.lua", Some(relay));
    project.write(
        "project.lua",
        Some("local Y=tq.use('relay').get(); local out=Y.extra+1; return Y"),
    );
    for edit in ["", "\nlocal unrelated=1"] {
        project.write("relay.lua", Some(&format!("{relay}{edit}")));
        let report = project.model().rebuild(|| false).unwrap();
        assert_eq!(report["errors"], json!([]), "{report}");
        if !edit.is_empty() {
            assert!(
                report["attempt"]["modules"]
                    .as_array()
                    .unwrap()
                    .contains(&json!("relay")),
                "{report}"
            );
            assert!(
                report["attempt"]["memo_hits"].as_u64().unwrap() >= 1,
                "{report}"
            );
        }
    }
}
