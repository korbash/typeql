use super::*;
use crate::formula::ExpressionKind;
use crate::semantic_plan::identity::{BaseIdentity, NominalDeclKey};
fn nominal(name: &str) -> Type {
    Type::Base(BaseIdentity::Declared(NominalDeclKey {
        namespace: "demo".into(),
        name: name.into(),
    }))
}
fn subset(parent: &Type, name: &str) -> Type {
    Type::OpaqueSubset {
        declaration: NominalDeclKey {
            namespace: "demo".into(),
            name: name.into(),
        },
        parent: Box::new(parent.clone()),
    }
}
fn set(cells: &mut Cells, dtype: &Type) -> CellId {
    insert(
        cells,
        CellFormula {
            operation: crate::storage::cell_operation::Operation::fixture(
                "fixture-set".into(),
                crate::storage::cell_operation::Datum::from(json!(dtype)),
            ),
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
fn nullable(e: &mut Evaluator, dtype: &Type) -> Type {
    let dtype = dtype.clone();
    let null = e.builtins["Null"].clone();
    let dtype = dtype.union(&null).unwrap();
    dtype.clone()
}
pub(super) fn field(
    cells: &mut Cells,
    source: &CellId,
    domain: &Type,
    result: &Type,
    name: &str,
    identity: bool,
    optional: bool,
) -> CellId {
    let source_plan = Source::Input(source.clone());
    let expression = Expr::Node(Box::new(Expression {
        meta: Metadata::default(),
        kind: ExpressionKind::Field {
            plan: source_plan.clone(),
            name: name.into(),
        },
    }));
    insert(
        cells,
        CellFormula {
            operation: if identity {
                Operation::SourceField {
                    key: crate::semantic_plan::identity::MetricDeclKey {
                        namespace: "demo".into(),
                        name: name.into(),
                        domain: *source,
                    },
                    fixture_identity: true,
                    unique: false,
                }
            } else {
                Operation::fixture(
                    "fixture-field".into(),
                    cell_operation::Datum::from(json!({"column":name,"result":result})),
                )
            },
            inputs: vec![CellInput::Cell(source.clone())],
        },
        Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source: source_plan,
                expression: expression,

                properties: Properties { nullable: optional },
                unique: identity,
            }),
            StaticType::Metric(MetricType {
                domain: domain.clone(),
                result: result.clone(),
            }),
        )
        .unwrap(),
    )
}
fn member(receiver: &CellId, function: &CellId) -> CellFormula {
    CellFormula {
        operation: crate::storage::cell_operation::Operation::Member(
            crate::storage::cell_operation::Member::default(),
        ),
        inputs: vec![
            CellInput::Cell(receiver.clone()),
            CellInput::Cell(function.clone()),
        ],
    }
}
fn metric_plan(value: &Completed) -> &MetricPlan {
    let Value::Metric(plan) = &value.value else {
        panic!("{value:?}")
    };
    plan
}
fn bound_plan(graph: &crate::sql::Graph, dtype: &Type) -> usize {
    let Type::Base(base) = dtype else {
        panic!("expected a bound base fact type")
    };
    graph
        .plans
        .iter()
        .find(|plan| matches!(plan.fact_domain.as_ref(), Some(crate::model::FactDomain::Nominal(identity)) if identity == base))
        .unwrap()
        .id
}
fn assert_exact_fact_join(sql: &str, dtype: &Type, identity_column: &str) {
    let Type::Base(_) = dtype else {
        panic!("expected one nominal fact carrier")
    };
    // A population check is a join to its members, not a fact join.
    let fact_join = |line: &&str| line.contains("LEFT JOIN") && !line.contains("_members\" AS ");
    assert_eq!(sql.lines().filter(fact_join).count(), 1, "{sql}");
    let join = sql.lines().find(fact_join).unwrap();
    let (_, predicate) = join.split_once(" ON ").unwrap();
    let (receiver, target) = predicate.rsplit_once(" = ").unwrap();
    let target = target.rsplit_once('.').unwrap().1;
    // A metric keyed by facts of the same base compares the identities.
    // If one SQL column comes from VARIANT, it is decoded in a projection.
    assert!(!receiver.contains("ARRAY_CONSTRUCT"), "{sql}");
    if identity_column == "__key" {
        let uses_exact_carrier = target == "\"__key\""
            || sql.lines().any(|line| {
                line.contains("CASE WHEN")
                    && line.contains(".\"__key\"")
                    && line
                        .trim_end_matches(',')
                        .ends_with(&format!("AS {target}"))
            });
        assert!(uses_exact_carrier, "{sql}");
        assert!(
            sql.lines()
                .any(|line| line.ends_with("AS \"__key\",") && !line.contains("ARRAY_CONSTRUCT")),
            "{sql}"
        );
    } else {
        assert!(
            sql.lines().any(|line| line
                .trim_end_matches(',')
                .ends_with(&format!("\"id\" AS {target}"))),
            "{sql}"
        );
    }
}
fn graph(cells: &Cells, cell: &CellId) -> crate::sql::Graph {
    sql_fixture::dimension(&cells, cell, "value",|_,dtype| {
        let name=match dtype {Type::Base(BaseIdentity::Declared(key))=>key.name.clone(),Type::OpaqueSubset {declaration,..}=>declaration.name.clone(),_=>"data".into()};
        let table=format!("fixture.{name}");
        let schema=["key_alias","user","site","amount","label"].into_iter().map(|column|json!({"name":column,"kind":if column=="label" {"string"}else{"number"},"unique":column=="key_alias","physical":if column=="key_alias" {"id"}else{column}})).collect::<Vec<_>>();
        serde_json::from_value(json!({"id":0,"tag":"table","name":name,"table":table,"identity":"key_alias","schema":schema})).unwrap()
    }).unwrap()
}
#[test]
fn strict_application_checks_null_wider_disjoint_unknown_and_keeps_direct_sources() {
    let (types, item) = setup();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let item_set = set(&mut cells, &item);
    let narrow = subset(&item, "Narrow");
    let narrow_set = set(&mut cells, &narrow);
    let function = constant(&mut cells, &narrow_set, &narrow, &types["Integer"], 0);
    let optional = nullable(&mut e, &item);
    let receiver = field(&mut cells, &item_set, &item, &optional, "user", false, true);
    for (receiver, guard_domain, guard_null) in [
        (&narrow_set, false, false),
        (&item_set, true, false),
        (&receiver, true, true),
    ] {
        let f = member(receiver, &function);
        let result = evaluate(&mut e, &f, &cells);
        result.validate_inputs(&f).unwrap();
        let plan = metric_plan(&result);
        assert!(matches!(&plan.source,Source::Input(id) if id==receiver));
        assert_eq!(plan.properties.nullable, guard_domain || guard_null);
        let StaticType::Metric(dtype) = &result.r#type else {
            panic!("metric")
        };
        assert_eq!(
            dtype.domain.hash().unwrap(),
            if receiver == &narrow_set {
                narrow.hash().unwrap()
            } else {
                item.hash().unwrap()
            }
        );
        let encoded = serde_json::to_value(&plan.expression).unwrap().to_string();
        assert_eq!(encoded.contains("in_query"), guard_domain);
        assert_eq!(encoded.contains("null_check"), guard_null);
        assert!(encoded.contains(&function.to_string()) && encoded.contains(&receiver.to_string()));
    }
    let null = set(&mut cells, &types["Null"]);
    let f = member(&null, &function);
    let result = evaluate(&mut e, &f, &cells);
    assert!(
        matches!(&metric_plan(&result).expression,Expr::Node(node) if matches!(node.as_ref(),Expression { kind: ExpressionKind::Null {..}, .. }))
    );
    let StaticType::Metric(dtype) = result.r#type else {
        panic!("null metric")
    };
    assert_eq!(dtype.result.hash().unwrap(), types["Null"].hash().unwrap());
    let other = set(&mut cells, &nominal("Other"));
    assert!(
        matches!(evaluate(&mut e,&member(&other,&function),&cells).value,Value::Error(cause) if cause.contains("not applicable"))
    );
    // Different opaque subsets can overlap; neither proof nor nullability is guessed.
    let unknown = subset(&item, "Unknown");
    let unknown = set(&mut cells, &unknown);
    let result = evaluate(&mut e, &member(&unknown, &function), &cells);
    assert!(metric_plan(&result).properties.nullable);
    assert!(serde_json::to_value(&metric_plan(&result).expression)
        .unwrap()
        .to_string()
        .contains("in_query"));
}
#[test]
fn relation_chain_pullback_uses_selected_fields_identity_and_strict_constant_guards() {
    let (types, deal) = setup();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let user = nominal("User");
    let site = nominal("Site");
    let deals = set(&mut cells, &deal);
    let users = set(&mut cells, &user);
    let sites = set(&mut cells, &site);
    let optional_user = nullable(&mut e, &user);
    let optional_site = nullable(&mut e, &site);
    let buyer = field(
        &mut cells,
        &deals,
        &deal,
        &optional_user,
        "user",
        false,
        true,
    );
    let user_site = field(
        &mut cells,
        &users,
        &user,
        &optional_site,
        "site",
        false,
        true,
    );
    let site_label = field(
        &mut cells,
        &sites,
        &site,
        &types["String"],
        "label",
        false,
        false,
    );
    let f = member(&buyer, &user_site);
    let result = evaluate(&mut e, &f, &cells);
    let applied_site = insert(&mut cells, f, result);
    let f = member(&applied_site, &site_label);
    let result = evaluate(&mut e, &f, &cells);
    let StaticType::Metric(dtype) = &result.r#type else {
        panic!("chain")
    };
    assert_eq!(dtype.domain.hash().unwrap(), deal.hash().unwrap());
    assert!(matches!(&metric_plan(&result).source,Source::Input(id) if id==&applied_site));
    let chain = insert(&mut cells, f, result);
    let g = graph(&cells, &chain);
    let sql = crate::sql::compile_graph(g.clone()).unwrap().sql;
    assert!(
        sql.contains("fixture") && sql.contains("User") && sql.contains("Site"),
        "{sql}"
    );
    assert_eq!(sql.matches("LEFT JOIN").count(), 2, "{sql}");
    assert!(
        sql.contains("CASE WHEN") && sql.contains("IS NOT NULL"),
        "{sql}"
    );
    let encoded = serde_json::to_value(&g.expressions).unwrap();
    let nodes = encoded["nodes"].as_object().unwrap();
    let properties = nodes
        .values()
        .filter(|node| node["tag"] == "property")
        .collect::<Vec<_>>();
    assert_eq!(properties.len(), 2);
    assert!(properties.iter().any(|node| node["name"]
        .as_str()
        .is_some_and(|name| name.starts_with("metric_site_"))));
    assert!(properties.iter().any(|node| node["name"]
        .as_str()
        .is_some_and(|name| name.starts_with("metric_label_"))));
    let identity = field(&mut cells, &users, &user, &user, "id", true, false);
    let f = member(&buyer, &identity);
    let result = evaluate(&mut e, &f, &cells);
    let identity = insert(&mut cells, f, result);
    let sql = crate::sql::compile_graph(graph(&cells, &identity))
        .unwrap()
        .sql;
    assert!(
        !sql.contains("JOIN"),
        "identity pullback must retain the receiver: {sql}"
    );
    let constant = constant(&mut cells, &users, &user, &types["Integer"], 42);
    let f = member(&buyer, &constant);
    let result = evaluate(&mut e, &f, &cells);
    let constant = insert(&mut cells, f, result);
    let sql = crate::sql::compile_graph(graph(&cells, &constant))
        .unwrap()
        .sql;
    assert!(
        sql.contains("CASE WHEN") && sql.contains("IS NOT NULL") && sql.contains("42"),
        "{sql}"
    );
}
#[test]
fn grouped_filtered_application_preserves_input_and_keys_in_member_and_at() {
    let (mut types, deal) = setup();
    types.insert(
        "Unit".into(),
        Type::Base(BaseIdentity::Builtin(
            crate::semantic_plan::identity::BuiltinKind::Unit,
        )),
    );
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let user = nominal("User");
    let deals = set(&mut cells, &deal);
    let users = set(&mut cells, &user);
    let buyer = field(&mut cells, &deals, &deal, &user, "user", false, false);
    let amount = field(
        &mut cells,
        &deals,
        &deal,
        &types["Integer"],
        "amount",
        false,
        false,
    );
    let predicate = Expr::Node(Box::new(Expression {
        meta: Metadata::default(),
        kind: ExpressionKind::Compare {
            operator: Operator::Greater,
            left: Expr::Input(amount.clone()),
            right: Expr::Node(Box::new(Expression {
                meta: Metadata::default(),
                kind: ExpressionKind::Literal { value: 0.into() },
            })),
        },
    }));
    let (mut f, mut value) = cells[&amount].clone();
    f.operation = Operation::fixture("filtered-amount".into(), cell_operation::Datum::Null);
    let Value::Metric(plan) = &mut value.value else {
        panic!("amount")
    };
    plan.source = Source::Filter {
        proof: None,
        input: Box::new(Source::Input(deals.clone())),
        predicate,
    };
    plan.expression = Expr::Input(amount.clone());
    f.inputs.push(CellInput::Cell(amount.clone()));
    let filtered = insert(&mut cells, f, value);
    // Group keys use the exact same filtered source, not just the same type.
    let (mut f, mut value) = cells[&buyer].clone();
    f.operation = Operation::fixture("filtered-buyer".into(), cell_operation::Datum::Null);
    let Value::Metric(plan) = &mut value.value else {
        panic!("buyer")
    };
    plan.source = metric_plan(&cells[&filtered].1).source.clone();
    plan.expression = Expr::Input(buyer.clone());
    f.inputs.push(CellInput::Cell(amount));
    f.inputs.push(CellInput::Cell(buyer));
    let key = insert(&mut cells, f, value);
    let f = CellFormula {
        operation: crate::storage::cell_operation::Operation::Call {
            method: crate::storage::cell_operation::Method::Sum,
            arguments: vec![crate::storage::cell_operation::Argument::Table(
                [(
                    cell_operation::TableKey::Name("by".into()),
                    cell_operation::Argument::Input(1),
                )]
                .into(),
            )],
        },
        inputs: vec![CellInput::Cell(filtered), CellInput::Cell(key)],
    };
    let result = evaluate(&mut e, &f, &cells);
    let group = insert(&mut cells, f, result);
    let direct = member(&users, &group);
    let result = evaluate(&mut e, &direct, &cells);
    assert!(
        metric_plan(&result).properties.nullable,
        "an empty aggregate remains null inside its full key domain"
    );
    let direct = insert(&mut cells, direct, result);
    let at = CellFormula {
        operation: crate::storage::cell_operation::Operation::Call {
            method: crate::storage::cell_operation::Method::At,
            arguments: vec![crate::storage::cell_operation::Argument::Input(1)],
        },
        inputs: vec![CellInput::Cell(group), CellInput::Cell(users)],
    };
    let result = evaluate(&mut e, &at, &cells);
    let at = insert(&mut cells, at, result);
    let member_graph = graph(&cells, &direct);
    let call_graph = graph(&cells, &at);
    let sql = crate::sql::compile_graph(member_graph.clone()).unwrap().sql;
    assert_eq!(sql, crate::sql::compile_graph(call_graph).unwrap().sql);
    assert_exact_fact_join(&sql, &user, "__key");
    assert!(
        sql.contains("GROUP BY") && sql.contains("> 0") && sql.contains("JOIN"),
        "{sql}"
    );
    let nodes = serde_json::to_value(member_graph.expressions).unwrap();
    assert!(nodes["nodes"]
        .as_object()
        .unwrap()
        .values()
        .any(|node| node["tag"] == "metric_relation"));
}

#[test]
fn filtered_function_keeps_exact_population_guard_and_substitutes_underlying_fields() {
    let (types, deal) = setup();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let user = nominal("User");
    let deals = set(&mut cells, &deal);
    let users = set(&mut cells, &user);
    let buyer = field(&mut cells, &deals, &deal, &user, "user", false, false);
    let label = field(
        &mut cells,
        &users,
        &user,
        &types["String"],
        "label",
        false,
        false,
    );
    let amount = field(
        &mut cells,
        &users,
        &user,
        &types["Integer"],
        "amount",
        false,
        false,
    );
    let source = Source::Filter {
        proof: None,
        input: Box::new(Source::Input(users.clone())),
        predicate: Expr::Node(Box::new(Expression {
            meta: Metadata::default(),
            kind: ExpressionKind::Compare {
                operator: Operator::Greater,
                left: Expr::Input(amount.clone()),
                right: Expr::Node(Box::new(Expression {
                    meta: Metadata::default(),
                    kind: ExpressionKind::Literal { value: 0.into() },
                })),
            },
        })),
    };
    let (mut f, mut completed) = cells[&label].clone();
    f.operation = Operation::fixture("filtered-label".into(), cell_operation::Datum::Null);
    f.inputs
        .extend([CellInput::Cell(amount), CellInput::Cell(label)]);
    let Value::Metric(plan) = &mut completed.value else {
        panic!("label")
    };
    plan.source = source.clone();
    plan.expression = Expr::Input(label);
    let filtered = insert(&mut cells, f, completed);
    let f = member(&buyer, &filtered);
    let result = evaluate(&mut e, &f, &cells);
    result.validate_inputs(&f).unwrap();
    assert!(
        metric_plan(&result).properties.nullable,
        "a conservative domain type cannot erase the exact filter"
    );
    let expression = serde_json::to_value(&metric_plan(&result).expression).unwrap();
    assert!(expression.to_string().contains("in_query"));
    assert!(
        expression.to_string().contains(&filtered.to_string()),
        "the population stays a direct selected input"
    );
    let applied = insert(&mut cells, f, result);
    let g = graph(&cells, &applied);
    let user_plan = bound_plan(&g, &user);
    let mut unbound = g.clone();
    let selected = unbound
        .plans
        .iter_mut()
        .find(|plan| plan.id == user_plan)
        .unwrap();
    let identity = selected
        .identity
        .take()
        .expect("the user binding has an inverse");
    let error = crate::sql::compile_graph(unbound).unwrap_err().to_string();
    assert_eq!(error, "logical fact has no bound identity");
    let sql = crate::sql::compile_graph(g).unwrap().sql;
    assert!(
        sql.contains("CASE WHEN")
            && sql.contains("> 0")
            && sql.contains("_members\" AS \"member_")
            && !sql.contains("IN (SELECT")
            && sql.contains("LEFT JOIN"),
        "{sql}"
    );
    assert!(sql.contains(&identity), "{sql}");
    assert_exact_fact_join(&sql, &user, crate::model::FACT_IDENTITY);
    // A receiver already on the same exact filtered population needs no added
    // nullability or population query, and retains the original predicate.
    let filtered_set = insert(
        &mut cells,
        CellFormula {
            operation: crate::storage::cell_operation::Operation::fixture(
                "filtered-set".into(),
                crate::storage::cell_operation::Datum::Null,
            ),
            inputs: vec![CellInput::Cell(users), CellInput::Cell(amount)],
        },
        Completed::new(
            Value::Set {
                plan: SetPlan::Static(user.clone()),
                source: Some(source),
            },
            StaticType::Set(user),
        )
        .unwrap(),
    );
    let f = member(&filtered_set, &filtered);
    let result = evaluate(&mut e, &f, &cells);
    assert!(!metric_plan(&result).properties.nullable);
    let applied = insert(&mut cells, f, result);
    let sql = crate::sql::compile_graph(graph(&cells, &applied))
        .unwrap()
        .sql;
    assert!(sql.contains("> 0") && !sql.contains("LEFT JOIN"), "{sql}");
}

#[test]
fn nominal_group_and_filter_bodies_bind_the_receiver_without_capturing_query_populations() {
    let (mut types, deal) = setup();
    types.insert(
        "Unit".into(),
        Type::Base(BaseIdentity::Builtin(
            crate::semantic_plan::identity::BuiltinKind::Unit,
        )),
    );
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let user = nominal("User");
    let deals = set(&mut cells, &deal);
    let users = set(&mut cells, &user);
    let buyer = field(&mut cells, &deals, &deal, &user, "user", false, false);
    let manager = field(&mut cells, &users, &user, &user, "user", false, false);
    let amount = field(
        &mut cells,
        &users,
        &user,
        &types["Integer"],
        "amount",
        false,
        false,
    );
    let sum = CellFormula {
        operation: crate::storage::cell_operation::Operation::Call {
            method: crate::storage::cell_operation::Method::Sum,
            arguments: vec![crate::storage::cell_operation::Argument::Table(
                [(
                    cell_operation::TableKey::Name("by".into()),
                    cell_operation::Argument::Input(1),
                )]
                .into(),
            )],
        },
        inputs: vec![CellInput::Cell(amount.clone()), CellInput::Cell(manager)],
    };
    let result = evaluate(&mut e, &sum, &cells);
    let group = insert(&mut cells, sum, result);
    let declaration = CellFormula {
        operation: crate::storage::cell_operation::Operation::Formula { unique: false },
        inputs: vec![
            CellInput::Cell(users.clone()),
            CellInput::Cell(group.clone()),
        ],
    };
    let result = evaluate(&mut e, &declaration, &cells);
    result.validate_inputs(&declaration).unwrap();
    assert!(
        matches!(&metric_plan(&result).expression,Expr::Apply {function,receiver} if function==&group && receiver==&users)
    );
    let declared = insert(&mut cells, declaration, result);
    let f = member(&buyer, &declared);
    let result = evaluate(&mut e, &f, &cells);
    let applied = insert(&mut cells, f, result);
    let g = graph(&cells, &applied);
    let user_plan = bound_plan(&g, &user);
    let nodes = serde_json::to_value(&g.expressions).unwrap();
    for node in nodes["nodes"]
        .as_object()
        .unwrap()
        .values()
        .filter(|node| node["tag"] == "aggregate")
    {
        let metric = node["metric"].as_u64().unwrap().to_string();
        assert_eq!(nodes["nodes"][&metric]["tag"], "field");
        assert_eq!(nodes["nodes"][&metric]["plan"], user_plan);
    }
    let sql = crate::sql::compile_graph(g).unwrap().sql;
    assert!(
        sql.contains("SUM(") && sql.contains("GROUP BY") && sql.contains("LEFT JOIN"),
        "{sql}"
    );
    // An exact Filter body is itself composed at the declared argument. Its
    // population predicate/candidate remain on User inside the outer Deal query.
    let (mut f, mut result) = cells[&amount].clone();
    f.operation = Operation::fixture("filtered-formula-body".into(), cell_operation::Datum::Null);
    f.inputs.push(CellInput::Cell(amount.clone()));
    let Value::Metric(plan) = &mut result.value else {
        panic!("amount")
    };
    plan.expression = Expr::Input(amount);
    plan.source = Source::Filter {
        proof: None,
        input: Box::new(Source::Input(users.clone())),
        predicate: Expr::Node(Box::new(Expression {
            meta: Metadata::default(),
            kind: ExpressionKind::Compare {
                operator: Operator::Greater,
                left: Expr::Input(amount),
                right: Expr::Node(Box::new(Expression {
                    meta: Metadata::default(),
                    kind: ExpressionKind::Literal { value: 0.into() },
                })),
            },
        })),
    };
    let filtered = insert(&mut cells, f, result);
    let declaration = CellFormula {
        operation: crate::storage::cell_operation::Operation::Formula { unique: false },
        inputs: vec![CellInput::Cell(users), CellInput::Cell(filtered)],
    };
    let result = evaluate(&mut e, &declaration, &cells);
    assert!(metric_plan(&result).properties.nullable);
    let declared = insert(&mut cells, declaration, result);
    let f = member(&buyer, &declared);
    let result = evaluate(&mut e, &f, &cells);
    let applied = insert(&mut cells, f, result);
    let sql = crate::sql::compile_graph(graph(&cells, &applied))
        .unwrap()
        .sql;
    assert!(
        sql.contains("WHERE")
            && sql.contains("> 0")
            && sql.contains("_members\" AS \"member_")
            && !sql.contains("IN (SELECT")
            && sql.contains("LEFT JOIN"),
        "{sql}"
    );
    assert_exact_fact_join(&sql, &user, crate::model::FACT_IDENTITY);
}

#[test]
fn compound_function_domain_guards_its_whole_population_on_a_wider_receiver() {
    let (types, a) = setup();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let domain = a.union(&nominal("Archive")).unwrap();
    let wider = domain.union(&nominal("Other")).unwrap();
    let domain_cell = set(&mut cells, &domain);
    let receiver = set(&mut cells, &wider);
    let function = field(
        &mut cells,
        &domain_cell,
        &domain,
        &types["Integer"],
        "amount",
        false,
        false,
    );
    let formula = member(&receiver, &function);
    let result = evaluate(&mut e, &formula, &cells);
    result.validate_inputs(&formula).unwrap();
    let plan = metric_plan(&result);
    assert!(plan.properties.nullable);
    let StaticType::Metric(dtype) = &result.r#type else {
        panic!("metric")
    };
    assert_eq!(dtype.domain.hash().unwrap(), wider.hash().unwrap());
    assert_eq!(
        dtype.result.hash().unwrap(),
        nullable(&mut e, &types["Integer"]).hash().unwrap()
    );
    let Expr::Node(guard) = &plan.expression else {
        panic!("guard")
    };
    let Expression {
        kind: ExpressionKind::Case { branches, .. },
        ..
    } = guard.as_ref()
    else {
        panic!("case")
    };
    let Expr::Node(check) = &branches[0].when else {
        panic!("check")
    };
    let Expression {
        kind: ExpressionKind::Coalesce { arguments, .. },
        ..
    } = check.as_ref()
    else {
        panic!("total check")
    };
    let Expr::Node(query) = &arguments[0] else {
        panic!("query")
    };
    assert!(
        matches!(query.as_ref(),Expression { kind: ExpressionKind::InQuery {candidate_source:Source::Input(id),..}, .. } if id==&function)
    );
}

#[test]
fn defined_union_function_domain_keeps_predicates_when_its_static_type_matches_user() {
    let (types, user) = setup();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let rows = set(&mut cells, &user);
    let flag_type = nullable(&mut e, &types["Bool"]);
    let number_type = nullable(&mut e, &types["Integer"]);
    let flag = field(&mut cells, &rows, &user, &flag_type, "flag", false, true);
    let amount = field(
        &mut cells,
        &rows,
        &user,
        &number_type,
        "amount",
        false,
        true,
    );
    let defined = CellFormula {
        operation: crate::storage::cell_operation::Operation::OneOf,
        inputs: vec![CellInput::Cell(flag), CellInput::Cell(amount)],
    };
    let population = evaluate(&mut e, &defined, &cells);
    let StaticType::Set(dtype) = &population.r#type else {
        panic!("dimension")
    };
    assert_eq!(
        dtype.hash().unwrap(),
        user.hash().unwrap(),
        "Defined union conservatively retains User type"
    );
    assert!(
        matches!(&population.value,Value::Set{source:Some(Source::Union(parts)),..} if parts.len()==2 && parts.iter().all(|part|matches!(part,Source::Filter{..})))
    );
    let domain = insert(&mut cells, defined, population);
    let function = field(
        &mut cells,
        &domain,
        &user,
        &types["Integer"],
        "score",
        false,
        false,
    );
    let formula = member(&rows, &function);
    let result = evaluate(&mut e, &formula, &cells);
    result.validate_inputs(&formula).unwrap();
    let plan = metric_plan(&result);
    assert!(
        plan.properties.nullable,
        "outside Defined union the result must be null"
    );
    let StaticType::Metric(dtype) = &result.r#type else {
        panic!("metric")
    };
    assert_eq!(dtype.domain.hash().unwrap(), user.hash().unwrap());
    assert_eq!(dtype.result.hash().unwrap(), number_type.hash().unwrap());
    assert!(
        matches!(&plan.expression,Expr::Node(node) if matches!(node.as_ref(),Expression { kind: ExpressionKind::Case {..}, .. }))
    );
    let exact = evaluate(&mut e, &member(&domain, &function), &cells);
    assert!(
        !metric_plan(&exact).properties.nullable,
        "the exact same population needs no outside-domain guard"
    );
}
