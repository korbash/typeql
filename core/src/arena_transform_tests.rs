//! Differential oracle: the previous Graph algorithms are retained only under
//! cfg(test), independently of the new shared typed walker.
use super::*;
use crate::arena_transform::{self as typed, Transform};
use crate::formula::{Expression, Metadata};
use std::collections::HashMap;

fn isolated(f: impl FnOnce()) {
    crate::context::enter(std::rc::Rc::new(crate::context::CoreContext::default()), f)
}
fn put(value: Value) -> usize {
    super::put(value).unwrap()
}
fn register_plans() {
    crate::catalog::register_plans(
        serde_json::from_value(json!([
            {"id":11,"tag":"model","identity":"id","schema":[]},
            {"id":12,"tag":"project","schema":[]},
            {"id":13,"tag":"values","schema":[]},
            {"id":14,"tag":"values","schema":[]}
        ]))
        .unwrap(),
    )
    .unwrap();
}
fn graph(roots: &[usize]) -> Value {
    capture(&json!({"version":1,"shallow_plans":false,"source":{"tag":"unit"},"plans":[],"expression_roots":roots})).unwrap()
}
fn legacy(roots: &[usize], operation: &Transform) -> Vec<usize> {
    let mut formulas =
        crate::expressions::Formulas::new(serde_json::from_value(graph(roots)).unwrap()).unwrap();
    let values = formulas.legacy_transform(roots, operation).unwrap();
    let result = finish(json!({"values":values,"expressions":formulas.graph.expressions})).unwrap();
    serde_json::from_value(result["values"].clone()).unwrap()
}
fn normalized(id: usize) -> Value {
    let mut e = crate::context::with(|c| c.arena.borrow().get(id).unwrap().clone());
    let mut children = HashMap::new();
    e.map_links(false, &mut |id, name| {
        if id > 0 {
            children.insert((name.to_string(), id), normalized(id));
        }
        Ok(id)
    })
    .unwrap();
    fn replace(value: &mut Value, key: &str, children: &HashMap<(String, usize), Value>) {
        if let Some(id) = value.as_u64() {
            if let Some(node) = children.get(&(key.to_string(), id as usize)) {
                *value = node.clone();
            }
        }
    }
    let mut value = e.to_value();
    for key in crate::formula::CHILDREN.iter().copied().chain(["value"]) {
        if key == "value" && e.tag() == "literal" {
            continue;
        }
        replace(&mut value[key], key, &children);
    }
    for key in crate::formula::LISTS {
        for child in value
            .get_mut(*key)
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            replace(child, key, &children);
        }
    }
    for (list, names) in [
        ("branches", &["when", "then_value"][..]),
        ("named_fields", &["value"][..]),
    ] {
        for item in value
            .get_mut(list)
            .and_then(Value::as_array_mut)
            .into_iter()
            .flatten()
        {
            for name in names {
                replace(
                    &mut item[*name],
                    if list == "named_fields" {
                        "named_fields"
                    } else {
                        name
                    },
                    &children,
                );
            }
        }
    }
    value
}
fn compare(roots: &[usize], operation: &Transform) -> Vec<usize> {
    let originals = crate::context::with(|c| {
        c.arena
            .borrow()
            .nodes
            .iter()
            .unwrap()
            .map(|(id, node)| (id, node.to_value()))
            .collect::<Vec<_>>()
    });
    let expected = legacy(roots, operation);
    let captures = crate::context::with(|c| c.stats.arena_captures.get());
    let actual = typed::metric_transform(|| typed::registered(roots, operation)).unwrap();
    crate::context::with(|c| {
        assert_eq!(c.stats.arena_captures.get(), captures);
        assert_eq!(c.stats.transform_captures.get(), 0);
        for (id, original) in &originals {
            assert_eq!(c.arena.borrow().get(*id).unwrap().to_value(), *original);
        }
    });
    assert_eq!(
        actual.iter().map(|id| normalized(*id)).collect::<Vec<_>>(),
        expected
            .iter()
            .map(|id| normalized(*id))
            .collect::<Vec<_>>()
    );
    actual
}

#[test]
fn shared_roots_reuse_unchanged_nodes_and_process_each_dag_node_once() {
    isolated(|| {
        register_plans();
        let amount = put(json!({"tag":"field","plan":11,"name":"amount"}));
        let unrelated = put(json!({"tag":"field","plan":13,"name":"kept"}));
        let parent = put(json!({"tag":"literal","value":7}));
        let shared = put(
            json!({"tag":"binary","operator":"+","left":amount,"right":unrelated,"description":"retain metadata","field_parent":amount,"named_fields":[{"name":"axis","value":unrelated}]}),
        );
        let formula = put(json!({"tag":"call","name":"abs","arguments":[shared,shared]}));
        let operation = Transform::Pullback {
            from: 11,
            parent,
            projection: HashMap::new(),
        };
        let result = compare(&[shared, formula, unrelated], &operation);
        assert_eq!(result[2], unrelated);
        assert_eq!(
            node(result[1]).unwrap()["arguments"],
            json!([result[0], result[0]])
        );
        assert_eq!(node(result[0]).unwrap()["field_parent"], amount);
        assert_eq!(node(result[0]).unwrap()["description"], "retain metadata");
        crate::context::with(|c| assert_eq!(c.stats.transform_visits.get(), 4));
        let second = typed::registered(&[shared, formula], &operation).unwrap();
        assert_eq!(second, result[..2]); // typed nodes share the existing interner
    });
}

#[test]
fn pullback_projection_precedes_identity_and_visits_nested_candidates() {
    isolated(|| {
        register_plans();
        let identity = put(json!({"tag":"field","plan":11,"name":"id"}));
        let field = put(json!({"tag":"field","plan":11,"name":"amount"}));
        let parent = put(json!({"tag":"literal","value":7}));
        let projected = put(json!({"tag":"literal","value":42}));
        let query = put(
            json!({"tag":"in_query","value":field,"candidate":identity,"candidate_source":{"tag":"plan","id":11}}),
        );
        let result = compare(
            &[identity, field, query],
            &Transform::Pullback {
                from: 11,
                parent,
                projection: HashMap::from([("id".into(), projected)]),
            },
        );
        assert_eq!(result[0], projected);
        assert_eq!(node(result[2]).unwrap()["candidate"], projected);
        assert_eq!(node(result[2]).unwrap()["candidate_source"]["id"], 11);
        let result = compare(
            &[identity],
            &Transform::Pullback {
                from: 11,
                parent,
                projection: HashMap::new(),
            },
        );
        assert_eq!(result[0], parent);
    });
}

#[test]
fn rebase_preserves_nested_source_boundaries_and_source_metadata() {
    isolated(|| {
        register_plans();
        let field = put(json!({"tag":"field","plan":11,"name":"country"}));
        let other = put(json!({"tag":"field","plan":13,"name":"remote"}));
        let query = put(
            json!({"tag":"in_query","value":field,"candidate":field,"candidate_source":{"tag":"plan","id":11}}),
        );
        let range = put(json!({"tag":"range_contains","parameter":field,"value":field}));
        let relation = put(
            json!({"tag":"metric_relation","parent":field,"key":field,"value":field,"value_source":{"tag":"plan","id":11},"dimension_filter":field,"field_parent":field,"asof":"event"}),
        );
        let aggregate = put(
            json!({"tag":"aggregate","name":"sum","metric":field,"dimensions":[field,other],"metric_source":{"tag":"plan","id":11,"custom":"dropped as before"},"dimension_filter":field,"origin":other,"kind":"number"}),
        );
        let top = put(
            json!({"tag":"top","value":field,"by":field,"other":other,"limit":2,"input_source":{"tag":"plan","id":11}}),
        );
        let root = put(json!({"tag":"pair","values":[query,range,relation,aggregate,top]}));
        let result = compare(
            &[root],
            &Transform::Rebase {
                from: 11,
                to: 12,
                names: HashMap::from([("country".into(), "renamed".into())]),
            },
        );
        let children = node(result[0]).unwrap()["values"]
            .as_array()
            .unwrap()
            .clone();
        let get = |index: usize| node(children[index].as_u64().unwrap() as usize).unwrap();
        assert_eq!(get(0)["candidate"], field);
        assert_eq!(get(1)["parameter"], field);
        assert_eq!(get(2)["key"], field);
        assert_eq!(get(2)["value"], field);
        assert_eq!(get(2)["dimension_filter"], field);
        assert_eq!(get(3)["metric_source"]["id"], 12);
        assert_eq!(get(3)["kind"], "number");
        assert_eq!(get(4)["input_source"]["id"], 12);
    });
}

#[test]
fn registered_keys_match_legacy_keys_for_formula_variants_and_renamed_fields() {
    isolated(|| {
        register_plans();
        let a = put(json!({"tag":"field","plan":11,"name":"a"}));
        let b = put(json!({"tag":"literal","value":{"values":[false,null,1.5]}}));
        let mut roots = vec![a, b];
        for value in [
            json!({"tag":"null"}),
            json!({"tag":"parameter","name":"date"}),
            json!({"tag":"binary","operator":"+","left":a,"right":b}),
            json!({"tag":"compare","operator":"=","left":a,"right":b}),
            json!({"tag":"boolean","operator":"AND","left":a,"right":b}),
            json!({"tag":"unary","operator":"NOT","operand":a}),
            json!({"tag":"call","name":"f","arguments":[a,b]}),
            json!({"tag":"coalesce","arguments":[a,b]}),
            json!({"tag":"case","branches":[{"when":a,"then_value":b}],"default":a}),
            json!({"tag":"in","value":a,"candidates":[b]}),
            json!({"tag":"in_query","value":a,"candidate":b,"candidate_source":{"tag":"unit"}}),
            json!({"tag":"null_check","value":a,"negated":true}),
            json!({"tag":"range_contains","parameter":a,"value":b}),
            json!({"tag":"aggregate","name":"sum","metric":a,"dimensions":[b],"dimension_filter":a}),
            json!({"tag":"window","name":"rank","metric":a,"arguments":[b],"partition_by":[a],"order_by":[b]}),
            json!({"tag":"cube","value":a}),
            json!({"tag":"grouping_flag","value":a}),
            json!({"tag":"top","value":a,"by":b,"other":a,"limit":7}),
            json!({"tag":"pair","values":[a,b]}),
            json!({"tag":"value_union","alternatives":[a,b]}),
            json!({"tag":"relation","parent":a,"target":{"table":"t","column":"id"}}),
            json!({"tag":"metric_relation","parent":a,"key":b,"value":a,"value_source":{"tag":"plan","id":11},"asof":"event"}),
            json!({"tag":"record","plan":11}),
            json!({"tag":"property","parent":a,"name":"amount"}),
            json!({"tag":"result","description":"report"}),
            json!({"tag":"struct","name":"Fields"}),
            json!({"tag":"unused","name":"ignored"}),
        ] {
            roots.push(put(value));
        }
        let mut formulas =
            crate::expressions::Formulas::new(serde_json::from_value(graph(&roots)).unwrap())
                .unwrap();
        let expected = roots
            .iter()
            .map(|id| formulas.key(*id).unwrap())
            .collect::<Vec<_>>();
        let captures = crate::context::with(|c| c.stats.arena_captures.get());
        let actual = typed::registered_keys(&roots).unwrap();
        assert_eq!(actual, expected);
        assert_eq!(
            keys(&roots.iter().map(|id| json!(id)).collect::<Vec<_>>()).unwrap(),
            actual.iter().map(|key| json!(key)).collect::<Vec<_>>()
        );
        crate::context::with(|c| assert_eq!(captures, c.stats.arena_captures.get()));
        let names = typed::rebase_names(
            &[
                ("old".into(), Some(actual[0].clone())),
                ("same".into(), Some(actual[0].clone())),
            ],
            &[
                ("new".into(), Some(actual[0].clone())),
                ("same".into(), Some(actual[1].clone())),
            ],
        );
        assert_eq!(names, HashMap::from([("old".into(), "new".into())]));
    });
}

#[test]
fn current_runtime_sources_targets_and_plan_identity_are_seen_after_updates() {
    isolated(|| {
        register_plans();
        let a = put(json!({"tag":"field","plan":11,"name":"id"}));
        let parent = put(json!({"tag":"literal","value":7}));
        crate::context::with(|c| {
            c.catalog
                .borrow_mut()
                .sources
                .bind(
                    &json!({"_runtime":100}),
                    Some(&json!({"tag":"plan","id":11})),
                )
                .unwrap()
        });
        crate::catalog::evaluate(&json!({"method":"target","runtime":101,"plan":13})).unwrap();
        let aggregate = put(
            json!({"tag":"aggregate","name":"sum","metric":a,"dimensions":[],"metric_source":{"_runtime":100},"source_type":{"_runtime":101}}),
        );
        let relation = put(
            json!({"tag":"metric_relation","parent":a,"key":a,"value":a,"value_source":{"_runtime":100}}),
        );
        let operation = Transform::Rebase {
            from: 11,
            to: 12,
            names: HashMap::new(),
        };
        let result = compare(&[aggregate], &operation);
        assert_eq!(node(result[0]).unwrap()["metric_source"]["id"], 12);
        assert_eq!(node(result[0]).unwrap()["target_plan"], 13);
        let first = typed::registered_keys(&[relation]).unwrap();
        crate::context::with(|c| {
            c.catalog
                .borrow_mut()
                .sources
                .bind(
                    &json!({"_runtime":100}),
                    Some(&json!({"tag":"plan","id":14})),
                )
                .unwrap()
        });
        crate::catalog::evaluate(&json!({"method":"target","runtime":101,"plan":14})).unwrap();
        crate::catalog::evaluate(&json!({"method":"reverse","plan":11,"reverse":14})).unwrap();
        let second = typed::registered_keys(&[relation]).unwrap();
        assert_ne!(first, second);
        let result = compare(&[aggregate], &operation);
        assert_eq!(node(result[0]).unwrap()["metric_source"]["id"], 14);
        assert_eq!(node(result[0]).unwrap()["target_plan"], 14);
        crate::catalog::register_plans(
            serde_json::from_value(
                json!([{"id":11,"tag":"model","identity":"new_id","schema":[]}]),
            )
            .unwrap(),
        )
        .unwrap();
        let result = compare(
            &[a],
            &Transform::Pullback {
                from: 11,
                parent,
                projection: HashMap::new(),
            },
        );
        assert_eq!(node(result[0]).unwrap()["tag"], "property");
    });
}

#[test]
fn malformed_handles_cycles_and_runtime_sources_return_errors_without_borrow_panics() {
    isolated(|| {
        register_plans();
        let a = put(json!({"tag":"field","plan":11,"name":"amount"}));
        let operation = Transform::Pullback {
            from: 11,
            parent: a,
            projection: HashMap::from([("amount".into(), 999999)]),
        };
        assert!(typed::registered(&[a], &operation)
            .unwrap_err()
            .to_string()
            .contains("unknown formula"));
        assert!(typed::registered_keys(&[999999]).is_err());
        assert!(typed::registered_keys(&[0]).is_err());
        let invalid_plan = Transform::Rebase {
            from: 11,
            to: 999999,
            names: HashMap::new(),
        };
        assert!(typed::registered(&[a], &invalid_plan)
            .unwrap_err()
            .to_string()
            .contains("unknown registered plan"));
        let invalid_parent = Transform::Pullback {
            from: 11,
            parent: 999999,
            projection: HashMap::from([("amount".into(), a)]),
        };
        assert!(typed::registered(&[a], &invalid_parent)
            .unwrap_err()
            .to_string()
            .contains("unknown formula"));
        let cyclic = crate::context::with(|c| {
            let mut arena = c.arena.borrow_mut();
            let id = arena.next_id().unwrap();
            arena
                .add(Expression::Unary {
                    meta: Metadata::default(),
                    operator: crate::formula::Operator::Not,
                    operand: id,
                })
                .unwrap()
        });
        let operation = Transform::Rebase {
            from: 11,
            to: 12,
            names: HashMap::new(),
        };
        assert!(
            typed::metric_transform(|| typed::registered(&[cyclic], &operation))
                .unwrap_err()
                .to_string()
                .contains("cyclic")
        );
        assert!(typed::registered_keys(&[cyclic])
            .unwrap_err()
            .to_string()
            .contains("cyclic"));
        let missing = put(
            json!({"tag":"aggregate","name":"sum","metric":a,"dimensions":[],"metric_source":{"_runtime":999999}}),
        );
        assert!(typed::registered(&[missing], &operation).is_err());
        crate::catalog::evaluate(&json!({"method":"target","runtime":700,"plan":999999})).unwrap();
        let missing_target =
            put(json!({"tag":"unary","operator":"-","operand":a,"source_type":{"_runtime":700}}));
        assert!(typed::registered(&[missing_target], &operation)
            .unwrap_err()
            .to_string()
            .contains("unknown registered target plan"));
        let cyclic_source = crate::context::with(|c| {
            let mut catalog = c.catalog.borrow_mut();
            let mut record = crate::sources::Record {
                data: crate::catalog::Source {
                    tag: "group".into(),
                    key: Some("cyclic".into()),
                    ..crate::catalog::Source::default()
                },
                input: None,
                alternatives: vec![],
                branches: vec![],
            };
            let id = catalog.sources.insert_record(record.clone()).unwrap();
            record.input = Some(id);
            catalog.sources.insert_record(record).unwrap();
            catalog
                .sources
                .bind_id(&json!({"_runtime":701}), id)
                .unwrap();
            put(
                json!({"tag":"aggregate","name":"sum","metric":a,"dimensions":[],"metric_source":{"_runtime":701}}),
            )
        });
        assert!(typed::registered(&[cyclic_source], &operation)
            .unwrap_err()
            .to_string()
            .contains("cyclic source"));
        let depth = crate::context::with(|c| c.stats.transform_depth.get());
        assert_eq!(depth, 0);
        assert!(typed::registered(&[a], &operation).is_ok());
    });
}

#[test]
fn external_adapter_keeps_origin_metadata_and_matches_the_legacy_algorithm() {
    isolated(|| {
        register_plans();
        let a = put(json!({"tag":"field","plan":11,"name":"amount"}));
        let expression =
            put(json!({"tag":"unary","operator":"-","operand":a,"description":"keep","origin":a}));
        let closed = graph(&[expression, expression]);
        let mut old =
            crate::expressions::Formulas::new(serde_json::from_value(closed.clone()).unwrap())
                .unwrap();
        let operation = Transform::Rebase {
            from: 11,
            to: 12,
            names: HashMap::new(),
        };
        let old_roots = old
            .legacy_transform(&[expression, expression], &operation)
            .unwrap();
        let result = crate::expressions::evaluate(
            &json!({"method":"rebase","from":11,"to":12,"graph":closed}),
        )
        .unwrap();
        assert_eq!(result["values"][0], result["values"][1]);
        let changed =
            &result["expressions"]["nodes"][result["values"][0].as_u64().unwrap().to_string()];
        assert_eq!(changed["origin"], a);
        assert_eq!(changed["description"], "keep");
        assert_eq!(
            old.graph.expressions.get(old_roots[0]).unwrap().to_value()["origin"],
            changed["origin"]
        );
    });
}
