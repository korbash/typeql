mod aggregate;
mod application;
mod case;
mod case_sharing;
mod dates;
mod dimension_product;
mod membership;
mod projection;
mod sql_fixture;
mod union;
use super::*;
use crate::storage::cell_operation::{Argument as Syntax, Component, Datum, Member};
use crate::{formula::Metadata, metric_properties::Properties, semantic_plan::values::SetPlan};
use serde_json::{json, Value as Json};
fn setup() -> (crate::temporal::Types, Type) {
    use crate::semantic_plan::identity::{BaseIdentity, BuiltinKind as K, NominalDeclKey};
    let mut types: crate::temporal::Types = [
        K::Number,
        K::String,
        K::Bool,
        K::Null,
        K::Unit,
        K::Time,
        K::Duration,
        K::CalendarDuration,
    ]
    .into_iter()
    .map(|kind| (kind.name().into(), Type::builtin(kind)))
    .collect();
    let integer = Type::refined(types["Number"].clone(), crate::sets::Predicate::Integer);
    types.insert("Integer".into(), integer);
    let item = Type::Base(BaseIdentity::Declared(NominalDeclKey {
        namespace: "demo".into(),
        name: "Item".into(),
    }));
    (types, item)
}
type Cells = BTreeMap<CellId, (CellFormula, Completed)>;

#[test]
fn metric_family_checks_cells_without_a_proven_domain() {
    let (types, dtype) = setup();
    let mut evaluator = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let missing = domain(&mut cells, &dtype);
    let error = evaluator
        .check_metric_domains(
            &"demo".into(),
            "value",
            [&missing].into_iter(),
            &mut |id: &CellId| Ok(cells[id].clone()),
        )
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "incompatible metric domains demo.value: compatibility is not proved"
    );
}

#[test]
fn an_untyped_failure_is_the_fallback_for_an_otherwise_missing_member() {
    use crate::storage::CellNameKey;
    let (types, item) = setup();
    let mut evaluator = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let receiver = domain(&mut cells, &item);
    let value = constant(&mut cells, &receiver, &item, &types["Integer"], 1);
    let failed = insert(
        &mut cells,
        CellFormula {
            operation: Operation::Error("unresolved receiver".into()),
            inputs: vec![],
        },
        Completed::new(Value::Error("unresolved receiver".into()), StaticType::Error).unwrap(),
    );
    let (formula, scope, scope_cell) = file_selection(
        &mut cells,
        &receiver,
        Some("value"),
        None,
        vec![imported("demo")],
    );
    let known = CellNameKey::metric("demo", "value", receiver);
    let unknown = CellNameKey::metric("demo", "value", failed);
    let mut bindings = BTreeMap::from([
        (known.clone(), vec![value]),
        (unknown.clone(), vec![failed]),
        (scope, vec![scope_cell]),
    ]);
    let select = |evaluator: &mut Evaluator, bindings: &BTreeMap<_, Vec<CellId>>| {
        evaluator
            .select_with_names(
                &formula,
                |key| Ok(name_rows(key, bindings).into_iter().map(Into::into).collect()),
                |id: &CellId| Ok(cells[id].clone()),
            )
            .unwrap()
    };
    let (selected, names) = select(&mut evaluator, &bindings);
    assert_eq!(names, [(known.clone(), value)]);
    assert!(selected.inputs.contains(&CellInput::Name(unknown.clone())));

    bindings.remove(&known);
    let (selected, names) = select(&mut evaluator, &bindings);
    assert_eq!(names, [(unknown, failed)]);
    assert!(matches!(
        evaluate(&mut evaluator, &selected, &cells).value,
        Value::Error(cause) if cause.as_str() == "unresolved receiver"
    ));
}

#[test]
fn a_cycle_with_an_unproved_domain_has_one_recipe_across_provisional_keys() {
    use crate::storage::CellNameKey;
    let (types, item) = setup();
    let mut evaluator = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let receiver = domain(&mut cells, &item);
    let (read, scope, scope_cell) = file_selection(
        &mut cells,
        &receiver,
        Some("depends_on_itself"),
        None,
        vec![imported("demo")],
    );
    let failed = insert(
        &mut cells,
        read.clone(),
        Completed::new(Value::Error("unresolved domain".into()), StaticType::Error).unwrap(),
    );
    let mut recipes = Vec::new();
    for label in ["first provisional address", "second provisional address"] {
        let binding = CellNameKey::metric("demo", "depends_on_itself", CellId::fixture(label));
        let names = BTreeMap::from([(binding, vec![failed]), (scope.clone(), vec![scope_cell])]);
        let selected = evaluator
            .select(
                &read,
                |key| Ok(name_rows(key, &names)),
                |id: &CellId| Ok(cells[id].clone()),
            )
            .unwrap();
        assert!(matches!(
            selected.operation.condition(),
            Some(SelectionCondition::RejectedNameCycle { .. })
        ));
        recipes.push(selected.id().unwrap());
    }
    assert_eq!(recipes[0], recipes[1]);
}

#[test]
fn equality_cannot_treat_a_nominal_fact_as_its_numeric_lookup_key() {
    let (types, item) = setup();
    let mut evaluator = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let rows = domain(&mut cells, &item);
    let reference = application::field(&mut cells, &rows, &item, &item, "related", false, false);
    for method in [Method::Eq, Method::Ne] {
        let formula = CellFormula {
            operation: Operation::Call {
                method,
                arguments: vec![Syntax::Scalar(Datum::Integer(5))],
            },
            inputs: vec![CellInput::Cell(reference)],
        };
        let completed = evaluate(&mut evaluator, &formula, &cells);
        assert!(matches!(completed.value, Value::Error(cause) if
            cause.contains("incompatible metric types demo.Item and 5")));
    }
}

fn file_selection(
    cells: &mut Cells,
    receiver: &CellId,
    name: Option<&str>,
    method: Option<&str>,
    imports: Vec<crate::scope::Import>,
) -> (CellFormula, crate::storage::CellNameKey, CellId) {
    let key = crate::storage::CellNameKey::FileScope("fixture.lua".into());
    let scope = crate::scope::FileScope { imports };
    let cell = insert(
        cells,
        CellFormula {
            operation: Operation::Scope(scope.clone()),
            inputs: vec![],
        },
        Completed::new(Value::Scope(scope), StaticType::Scope).unwrap(),
    );
    let access = cell_operation::AccessScope {
        key: key.clone(),
        qualified: false,
    };
    let operation = if method.is_some() {
        Operation::Interface(cell_operation::Interface {
            name: name.map(str::to_owned),
            ..cell_operation::Interface::new(access)
        })
    } else {
        Operation::Member(cell_operation::Member {
            name: name.map(str::to_owned),
            scope: Some(access),
            ..Default::default()
        })
    };
    (
        CellFormula {
            operation,
            inputs: vec![
                CellInput::Cell(receiver.clone()),
                CellInput::Cell(cell.clone()),
                CellInput::Name(key.clone()),
            ],
        },
        key,
        cell,
    )
}
fn imported(namespace: &str) -> crate::scope::Import {
    crate::scope::Import {
        namespace: namespace.into(),
        views: vec![],
    }
}
fn name_rows(
    key: &crate::storage::CellNameKey,
    bindings: &BTreeMap<crate::storage::CellNameKey, Vec<CellId>>,
) -> Vec<(crate::storage::CellNameKey, CellId)> {
    use crate::storage::CellNameKey;
    if let CellNameKey::NamespaceMembers { namespace } = key {
        bindings
            .iter()
            .filter(|(key, _)| key.member().is_some_and(|(scope, _)| scope == namespace))
            .flat_map(|(key, cells)| cells.iter().map(|cell| (key.clone(), *cell)))
            .collect()
    } else if let CellNameKey::NamespaceIncludes { namespace } = key {
        bindings
            .iter()
            .filter(|(key, _)| {
                matches!(key, CellNameKey::Include { namespace: scope, .. } if scope == namespace)
            })
            .flat_map(|(key, cells)| cells.iter().map(|cell| (key.clone(), *cell)))
            .collect()
    } else if let CellNameKey::MetricFamily { namespace, name } = key {
        bindings
            .iter()
            .filter(|(key, _)| {
                key.domain().is_some() && key.member() == Some((namespace, name.as_str()))
            })
            .flat_map(|(key, cells)| cells.iter().map(|cell| (key.clone(), *cell)))
            .chain(
                bindings
                    .get(key)
                    .into_iter()
                    .flatten()
                    .map(|cell| (key.clone(), *cell)),
            )
            .collect()
    } else {
        bindings
            .get(key)
            .into_iter()
            .flatten()
            .map(|cell| (key.clone(), *cell))
            .collect()
    }
}

fn insert(cells: &mut Cells, formula: CellFormula, value: Completed) -> CellId {
    value.validate_inputs(&formula).unwrap();
    let id = formula.id().unwrap();
    cells.insert(id.clone(), (formula, value));
    id
}
fn domain(cells: &mut Cells, dtype: &Type) -> CellId {
    insert(
        cells,
        CellFormula {
            operation: Operation::Dimension {
                declaration: crate::semantic_plan::identity::NominalDeclKey {
                    namespace: "demo".into(),
                    name: "Item".into(),
                },
            },
            inputs: vec![],
        },
        Completed::new(
            Value::Set {
                plan: SetPlan::Static(dtype.clone()),
                source: Some(Source::Nominal {
                    domain: dtype.clone(),
                }),
            },
            StaticType::Set(dtype.clone()),
        )
        .unwrap(),
    )
}
fn constant(
    cells: &mut Cells,
    domain: &CellId,
    domain_type: &Type,
    returns: &Type,
    value: i64,
) -> CellId {
    let expression = Expr::Node(Box::new(Expression {
        meta: Metadata::default(),
        kind: ExpressionKind::Literal {
            value: value.into(),
        },
    }));
    insert(
        cells,
        CellFormula {
            operation: Operation::fixture(
                "constant-metric".into(),
                Datum::from(json!({"value":value,"returns":"Integer"})),
            ),
            inputs: vec![CellInput::Cell(domain.clone())],
        },
        Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source: Source::Input(domain.clone()),

                expression,
                properties: Properties { nullable: false },
                unique: false,
            }),
            StaticType::Metric(MetricType {
                domain: domain_type.clone(),
                result: returns.clone(),
            }),
        )
        .unwrap(),
    )
}
fn add(a: &CellId, b: &CellId) -> CellFormula {
    CellFormula {
        operation: Operation::Binary {
            operator: crate::formula::Operator::Add,
            operands: [None, None],
        },
        inputs: vec![CellInput::Cell(a.clone()), CellInput::Cell(b.clone())],
    }
}
fn evaluate(evaluator: &mut Evaluator, formula: &CellFormula, cells: &Cells) -> Completed {
    evaluator
        .evaluate(formula, |id: &CellId| {
            cells
                .get(id)
                .cloned()
                .ok_or_else(|| crate::CoreError::Internal("missing test cell".into()))
        })
        .unwrap()
}
#[test]
fn implementation_choice_preserves_both_recipes_and_their_common_read() -> Result<()> {
    use crate::semantic_plan::values::{ScalarAccess, ValueProperty};

    let (types, item) = setup();
    let mut evaluator = Evaluator::new(&types)?;
    let mut cells = Cells::new();
    let base = domain(&mut cells, &item);
    let mut read = |name: &str| {
        let formula = CellFormula {
            operation: Operation::ImplementationRead(name.into()),
            inputs: vec![CellInput::Cell(base)],
        };
        let value = evaluate(&mut evaluator, &formula, &cells);
        insert(&mut cells, formula, value)
    };
    let rows = read("rows");
    let other = read("other");
    let maybe = item.join(&types["Null"])?;
    let a = application::field(&mut cells, &rows, &item, &item, "a", true, false);
    let b = application::field(&mut cells, &rows, &item, &maybe, "b", false, true);
    let c = application::field(&mut cells, &other, &item, &maybe, "c", false, true);
    let choice = |inputs: &[CellId]| CellFormula {
        operation: Operation::ImplementationChoice,
        inputs: inputs.iter().copied().map(CellInput::Cell).collect(),
    };
    for recipes in [[a, b], [b, a]] {
        let formula = choice(&recipes);
        let value = evaluate(&mut evaluator, &formula, &cells);
        let (Value::Metric(plan), StaticType::Metric(dtype)) = (&value.value, &value.r#type) else {
            panic!("expected a physical metric");
        };
        assert_eq!(dtype.result, maybe);
        assert!(plan.properties.nullable && !plan.unique);
        let Expr::ImplementationChoice(ids) = &plan.expression else {
            panic!("expected an unresolved choice");
        };
        assert_eq!(ids.as_slice(), recipes.as_slice());
        let id = insert(&mut cells, formula, value);
        let mut fetch = |key: &CellId| Ok(cells[key].clone());
        assert_eq!(
            source::for_cell(&id, &mut fetch)?.id(),
            source::for_cell(&rows, &mut fetch)?.id()
        );
        assert!(matches!(
            ScalarAccess::derive(&id, &mut fetch)?,
            ScalarAccess::Context
        ));
    }
    for invalid in [choice(&[a]), choice(&[a, c])] {
        let result = evaluator.evaluate(&invalid, |id: &CellId| Ok(cells[id].clone()));
        assert!(matches!(result, Err(crate::CoreError::Internal(_))));
    }
    Ok(())
}

#[test]
fn saved_product_error_without_an_explicit_return_type_remains_selectable() {
    let (types, item) = setup();
    let mut evaluator = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let domain = domain(&mut cells, &item);
    let cause = "product components must have the same source";
    let body = insert(
        &mut cells,
        CellFormula {
            operation: Operation::Product {
                named: false,
                fields: vec![],
            },
            inputs: vec![],
        },
        Completed::new(Value::Error(cause.into()), StaticType::Error).unwrap(),
    );
    let declaration = CellFormula {
        operation: Operation::Formula { unique: false },
        inputs: vec![CellInput::Cell(domain.clone()), CellInput::Cell(body)],
    };
    let error = evaluate(&mut evaluator, &declaration, &cells);
    let declaration = insert(&mut cells, declaration, error);
    let key = crate::storage::CellNameKey::object("demo", "broken");
    let optional = item.union(&types["Null"]).unwrap();
    let receiver = insert(
        &mut cells,
        CellFormula {
            operation: Operation::fixture("test-optional-domain".into(), Datum::Null),
            inputs: vec![],
        },
        Completed::new(
            Value::Set {
                plan: SetPlan::Static(optional.clone()),
                source: None,
            },
            StaticType::Set(optional),
        )
        .unwrap(),
    );
    for operation in ["member", "lookup-read"] {
        let (formula, scope_key, scope_cell) = file_selection(
            &mut cells,
            &receiver,
            Some("broken"),
            (operation == "lookup-read").then_some("interface"),
            vec![imported("demo")],
        );
        let bindings = BTreeMap::from([
            (key.clone(), vec![declaration.clone()]),
            (scope_key, vec![scope_cell]),
        ]);
        let selected = evaluator
            .select(
                &formula,
                |key| Ok(name_rows(key, &bindings)),
                |id: &CellId| Ok(cells[id].clone()),
            )
            .unwrap();
        assert!(selected
            .inputs
            .contains(&CellInput::Cell(declaration.clone())));
        let value = evaluate(&mut evaluator, &selected, &cells);
        if operation == "member" {
            assert!(matches!(value.value,Value::Error(message)if message==cause));
        } else {
            assert!(
                matches!(value.value,Value::Composition{members,..}if members==vec![("broken".into(),declaration.clone())])
            );
        }
    }
}
#[test]
fn saved_product_source_guards_and_error_repair_keep_the_original_formula() {
    use crate::semantic_plan::identity::{BaseIdentity, NominalDeclKey};
    let (types, item) = setup();
    let mut evaluator = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let a = domain(&mut cells, &item);
    let first = constant(&mut cells, &a, &item, &types["Number"], 3);
    let other = Type::Base(BaseIdentity::Declared(NominalDeclKey {
        namespace: "demo".into(),
        name: "Other".into(),
    }));
    let b = insert(
        &mut cells,
        CellFormula {
            operation: Operation::fixture("other-domain".into(), Datum::String("Other".into())),
            inputs: vec![],
        },
        Completed::new(
            Value::Set {
                plan: SetPlan::Static(other.clone()),
                source: Some(Source::Nominal {
                    domain: other.clone(),
                }),
            },
            StaticType::Set(other.clone()),
        )
        .unwrap(),
    );
    let unrelated = constant(&mut cells, &b, &other, &types["Number"], 5);
    let make = |right| CellFormula {
        operation: Operation::Product {
            named: false,
            fields: vec![
                Component {
                    name: None,
                    value: Syntax::Input(0),
                },
                Component {
                    name: None,
                    value: Syntax::Input(1),
                },
            ],
        },
        inputs: vec![CellInput::Cell(first.clone()), CellInput::Cell(right)],
    };
    let invalid = make(unrelated);
    let rejected = evaluate(&mut evaluator, &invalid, &cells);
    let Value::Error(cause) = &rejected.value else {
        panic!("{rejected:?}")
    };
    assert!(cause.contains("same source"));
    let bad = insert(&mut cells, invalid.clone(), rejected.clone());
    let dependent = CellFormula {
        operation: Operation::Product {
            named: false,
            fields: vec![
                Component {
                    name: None,
                    value: Syntax::Input(0),
                },
                Component {
                    name: None,
                    value: Syntax::Scalar(Datum::Integer(0)),
                },
            ],
        },
        inputs: vec![CellInput::Cell(bad)],
    };
    let inherited = evaluate(&mut evaluator, &dependent, &cells);
    assert_eq!(
        crate::storage::canonical_key(&inherited).unwrap(),
        crate::storage::canonical_key(&rejected).unwrap()
    );
    let good = constant(&mut cells, &a, &item, &types["Integer"], 7);
    let repaired = make(good);
    assert_eq!(invalid.operation, repaired.operation);
    assert_ne!(invalid.id().unwrap(), repaired.id().unwrap());
    let result = evaluate(&mut evaluator, &repaired, &cells);
    let StaticType::Metric(dtype) = &result.r#type else {
        panic!("{result:?}")
    };
    assert_eq!(
        crate::storage::canonical_key(&dtype.domain).unwrap(),
        crate::storage::canonical_key(&item).unwrap()
    );
    result.validate_inputs(&repaired).unwrap();
    let mut named = repaired.clone();
    let Operation::Product {
        named: is_named,
        fields,
        ..
    } = &mut named.operation
    else {
        panic!("product")
    };
    *is_named = true;
    for field in fields {
        field.name = Some("a".into());
    }
    assert!(
        matches!(evaluate(&mut evaluator,&named,&cells).value,Value::Error(cause) if cause.contains("duplicate"))
    );
}
#[test]
fn saved_product_preserves_exact_literals_and_ordered_shape() {
    let (types, _) = setup();
    let mut evaluator = Evaluator::new(&types).unwrap();
    let formula = CellFormula {
        operation: Operation::Product {
            named: true,
            fields: vec![
                Component {
                    name: Some("amount".into()),
                    value: Syntax::Scalar(Datum::Integer(0)),
                },
                Component {
                    name: Some("flag".into()),
                    value: Syntax::Scalar(Datum::Boolean(false)),
                },
                Component {
                    name: Some("note".into()),
                    value: Syntax::Scalar(Datum::String("".into())),
                },
            ],
        },
        inputs: vec![],
    };
    let result = evaluate(&mut evaluator, &formula, &Cells::new());
    let StaticType::Metric(dtype) = &result.r#type else {
        panic!("{result:?}")
    };
    let key = dtype.result.clone();
    let Some(crate::sets::Node::Product { fields, .. }) = key.logical_node() else {
        panic!("product")
    };
    assert_eq!(
        fields
            .iter()
            .map(|field| field.name.as_str())
            .collect::<Vec<_>>(),
        vec!["amount", "flag", "note"]
    );
    let Value::Metric(plan) = &result.value else {
        panic!("metric")
    };
    assert!(matches!(plan.source, Source::Unit));
    assert!(!plan.properties.nullable);
    result.validate_inputs(&formula).unwrap();
    let mut other = formula.clone();
    let Operation::Product { fields, .. } = &mut other.operation else {
        panic!("product")
    };
    let cell_operation::Argument::Scalar(scalar) = &mut fields[1].value else {
        panic!("scalar")
    };
    *scalar = cell_operation::Datum::Boolean(true);
    assert_ne!(formula.id().unwrap(), other.id().unwrap());
    assert_ne!(
        result.type_hash,
        evaluate(&mut evaluator, &other, &Cells::new()).type_hash
    );
}
#[test]
fn coalesce_null_fallback_retains_domain_and_distinct_formula_hashes() {
    use crate::semantic_plan::identity::{BaseIdentity, NominalDeclKey};
    let (types, dtype) = setup();
    let mut evaluator = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let domain = domain(&mut cells, &dtype);
    for (value, carrier) in [
        (json!(0), "Number"),
        (json!(false), "Bool"),
        (json!(""), "String"),
    ] {
        let null_expr = Expr::Node(Box::new(Expression {
            meta: Metadata::default(),
            kind: ExpressionKind::Null {},
        }));
        let null = insert(
            &mut cells,
            CellFormula {
                operation: Operation::fixture(
                    "test-null".into(),
                    Datum::from(json!({"carrier":carrier})),
                ),
                inputs: vec![CellInput::Cell(domain.clone())],
            },
            Completed::new(
                Value::Metric(MetricPlan {
                    shape: crate::model::MetricShape::Scalar,
                    source: Source::Input(domain.clone()),
                    expression: null_expr,
                    properties: Properties { nullable: true },
                    unique: false,
                }),
                StaticType::Metric(MetricType {
                    domain: dtype.clone(),
                    result: types["Null"].clone(),
                }),
            )
            .unwrap(),
        );
        let formula = CellFormula {
            operation: Operation::Call {
                method: Method::Coalesce,
                arguments: vec![Syntax::Scalar(Datum::from(json!(value)))],
            },
            inputs: vec![CellInput::Cell(null)],
        };
        let result = evaluate(&mut evaluator, &formula, &cells);
        let StaticType::Metric(t) = &result.r#type else {
            panic!("{result:?}")
        };
        assert_eq!(
            crate::storage::canonical_key(&t.domain).unwrap(),
            crate::storage::canonical_key(&dtype).unwrap()
        );
        let actual = t.result.clone();
        let expected = evaluator.builtins[carrier]
            .literal(&value.clone().into())
            .unwrap();
        assert!(actual.subtype(&expected).unwrap() && expected.subtype(&actual).unwrap());
        let Value::Metric(plan) = &result.value else {
            panic!("metric")
        };
        assert!(!plan.properties.nullable);
        let formula_id = formula.id().unwrap();
        let type_hash = result.type_hash.clone();
        let total = insert(&mut cells, formula.clone(), result);
        let compile = |table: &str| {
            let graph = sql_fixture::dimension(&cells, &total, "fallback", |_, _| {
                serde_json::from_value::<sql_fixture::Relation>(json!({
                    "id":0,"tag":"table","name":"items","table":table,"schema":[]
                }))
                .unwrap()
            })
            .unwrap();
            graph.sql
        };
        assert_ne!(compile("one.items"), compile("two.items"));
        assert_eq!(cells[&total].0.id().unwrap(), formula_id);
        assert_eq!(
            cells[&total].1.type_hash, type_hash,
            "physical binding cannot decide logical coalesce type"
        );
        for (receiver_type, is_null) in [
            (types["Null"].clone(), true),
            (
                Type::Base(BaseIdentity::Declared(NominalDeclKey {
                    namespace: "demo".into(),
                    name: "Outside".into(),
                })),
                false,
            ),
        ] {
            let receiver = insert(
                &mut cells,
                CellFormula {
                    operation: Operation::fixture(
                        "test-receiver".into(),
                        Datum::from(json!({"type":receiver_type})),
                    ),
                    inputs: vec![],
                },
                Completed::new(
                    Value::Set {
                        plan: SetPlan::Static(receiver_type.clone()),
                        source: Some(Source::Nominal {
                            domain: receiver_type.clone(),
                        }),
                    },
                    StaticType::Set(receiver_type.clone()),
                )
                .unwrap(),
            );
            let application = CellFormula {
                operation: Operation::Member(Member::default()),
                inputs: vec![CellInput::Cell(receiver), CellInput::Cell(total.clone())],
            };
            let applied = evaluate(&mut evaluator, &application, &cells);
            if !is_null {
                assert!(
                    matches!(applied.value,Value::Error(cause) if cause.contains("not applicable to receiver domain"))
                );
                continue;
            }
            let StaticType::Metric(t) = applied.r#type else {
                panic!("applied metric")
            };
            let actual = t.result.clone();
            let null = evaluator.builtins["Null"].clone();
            assert!(actual.subtype(&null).unwrap() && null.subtype(&actual).unwrap());
        }
        let different = CellFormula {
            operation: Operation::Call {
                method: Method::Coalesce,
                arguments: vec![Syntax::Scalar(Datum::from(json!(value))), Syntax::NULL],
            },
            ..formula
        };
        assert_ne!(
            different.id().unwrap(),
            formula_id,
            "ordered input/literals enter CellId even with the same inferred result"
        );
    }
}
#[test]
fn saved_conditionals_preserve_false_zero_empty_and_null_else_paths() {
    let (types, dtype) = setup();
    let mut evaluator = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let domain = domain(&mut cells, &dtype);
    for condition in [json!(true), json!(false), json!(null)] {
        for (value, carrier) in [
            (json!(0), "Number"),
            (json!(false), "Bool"),
            (json!(""), "String"),
        ] {
            let expression = Expr::Node(Box::new(if condition.is_null() {
                Expression {
                    meta: Metadata::default(),
                    kind: ExpressionKind::Null {},
                }
            } else {
                Expression {
                    meta: Metadata::default(),
                    kind: ExpressionKind::Literal {
                        value: condition.clone().into(),
                    },
                }
            }));
            let flag = insert(
                &mut cells,
                CellFormula {
                    operation: Operation::fixture(
                        "test-condition".into(),
                        Datum::from(condition.clone()),
                    ),
                    inputs: vec![CellInput::Cell(domain.clone())],
                },
                Completed::new(
                    Value::Metric(MetricPlan {
                        shape: crate::model::MetricShape::Scalar,
                        source: Source::Input(domain.clone()),
                        expression,
                        properties: Properties {
                            nullable: condition.is_null(),
                        },
                        unique: false,
                    }),
                    StaticType::Metric(MetricType {
                        domain: dtype.clone(),
                        result: types[if condition.is_null() { "Null" } else { "Bool" }].clone(),
                    }),
                )
                .unwrap(),
            );
            let expression = Expr::Node(Box::new(Expression {
                meta: Metadata::default(),
                kind: ExpressionKind::Literal {
                    value: value.clone().into(),
                },
            }));
            let data = insert(
                &mut cells,
                CellFormula {
                    operation: Operation::fixture("test-data".into(), Datum::from(value.clone())),
                    inputs: vec![CellInput::Cell(domain.clone())],
                },
                Completed::new(
                    Value::Metric(MetricPlan {
                        shape: crate::model::MetricShape::Scalar,
                        source: Source::Input(domain.clone()),
                        expression,
                        properties: Properties { nullable: false },
                        unique: false,
                    }),
                    StaticType::Metric(MetricType {
                        domain: dtype.clone(),
                        result: types[carrier].clone(),
                    }),
                )
                .unwrap(),
            );
            for formula in [
                CellFormula {
                    operation: Operation::Call {
                        method: Method::Choose,
                        arguments: vec![Syntax::Scalar(Datum::from(json!(value))), Syntax::NULL],
                    },
                    inputs: vec![CellInput::Cell(flag.clone())],
                },
                CellFormula {
                    operation: Operation::Call {
                        method: Method::Choose,
                        arguments: vec![Syntax::Input(1), Syntax::NULL],
                    },
                    inputs: vec![CellInput::Cell(flag), CellInput::Cell(data)],
                },
            ] {
                let result = evaluate(&mut evaluator, &formula, &cells);
                let StaticType::Metric(t) = &result.r#type else {
                    panic!("{result:?}")
                };
                assert_eq!(
                    crate::storage::canonical_key(&t.domain).unwrap(),
                    crate::storage::canonical_key(&dtype).unwrap()
                );
                let actual = t.result.clone();
                assert_eq!(
                    crate::membership::accepts(
                        &actual,
                        &Datum::from(value.clone()),
                        &evaluator.builtins
                    )
                    .unwrap(),
                    condition == json!(true)
                );
                let null = evaluator.builtins["Null"].clone();
                assert_eq!(!actual.disjoint(&null).unwrap(), condition != json!(true));
                let Value::Metric(_) = &result.value else {
                    panic!("metric")
                };
                let total = insert(&mut cells, formula, result);
                use crate::semantic_plan::identity::{BaseIdentity, NominalDeclKey};
                for (receiver_type, is_null) in [
                    (types["Null"].clone(), true),
                    (
                        Type::Base(BaseIdentity::Declared(NominalDeclKey {
                            namespace: "demo".into(),
                            name: "Outside".into(),
                        })),
                        false,
                    ),
                ] {
                    let receiver = insert(
                        &mut cells,
                        CellFormula {
                            operation: Operation::fixture(
                                "test-receiver".into(),
                                Datum::from(json!({"type":receiver_type})),
                            ),
                            inputs: vec![],
                        },
                        Completed::new(
                            Value::Set {
                                plan: SetPlan::Static(receiver_type.clone()),
                                source: Some(Source::Nominal {
                                    domain: receiver_type.clone(),
                                }),
                            },
                            StaticType::Set(receiver_type),
                        )
                        .unwrap(),
                    );
                    let application = CellFormula {
                        operation: Operation::Member(Member::default()),
                        inputs: vec![CellInput::Cell(receiver), CellInput::Cell(total.clone())],
                    };
                    let applied = evaluate(&mut evaluator, &application, &cells);
                    if !is_null {
                        assert!(
                            matches!(applied.value,Value::Error(cause) if cause.contains("not applicable to receiver domain"))
                        );
                        continue;
                    }
                    let StaticType::Metric(t) = applied.r#type else {
                        panic!("application")
                    };
                    let actual = t.result.clone();
                    assert!(actual.subtype(&null).unwrap() && null.subtype(&actual).unwrap());
                }
            }
        }
    }
}
#[test]
fn saved_coalesce_uses_ordered_inference_with_local_inputs() {
    let (types, dtype) = setup();
    let mut evaluator = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let domain = domain(&mut cells, &dtype);
    let a = constant(&mut cells, &domain, &dtype, &types["Integer"], 0);
    let formula = CellFormula {
        operation: Operation::Call {
            method: Method::Coalesce,
            arguments: vec![Syntax::Scalar(Datum::Integer(9))],
        },
        inputs: vec![CellInput::Cell(a)],
    };
    let result = evaluate(&mut evaluator, &formula, &cells);
    let StaticType::Metric(t) = &result.r#type else {
        panic!("metric type")
    };
    let actual = t.result.clone();
    let null = evaluator.builtins["Null"].clone();
    assert!(actual.disjoint(&null).unwrap());
    assert!(crate::membership::accepts(&actual, &Datum::Integer(0), &evaluator.builtins).unwrap());
    assert!(!crate::membership::accepts(&actual, &Datum::Integer(9), &evaluator.builtins).unwrap());
    let wrong = CellFormula {
        operation: Operation::Call {
            method: Method::Coalesce,
            arguments: vec![Syntax::Scalar(Datum::String("bad".into()))],
        },
        ..formula.clone()
    };
    let failed = evaluate(&mut evaluator, &wrong, &cells);
    assert!(matches!(failed.value, Value::Error(_)));
    assert!(matches!(
        wrong.operation,
        Operation::Call {
            method: Method::Coalesce,
            ..
        }
    ));
    let primary = insert(&mut cells, wrong, failed.clone());
    let dependent = CellFormula {
        operation: Operation::Call {
            method: Method::Coalesce,
            arguments: vec![Syntax::Scalar(Datum::Integer(1))],
        },
        inputs: vec![CellInput::Cell(primary)],
    };
    assert_eq!(
        format!("{:?}", evaluate(&mut evaluator, &dependent, &cells).value),
        format!("{:?}", failed.value)
    );
    let Value::Metric(plan) = result.value else {
        panic!("metric plan")
    };
    let Expr::Node(n) = plan.expression else {
        panic!("owned plan")
    };
    assert!(
        matches!(*n,Expression { kind: ExpressionKind::Coalesce {arguments,..}, .. } if arguments.len()==2)
    );
}
#[test]
fn saved_chain_recomputes_values_with_stable_types_and_direct_input_leaves() {
    let (types, dtype) = setup();
    let mut evaluator = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let domain = domain(&mut cells, &dtype);
    let a = constant(&mut cells, &domain, &dtype, &types["Integer"], 1);
    let b = constant(&mut cells, &domain, &dtype, &types["Integer"], 2);
    let e = constant(&mut cells, &domain, &dtype, &types["Integer"], 4);
    let formula_c = add(&a, &b);
    let result_c = evaluate(&mut evaluator, &formula_c, &cells);
    assert!(matches!(result_c.value, Value::Metric(_)));
    let c = insert(&mut cells, formula_c, result_c.clone());
    let formula_d = add(&c, &e);
    let result_d = evaluate(&mut evaluator, &formula_d, &cells);
    result_d.validate_inputs(&formula_d).unwrap();
    let Value::Metric(plan) = result_d.value else {
        panic!("successful source-compatible descendant")
    };
    assert!(matches!(plan.source,Source::Input(id) if id==c));
    let Expr::Node(expression) = plan.expression else {
        panic!("owned binary expression")
    };
    let Expression {
        kind: ExpressionKind::Binary { left, right, .. },
        ..
    } = *expression
    else {
        panic!("binary expression")
    };
    assert!(matches!(left,Expr::Input(id) if id==c));
    assert!(matches!(right,Expr::Input(id) if id==e));
    let changed_a = constant(&mut cells, &domain, &dtype, &types["Integer"], 3);
    let changed_formula = add(&changed_a, &b);
    let changed = evaluate(&mut evaluator, &changed_formula, &cells);
    assert_ne!(changed_formula.id().unwrap(), c);
    assert_eq!(changed.type_hash, result_c.type_hash);
}
#[test]
fn literal_operands_are_owned_nodes_without_synthetic_cell_edges() {
    let (types, dtype) = setup();
    let mut evaluator = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let domain = domain(&mut cells, &dtype);
    let a = constant(&mut cells, &domain, &dtype, &types["Integer"], 2);
    let formula = CellFormula {
        operation: Operation::Binary {
            operator: crate::formula::Operator::Add,
            operands: [None, Some(Datum::Integer(1))],
        },
        inputs: vec![CellInput::Cell(a.clone())],
    };
    let result = evaluate(&mut evaluator, &formula, &cells);
    result.validate_inputs(&formula).unwrap();
    let Value::Metric(plan) = result.value else {
        panic!("metric")
    };
    let Expr::Node(node) = plan.expression else {
        panic!("binary")
    };
    let Expression {
        kind: ExpressionKind::Binary { right, .. },
        ..
    } = *node
    else {
        panic!("binary")
    };
    let Expr::Node(node) = right else {
        panic!("literal stays owned")
    };
    assert!(
        matches!(*node,Expression { kind: ExpressionKind::Literal {value,..}, .. } if value==1.into())
    );
}
#[test]
fn unsupported_and_internal_failures_never_become_completed_model_errors() {
    let (types, _) = setup();
    let mut evaluator = Evaluator::new(&types).unwrap();
    let formula = CellFormula {
        operation: Operation::fixture("not-ported".into(), Datum::Null),
        inputs: vec![],
    };
    assert!(matches!(
        evaluator.evaluate(&formula, |_: &CellId| panic!(
            "unsupported must fail before reading"
        )),
        Err(crate::CoreError::Internal(_))
    ));
    let formula = CellFormula {
        operation: Operation::Formula { unique: false },
        inputs: vec![CellInput::Cell(CellId::fixture("missing"))],
    };
    assert!(
        matches!(evaluator.evaluate(&formula, |_: &CellId|Err(crate::CoreError::Internal("broken store".into()))),Err(crate::CoreError::Internal(cause)) if cause=="broken store")
    );
}

#[test]
fn saved_dependents_keep_the_original_error_without_calling_semantics_again() {
    let (types, dtype) = setup();
    let mut evaluator = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let domain = domain(&mut cells, &dtype);
    let b = constant(&mut cells, &domain, &dtype, &types["Integer"], 2);
    let cause = "no applicable metric named missing";
    let broken = insert(
        &mut cells,
        CellFormula {
            operation: Operation::Member(Member {
                name: Some("missing".into()),
                ..Default::default()
            }),
            inputs: vec![
                CellInput::Cell(domain),
                CellInput::Name(crate::storage::CellNameKey::object("demo", "missing")),
            ],
        },
        Completed::new(Value::Error(cause.into()), StaticType::Error).unwrap(),
    );
    let formula = add(&broken, &b);
    let result = evaluator
        .evaluate(&formula, |id: &CellId| Ok(cells[id].clone()))
        .unwrap();
    assert!(matches!(result.value,Value::Error(message) if message==cause));
    assert!(matches!(
        formula.operation,
        Operation::Binary {
            operands: [None, None],
            ..
        }
    ));
}
#[test]
fn a_checked_name_miss_repairs_the_saved_member_without_lua_and_losers_can_become_ambiguous() {
    use crate::storage::CellNameKey;
    let (types, dtype) = setup();
    let mut cells = Cells::new();
    let domain = domain(&mut cells, &dtype);
    let a = constant(&mut cells, &domain, &dtype, &types["Integer"], 2);
    let b = constant(&mut cells, &domain, &dtype, &types["Integer"], 3);
    let key_a = CellNameKey::object("provider", "a");
    let key_b = CellNameKey::object("other", "a");
    let (formula, scope_key, scope_cell) = file_selection(
        &mut cells,
        &domain,
        Some("a"),
        None,
        vec![imported("provider"), imported("other")],
    );
    let mut bindings = BTreeMap::from([(scope_key, vec![scope_cell])]);
    let mut evaluator = Evaluator::new(&types).unwrap();
    let missing = evaluator
        .evaluate(&formula, |id: &CellId| Ok(cells[id].clone()))
        .unwrap();
    assert!(matches!(missing.value,Value::Error(cause) if cause=="no metric a"));
    bindings.insert(key_a.clone(), vec![a.clone()]);
    let selected = evaluator
        .select(
            &formula,
            |key| Ok(name_rows(key, &bindings)),
            |id: &CellId| Ok(cells[id].clone()),
        )
        .unwrap();
    assert_eq!(selected.inputs[1], CellInput::Cell(a.clone()));
    assert_ne!(selected.id().unwrap(), formula.id().unwrap());
    let repaired = evaluator
        .evaluate(&selected, |id: &CellId| Ok(cells[id].clone()))
        .unwrap();
    assert!(matches!(repaired.value, Value::Metric(_)));
    repaired.validate_inputs(&selected).unwrap();
    bindings.insert(key_b.clone(), vec![b.clone()]);
    let ambiguous = evaluator
        .select(
            &selected,
            |key| Ok(name_rows(key, &bindings)),
            |id: &CellId| Ok(cells[id].clone()),
        )
        .unwrap();
    let Some(SelectionCondition::RejectedNameConflict { conflicts }) = ambiguous.operation.condition() else {
        panic!("missing conflict on selected formula");
    };
    assert_eq!(conflicts.len(), 1);
    assert_eq!(conflicts[0].name, "a");
    assert_eq!(conflicts[0].bindings.len(), 2);
    assert!(conflicts[0].bindings.contains(&key_a));
    assert!(conflicts[0].bindings.contains(&key_b));
    let failed = evaluator
        .evaluate(&ambiguous, |id: &CellId| Ok(cells[id].clone()))
        .unwrap();
    assert!(matches!(failed.value,Value::Error(cause) if cause=="ambiguous metric a"));
    // The selected old immutable result did not consult current bindings.
    assert!(matches!(repaired.value, Value::Metric(_)));
}

#[test]
fn direct_input_saved_chain_compiles_like_the_flat_owned_plan_with_local_inputs() {
    let (types, dtype) = setup();
    let mut evaluator = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let domain = domain(&mut cells, &dtype);
    let field = |cells: &mut Cells, name: &str| {
        let expression = Expr::Node(Box::new(Expression {
            meta: Metadata::default(),
            kind: ExpressionKind::Field {
                plan: Source::Input(domain.clone()),
                name: name.into(),
            },
        }));
        insert(
            cells,
            CellFormula {
                operation: Operation::SourceField {
                    key: crate::semantic_plan::identity::MetricDeclKey {
                        namespace: "demo".into(),
                        name: name.into(),
                        domain,
                    },
                    fixture_identity: false,
                    unique: false,
                },
                inputs: vec![CellInput::Cell(domain.clone())],
            },
            Completed::new(
                Value::Metric(MetricPlan {
                    shape: crate::model::MetricShape::Scalar,
                    source: Source::Input(domain.clone()),
                    expression,
                    properties: Properties { nullable: false },
                    unique: false,
                }),
                StaticType::Metric(MetricType {
                    domain: dtype.clone(),
                    result: types["Integer"].clone(),
                }),
            )
            .unwrap(),
        )
    };
    let a = field(&mut cells, "a");
    let b = field(&mut cells, "b");
    let e = field(&mut cells, "e");
    let formula_c = add(&a, &b);
    let result_c = evaluate(&mut evaluator, &formula_c, &cells);
    let c = insert(&mut cells, formula_c, result_c);
    let formula_d = add(&c, &e);
    let result_d = evaluate(&mut evaluator, &formula_d, &cells);
    let d = insert(&mut cells, formula_d.clone(), result_d.clone());
    let mut flat = result_d.clone();
    let Value::Metric(plan) = &mut flat.value else {
        panic!("metric")
    };
    let expression = Expr::Node(Box::new(Expression {
        meta: Metadata::default(),
        kind: ExpressionKind::Binary {
            operator: Operator::Add,
            left: Expr::Node(Box::new(Expression {
                meta: Metadata::default(),
                kind: ExpressionKind::Binary {
                    operator: Operator::Add,
                    left: Expr::Input(a.clone()),
                    right: Expr::Input(b.clone()),
                },
            })),
            right: Expr::Input(e.clone()),
        },
    }));
    plan.expression = expression;
    plan.source = Source::Input(a.clone());
    let flat = insert(
        &mut cells,
        CellFormula {
            operation: Operation::fixture("owned-flat".into(), Datum::Null),
            inputs: vec![CellInput::Cell(a), CellInput::Cell(b), CellInput::Cell(e)],
        },
        flat,
    );
    let compile = |id: &CellId, table: &str| {
        let graph=sql_fixture::dimension(&cells, id, "total",|_,_|serde_json::from_value::<sql_fixture::Relation>(json!({
                "id":0,"tag":"table","name":"items","table":table,"identity":"id","schema":[
                    {"name":"a","kind":"number","physical":"a"},{"name":"b","kind":"number","physical":"b"},{"name":"e","kind":"number","physical":"e"}
                ]})).unwrap()).unwrap();
        assert_eq!(
            // The physical table is qualified by its database; relation
            // aliases and CTEs may share its name.
            graph.sql.matches(".\"items\"").count(),
            1,
            "one read of the table: {}",
            graph.sql
        );
        graph.sql
    };
    assert_eq!(compile(&d, "one.items"), compile(&flat, "one.items"));
    assert_ne!(compile(&d, "one.items"), compile(&d, "two.items"));
    assert_eq!(cells[&d].0, formula_d);
    assert_eq!(cells[&d].1.type_hash, result_d.type_hash);
    assert_eq!(
        formula_d.inputs,
        vec![CellInput::Cell(c), formula_d.inputs[1].clone()]
    );
    cells[&d].1.validate_inputs(&formula_d).unwrap();
}

#[test]
fn lookup_checks_domains_and_unselected_body_edits_keep_identity() {
    use crate::semantic_plan::identity::{BaseIdentity, NominalDeclKey};
    let (types, broad_type) = setup();
    let mut cells = Cells::new();
    let narrow_type = Type::subset(
        NominalDeclKey {
            namespace: "demo".into(),
            name: "Narrow".into(),
        },
        broad_type.clone(),
    );
    let other_type = Type::Base(BaseIdentity::Declared(NominalDeclKey {
        namespace: "demo".into(),
        name: "Other".into(),
    }));
    let put_domain = |cells: &mut Cells, dtype: &Type, label: &str| {
        insert(
            cells,
            CellFormula {
                operation: Operation::Dimension {
                    declaration: crate::semantic_plan::identity::NominalDeclKey {
                        namespace: "demo".into(),
                        name: label.into(),
                    },
                },
                inputs: vec![],
            },
            Completed::new(
                Value::Set {
                    plan: SetPlan::Static(dtype.clone()),
                    source: Some(Source::Nominal {
                        domain: dtype.clone(),
                    }),
                },
                StaticType::Set(dtype.clone()),
            )
            .unwrap(),
        )
    };
    let broad_domain = put_domain(&mut cells, &broad_type, "Broad");
    let narrow_domain = put_domain(&mut cells, &narrow_type, "Narrow");
    let other_domain = put_domain(&mut cells, &other_type, "Other");
    let broad = constant(&mut cells, &broad_domain, &broad_type, &types["Integer"], 1);
    let narrow = constant(
        &mut cells,
        &narrow_domain,
        &narrow_type,
        &types["Integer"],
        2,
    );
    let other1 = constant(&mut cells, &other_domain, &other_type, &types["Integer"], 1);
    let other2 = constant(&mut cells, &other_domain, &other_type, &types["Integer"], 2);
    let broad_key = crate::storage::CellNameKey::object("arbitrary", "broad");
    let later_key = crate::storage::CellNameKey::object("arbitrary", "later");
    let mut import = imported("arbitrary");
    import.views.push(crate::scope::View {
        rename: [
            ("broad".into(), "choice".into()),
            ("later".into(), "choice".into()),
        ]
        .into(),
        ..Default::default()
    });
    let (formula, scope_key, scope_cell) = file_selection(
        &mut cells,
        &narrow_domain,
        Some("choice"),
        Some("resolve"),
        vec![import],
    );
    let mut bindings = BTreeMap::from([
        (broad_key.clone(), vec![broad.clone()]),
        (later_key.clone(), vec![]),
        (scope_key.clone(), vec![scope_cell.clone()]),
    ]);
    let mut evaluator = Evaluator::new(&types).unwrap();
    let select =
        |evaluator: &mut Evaluator, formula: &CellFormula, bindings: &BTreeMap<_, Vec<CellId>>| {
            evaluator
                .select(
                    formula,
                    |key| Ok(name_rows(key, bindings)),
                    |id: &CellId| Ok(cells[id].clone()),
                )
                .unwrap()
        };
    let first = select(&mut evaluator, &formula, &bindings);
    assert_eq!(
        first
            .inputs
            .iter()
            .filter(|input| matches!(input, CellInput::Cell(_)))
            .count(),
        3
    );
    for selected in [&narrow_domain, &broad, &scope_cell] {
        assert!(
            first.inputs.contains(&CellInput::Cell(selected.clone())),
            "receiver, selected broad metric and scope must all remain inputs"
        );
    }
    let family = crate::storage::CellNameKey::MetricFamily {
        namespace: later_key.member().unwrap().0.clone(),
        name: later_key.member().unwrap().1.into(),
    };
    assert!(
        first.inputs.contains(&CellInput::Name(family.clone())),
        "the missing alternative's family remains a checked Name dependency"
    );
    bindings.insert(later_key.clone(), vec![other1.clone()]);
    let conflict = select(&mut evaluator, &first, &bindings);
    assert_eq!(
        first.id().unwrap(),
        conflict.id().unwrap(),
        "a disjoint candidate does not change the selected input"
    );
    assert!(matches!(
        evaluate(&mut evaluator, &conflict, &cells).value,
        Value::Composition { .. }
    ));
    bindings.insert(later_key.clone(), vec![other2.clone()]);
    let changed = select(&mut evaluator, &conflict, &bindings);
    assert_eq!(
        conflict.id().unwrap(),
        changed.id().unwrap(),
        "unselected bodies are not selected inputs"
    );
    bindings.insert(later_key.clone(), vec![narrow.clone()]);
    let nested = select(&mut evaluator, &changed, &bindings);
    assert_ne!(
        first.id().unwrap(),
        nested.id().unwrap(),
        "the fully covering narrower declaration wins"
    );
    assert!(nested.inputs.contains(&CellInput::Cell(narrow.clone())));
    bindings.insert(later_key.clone(), vec![]);
    assert_eq!(
        first.id().unwrap(),
        select(&mut evaluator, &nested, &bindings).id().unwrap()
    );
    // Exercise the real reverse index too: unchanged selection must leave
    // every checked Name user alive for a later applicable retarget.
    let db = crate::storage::Store::memory().unwrap();
    fn save(db: &crate::storage::Store, cells: &Cells, id: &CellId) {
        if db.formula(id).unwrap().is_some() {
            return;
        }
        for input in &cells[id].0.inputs {
            if let CellInput::Cell(input) = input {
                save(db, cells, input);
            }
        }
        assert_eq!(db.cell_put(&cells[id].0).unwrap(), *id);
        db.cell_complete(id, &cells[id].1).unwrap();
    }
    for id in cells.keys() {
        save(&db, &cells, id);
    }
    db.cell_put_name(
        &scope_key,
        &crate::storage::CellName {
            source: None,
            cell: scope_cell,
            metadata: crate::storage::NameMetadata::fixture("fixture", None, None),
        },
    )
    .unwrap();
    db.cell_put_name(
        &broad_key,
        &crate::storage::CellName {
            source: None,
            cell: broad,
            metadata: crate::storage::NameMetadata::fixture("fixture", None, None),
        },
    )
    .unwrap();
    let read = db.cell_put(&first).unwrap();
    let value = evaluate(&mut evaluator, &first, &cells);
    db.cell_complete(&read, &value).unwrap();
    db.cell_bind(
        "fixture",
        "lookup",
        &crate::storage::CellName {
            source: None,
            cell: read,
            metadata: crate::storage::NameMetadata::fixture("fixture", None, None),
        },
    )
    .unwrap();
    let wave = |evaluator: &mut Evaluator| {
        db.cell_substitute(
            BTreeMap::new(),
            &std::collections::BTreeSet::from([later_key.clone()]),
            |formula, _| Ok(formula.clone()),
            |formula, _| {
                let formula =
                    evaluator.select(&formula, |key| db.cell_selector_bindings(key), db.fetch())?;
                let value = evaluator.evaluate(&formula, db.fetch())?;
                db.save_cell(formula, value)
            },
        )
        .unwrap()
    };
    db.cell_put_name(
        &later_key,
        &crate::storage::CellName {
            source: None,
            cell: other1.clone(),
            metadata: crate::storage::NameMetadata::fixture("fixture", None, None),
        },
    )
    .unwrap();
    let changed = wave(&mut evaluator);
    assert!(
        changed.replacements.is_empty(),
        "an unchanged selection does not create a replacement"
    );

    assert!(db
        .name_users(&family)
        .unwrap()
        .contains(&crate::storage::CellUser::Cell(conflict.id().unwrap())));
    assert!(db
        .cell_retarget_candidate(&later_key, "fixture", &other1, &other2)
        .unwrap());
    assert!(wave(&mut evaluator).replacements.is_empty());
    db.cell_delete_name(&later_key).unwrap();
    let repaired = wave(&mut evaluator);
    assert!(
        repaired.replacements.is_empty(),
        "removing an inapplicable candidate leaves the original selection alive"
    );
}

#[test]
fn universal_literal_formulas_are_source_free_and_nominal_formulas_retain_their_population() {
    let (types, item) = setup();
    let mut evaluator = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();

    let any = Type::any();
    let mut set = |dtype: Type, _tag: &str| {
        insert(
            &mut cells,
            CellFormula {
                operation: Operation::Set(cell_operation::SetRecipe::Structural(dtype.clone())),
                inputs: vec![],
            },
            Completed::new(
                Value::Set {
                    plan: SetPlan::Static(dtype.clone()),
                    source: None,
                },
                StaticType::Set(dtype),
            )
            .unwrap(),
        )
    };
    let any_cell = set(any.clone(), "any");
    let null_type = set(types["Null"].clone(), "null");
    let literal = CellFormula {
        operation: Operation::Literal(Datum::Null),
        inputs: vec![CellInput::Cell(null_type)],
    };
    let value = evaluate(&mut evaluator, &literal, &cells);
    let literal = insert(&mut cells, literal, value);
    let formula = CellFormula {
        operation: Operation::Formula { unique: false },
        inputs: vec![CellInput::Cell(any_cell), CellInput::Cell(literal)],
    };
    let result = evaluate(&mut evaluator, &formula, &cells);
    let StaticType::Metric(dtype) = &result.r#type else {
        panic!("{result:?}")
    };
    assert_eq!(dtype.domain.hash().unwrap(), any.hash().unwrap());
    assert_eq!(dtype.result.hash().unwrap(), types["Null"].hash().unwrap());
    assert!(matches!(&result.value,Value::Metric(plan) if matches!(plan.source,Source::Unit)));
    let constant = insert(&mut cells, formula.clone(), result);
    let graph = sql_fixture::dimension(&cells, &constant, "missing", |_, _| {
        panic!("null constant must not need a physical source")
    })
    .unwrap();
    // Every relation it reads is one of its CTEs: no physical source.
    let ctes = graph
        .sql
        .lines()
        .filter_map(|line| line.strip_suffix(" AS (").map(str::to_owned))
        .collect::<Vec<_>>();
    assert!(
        graph
            .sql
            .lines()
            .filter_map(|line| line.trim_start().strip_prefix("FROM "))
            .all(|from| ctes.iter().any(|cte| from.starts_with(cte.as_str()))),
        "{}",
        graph.sql
    );
    let domain = domain(&mut cells, &item);
    for (value, carrier) in [
        (json!(false), "Bool"),
        (json!(0), "Integer"),
        (json!(""), "String"),
        (Json::Null, "Null"),
    ] {
        let dtype = types[carrier].clone();
        let type_cell = insert(
            &mut cells,
            CellFormula {
                operation: Operation::fixture("test-type".into(), Datum::from(json!(carrier))),
                inputs: vec![],
            },
            Completed::new(
                Value::Set {
                    plan: SetPlan::Static(dtype.clone()),
                    source: None,
                },
                StaticType::Set(dtype),
            )
            .unwrap(),
        );
        let literal = CellFormula {
            operation: Operation::Literal(Datum::from(value)),
            inputs: vec![CellInput::Cell(type_cell)],
        };
        let result = evaluate(&mut evaluator, &literal, &cells);
        let literal = insert(&mut cells, literal, result);
        for (formal, source_free) in [
            (&formula.inputs[0], true),
            (&CellInput::Cell(domain.clone()), false),
        ] {
            let formula = CellFormula {
                operation: Operation::Formula { unique: false },
                inputs: vec![formal.clone(), CellInput::Cell(literal.clone())],
            };
            let result = evaluate(&mut evaluator, &formula, &cells);
            let Value::Metric(plan) = result.value else {
                panic!("literal formula")
            };
            assert_eq!(
                matches!(plan.source, Source::Unit),
                source_free,
                "{carrier}"
            );
            if !source_free {
                assert!(matches!(plan.source,Source::Input(ref id) if id==&domain));
            }
        }
    }
    let applied = CellFormula {
        operation: Operation::Member(Member::default()),
        inputs: vec![CellInput::Cell(domain), CellInput::Cell(constant)],
    };
    let result = evaluate(&mut evaluator, &applied, &cells);
    assert!(matches!(result.value, Value::Metric(_)), "{result:?}");
    let StaticType::Metric(dtype) = result.r#type else {
        panic!("metric")
    };
    assert_eq!(dtype.result.hash().unwrap(), types["Null"].hash().unwrap());
}

#[test]
fn saved_basic_operations_share_types_plans_and_primary_errors_with_local_inputs() {
    let (types, dtype) = setup();
    let mut evaluator = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let domain = domain(&mut cells, &dtype);
    let a = constant(&mut cells, &domain, &dtype, &types["Integer"], 0);
    let formula = |operation| CellFormula {
        operation,
        inputs: vec![CellInput::Cell(a.clone())],
    };
    for (formula, expected, tag, nullable) in [
        (
            formula(Operation::Unary(Operator::Subtract)),
            "Integer",
            "unary",
            false,
        ),
        (
            formula(cell_operation::Operation::Call {
                method: cell_operation::Method::Floor,
                arguments: vec![],
            }),
            "Integer",
            "call",
            false,
        ),
        (
            formula(cell_operation::Operation::Call {
                method: cell_operation::Method::Round,
                arguments: vec![],
            }),
            "Integer",
            "call",
            false,
        ),
        (
            formula(cell_operation::Operation::Call {
                method: cell_operation::Method::Round,
                arguments: vec![cell_operation::Argument::Scalar(
                    cell_operation::Datum::Integer(2),
                )],
            }),
            "Number",
            "call",
            false,
        ),
        (
            formula(cell_operation::Operation::Call {
                method: cell_operation::Method::Round,
                arguments: vec![cell_operation::Argument::NULL],
            }),
            "Null",
            "null",
            true,
        ),
        (
            formula(cell_operation::Operation::Call {
                method: cell_operation::Method::Is,
                arguments: vec![],
            }),
            "Bool",
            "null_check",
            false,
        ),
    ] {
        let result = evaluate(&mut evaluator, &formula, &cells);
        result.validate_inputs(&formula).unwrap();
        let StaticType::Metric(dtype) = &result.r#type else {
            panic!("{result:?}")
        };
        let actual = dtype.result.clone();
        let mut wanted = types[expected].clone();
        if nullable {
            wanted = wanted
                .union(evaluator.builtins.get("Null").unwrap())
                .unwrap();
        }
        assert!(
            actual.subtype(&wanted).unwrap() && wanted.subtype(&actual).unwrap(),
            "{actual:?} != {wanted:?}"
        );
        let Value::Metric(plan) = &result.value else {
            panic!("metric")
        };
        assert_eq!(plan.properties.nullable, nullable);
        let Expr::Node(node) = &plan.expression else {
            panic!("owned expression")
        };
        assert_eq!(
            match node.as_ref() {
                Expression {
                    kind: ExpressionKind::Unary { .. },
                    ..
                } => "unary",
                Expression {
                    kind: ExpressionKind::Compare { .. },
                    ..
                } => "compare",
                Expression {
                    kind: ExpressionKind::NullCheck { .. },
                    ..
                } => "null_check",
                Expression {
                    kind: ExpressionKind::Call { .. },
                    ..
                } => "call",
                Expression {
                    kind: ExpressionKind::Null {},
                    ..
                } => "null",
                _ => "other",
            },
            tag
        );
        let repeated = evaluate(&mut evaluator, &formula, &cells);
        assert_eq!(result.type_hash, repeated.type_hash);
    }
    for (method, hint) in [("eq", "x:is()"), ("ne", "x:is_not()")] {
        let formula = formula(cell_operation::Operation::Call {
            method: cell_operation::Method::from_name(method).unwrap(),
            arguments: vec![cell_operation::Argument::NULL],
        });
        let result = evaluate(&mut evaluator, &formula, &cells);
        assert!(matches!(result.value,Value::Error(cause) if cause.contains(hint)));
    }
    for (value, returns) in [
        (json!(false), "Bool"),
        (json!(0), "Integer"),
        (json!(""), "String"),
        (json!(null), "Null"),
    ] {
        let expression = Expr::Node(Box::new(Expression {
            meta: Metadata::default(),
            kind: ExpressionKind::Literal {
                value: value.clone().into(),
            },
        }));
        let cell = insert(
            &mut cells,
            CellFormula {
                operation: Operation::fixture("test-value".into(), Datum::from(value.clone())),
                inputs: vec![CellInput::Cell(domain.clone())],
            },
            Completed::new(
                Value::Metric(MetricPlan {
                    shape: crate::model::MetricShape::Scalar,
                    source: Source::Input(domain.clone()),
                    expression: expression.clone(),
                    properties: Properties {
                        nullable: value.is_null(),
                    },
                    unique: false,
                }),
                StaticType::Metric(MetricType {
                    domain: dtype.clone(),
                    result: types[returns].clone(),
                }),
            )
            .unwrap(),
        );
        let check = CellFormula {
            operation: Operation::Call {
                method: Method::Is,
                arguments: vec![],
            },
            inputs: vec![CellInput::Cell(cell.clone())],
        };
        let result = evaluate(&mut evaluator, &check, &cells);
        let Value::Metric(plan) = result.value else {
            panic!("null check")
        };
        assert!(!plan.properties.nullable);
        assert!(
            matches!(plan.expression,Expr::Node(node) if matches!(node.as_ref(),Expression { kind: ExpressionKind::NullCheck {value:Expr::Input(id),..}, .. } if id==&cell))
        );
        let unary = CellFormula {
            operation: Operation::Call {
                method: Method::Not,
                arguments: vec![],
            },
            inputs: vec![CellInput::Cell(cell)],
        };
        if returns == "Bool" {
            assert!(matches!(
                evaluate(&mut evaluator, &unary, &cells).value,
                Value::Metric(_)
            ));
        }
    }
}

#[test]
fn exact_null_strict_operands_produce_only_a_null_expression_at_the_same_grain() {
    let (types, item) = setup();
    let mut evaluator = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let rows = domain(&mut cells, &item);
    let n = application::field(&mut cells, &rows, &item, &types["Null"], "n", false, true);
    let a = constant(&mut cells, &rows, &item, &types["Integer"], 2);
    let mut formulas = Vec::new();
    for operator in [
        Operator::Add,
        Operator::Subtract,
        Operator::Multiply,
        Operator::Divide,
        Operator::Modulo,
        Operator::Concat,
    ] {
        for (left, right) in [(n, a), (a, n)] {
            formulas.push(CellFormula {
                operation: Operation::Binary {
                    operator,
                    operands: [None, None],
                },
                inputs: vec![CellInput::Cell(left), CellInput::Cell(right)],
            });
        }
        for operands in [[None, Some(1.into())], [Some(1.into()), None]] {
            formulas.push(CellFormula {
                operation: Operation::Binary { operator, operands },
                inputs: vec![CellInput::Cell(n)],
            });
        }
    }
    for (method, arguments) in [
        (Method::Eq, vec![Syntax::Scalar(1.into())]),
        (Method::Gt, vec![Syntax::Scalar(1.into())]),
        (Method::Lower, vec![]),
        (Method::Floor, vec![]),
        (Method::ToString, vec![]),
        (Method::ToNumber, vec![]),
        (Method::Not, vec![]),
        (Method::ToTimezone, vec![Syntax::Scalar("UTC".into())]),
    ] {
        formulas.push(CellFormula {
            operation: Operation::Call { method, arguments },
            inputs: vec![CellInput::Cell(n)],
        });
    }
    formulas.push(CellFormula {
        operation: Operation::Unary(Operator::Subtract),
        inputs: vec![CellInput::Cell(n)],
    });
    for formula in formulas {
        let value = evaluate(&mut evaluator, &formula, &cells);
        value.validate_inputs(&formula).unwrap();
        let StaticType::Metric(dtype) = value.r#type else {
            panic!("{value:?}")
        };
        assert_eq!(dtype.domain, item);
        assert_eq!(dtype.result, types["Null"]);
        let Value::Metric(plan) = value.value else {
            panic!("metric")
        };
        assert!(plan.properties.nullable);
        assert!(
            matches!(plan.expression,Expr::Node(node) if matches!(node.kind,ExpressionKind::Null {}))
        );
    }
}

#[test]
fn name_cycle_visits_follow_new_alias_edges() {
    use crate::interrupt::{WorkCounters, WorkKind};
    use crate::storage::{CellName, CellNameKey, NameMetadata};
    let (types, item) = setup();
    let mut cells = Cells::new();
    let cell = domain(&mut cells, &item);
    let db = &crate::context::current().store;
    db.cell_put(&cells[&cell].0).unwrap();
    db.cell_complete(&cell, &cells[&cell].1).unwrap();
    let evaluator = || {
        Evaluator::new(&types).unwrap().with_name_index(
            |key, roots| crate::context::with(|c| c.store.nominal_selection_bindings(key, roots)),
            |key| crate::context::with(|c| c.store.metric_validation_bindings(key)),
        )
    };
    let publish = |key: &CellNameKey, source| {
        db.cell_put_name(key, &CellName {
            cell,
            source,
            metadata: NameMetadata::fixture("fixture", None, None),
        }).unwrap();
    };
    let check = |eval: &mut Evaluator, key: &CellNameKey| {
        eval.name_cycle_condition(
            &[(key.clone(), cell)],
            &mut |key| db.cell_selector_bindings(key),
            &mut db.fetch(),
        ).unwrap()
    };
    let mut warm = evaluator();
    let key = |n: usize| CellNameKey::object("demo", format!("alias_{n}"));
    let counters = WorkCounters::default();
    let guard = counters.enter();
    publish(&key(0), None);
    assert_eq!(check(&mut warm, &key(0)), None);
    let initial = counters.count(WorkKind::NameCycleVisits);
    let mut visits = Vec::new();
    for n in 1..=64 {
        publish(&key(n), Some(key(n - 1)));
        assert_eq!(check(&mut warm, &key(n)), None);
        if matches!(n, 8 | 16 | 32 | 64) {
            visits.push(counters.count(WorkKind::NameCycleVisits) - initial);
        }
    }
    let before = counters.count(WorkKind::NameCycleVisits);
    assert_eq!(check(&mut warm, &key(64)), None);
    assert_eq!(counters.count(WorkKind::NameCycleVisits), before);
    drop(guard);

    // A cold search must descend through every alias, without cached tails.
    assert_eq!(check(&mut evaluator(), &key(64)), None);

    // All publications share the same CellId. Only the alias target changes.
    let verify = |warm: &mut Evaluator, cycle| {
        let current = check(warm, &key(64));
        assert_eq!(current, check(&mut evaluator(), &key(64)));
        assert_eq!(current.is_some(), cycle);
        if let Some(condition) = current {
            assert_eq!(
                condition.message(),
                "cyclic metric names: demo.alias_60 -> demo.alias_64 -> demo.alias_63 -> demo.alias_62 -> demo.alias_61 -> demo.alias_60"
            );
        }
        assert_eq!(check(warm, &key(0)), None);
    };
    db.cell_delete_name(&key(60)).unwrap();
    verify(&mut warm, false);
    publish(&key(60), Some(key(64)));
    verify(&mut warm, true);
    db.cell_delete_name(&key(60)).unwrap();
    verify(&mut warm, false);
    publish(&key(60), Some(key(0)));
    verify(&mut warm, false);
    db.reset_request();
    let guard = counters.enter();
    assert_eq!(check(&mut warm, &key(64)), None);
    assert!(counters.count(WorkKind::NameCycleVisits) > before);
    drop(guard);
    eprintln!("name cycle visits at 8/16/32/64 added aliases: {visits:?}");
    assert!(visits[0] > 0);
}

#[test]
fn cold_alias_search_handles_a_deep_path_before_a_small_cycle() {
    use crate::storage::CellNameKey;
    let (types, item) = setup();
    let mut cells = Cells::new();
    let cell = domain(&mut cells, &item);
    let key = |n: usize| CellNameKey::object("demo", format!("alias_{n}"));
    let depth = 1024;
    let mut chain = BTreeMap::new();
    for n in 1..=depth {
        chain.insert(key(n), key(n - 1));
    }
    let check = |chain: &BTreeMap<CellNameKey, CellNameKey>| {
        Evaluator::new(&types)
            .unwrap()
            .name_cycle_condition(
                &[(key(depth), cell)],
                &mut |key| {
                    Ok(vec![NameBinding {
                        key: key.clone(),
                        cell,
                        source: chain.get(key).cloned(),
                    }])
                },
                &mut |id: &CellId| Ok(cells[id].clone()),
            )
            .unwrap()
    };
    assert_eq!(check(&chain), None);
    chain.insert(key(0), key(1));
    assert_eq!(
        check(&chain).unwrap().message(),
        "cyclic metric names: demo.alias_0 -> demo.alias_1 -> demo.alias_0"
    );
}
