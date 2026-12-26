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
    Type::subset(
        NominalDeclKey {
            namespace: "demo".into(),
            name: name.into(),
        },
        parent.clone(),
    )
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

#[test]
fn null_fact_survives_membership_publication_application_and_defined() -> Result<()> {
    use crate::semantic_plan::identity::BuiltinKind;
    use crate::storage::CellNameKey;
    use cell_operation::SetRecipe;

    let (types, item) = setup();
    let mut e = Evaluator::new(&types)?;
    let mut cells = Cells::new();
    let call = |method| Operation::Call { method, arguments: vec![] };
    let mut save = |operation, inputs: &[CellId]| {
        let formula = CellFormula {
            operation,
            inputs: inputs.iter().copied().map(CellInput::Cell).collect(),
        };
        let value = evaluate(&mut e, &formula, &cells);
        insert(&mut cells, formula, value)
    };
    let null = save(Operation::Set(SetRecipe::Base(BaseIdentity::Builtin(BuiltinKind::Null))), &[]);
    let empty = save(Operation::Set(SetRecipe::Structural(Type::empty())), &[]);
    let empty_checks = [Method::Is, Method::IsNot].map(|method| save(call(method), &[empty]));
    let rows = save(Operation::SetExpression {
        operator: crate::lua_boundary::SetOperator::PublicUnion,
        fields: vec![],
    }, &[empty, null]);
    let missing = save(call(Method::Is), &[rows]);
    let present = save(call(Method::IsNot), &[rows]);
    let published = save(Operation::Formula { unique: false }, &[rows, missing]);
    let literal = save(Operation::Literal(Datum::Null), &[null]);
    let at = Operation::Call { method: Method::At, arguments: vec![Syntax::Input(1)] };
    let applied = save(at.clone(), &[published, literal]);
    let on_empty = save(at.clone(), &[published, empty]);
    let defined = save(Operation::Defined, &[published]);
    let count = save(call(Method::Count), &[defined]);
    let (read, scope, scope_cell) = file_selection(
        &mut cells, &rows, Some("missing"), None, vec![imported("demo")],
    );
    let members = BTreeMap::from([
        (CellNameKey::metric("demo", "missing", rows), vec![published]),
        (scope, vec![scope_cell]),
    ]);
    let selected = e.select(
        &read,
        |key| Ok(name_rows(key, &members)),
        |id: &CellId| Ok(cells[id].clone()),
    )?;
    let named = evaluate(&mut e, &selected, &cells);
    let result = |value: &Completed| {
        let StaticType::Metric(dtype) = &value.r#type else { panic!("{value:?}") };
        dtype.result.clone()
    };
    for value in [&cells[&missing].1, &cells[&published].1, &cells[&applied].1, &named] {
        assert_eq!(result(value), types["Bool"].literal(&true.into())?);
        assert!(!metric_plan(value).properties.nullable);
    }
    assert_eq!(result(&cells[&present].1), types["Bool"].literal(&false.into())?);
    for cell in [on_empty, empty_checks[0], empty_checks[1]] {
        assert_eq!(result(&cells[&cell].1), Type::empty());
        assert!(!metric_plan(&cells[&cell].1).properties.nullable);
    }
    assert!(matches!(cells[&defined].1.r#type, StaticType::Set(ref t) if t == &types["Null"]));
    assert_eq!(result(&cells[&count].1), types["Integer"]);
    assert!(matches!(&metric_plan(&cells[&applied].1).expression,
        Expr::Apply { receiver, function } if *receiver == literal && *function == published));

    // Missing value on a row is different from a missing argument to that
    // row's check. The latter is outside the check's exact domain.
    let source = set(&mut cells, &item);
    let field = field(&mut cells, &source, &item, &types["Null"], "buyer", false, true);
    let predicate = CellFormula {
        operation: call(Method::Is),
        inputs: vec![CellInput::Cell(field)],
    };
    let checked = evaluate(&mut e, &predicate, &cells);
    assert_eq!(result(&checked), types["Bool"].literal(&true.into())?);
    let check = insert(&mut cells, predicate, checked);
    let outside = CellFormula {
        operation: at,
        inputs: vec![CellInput::Cell(check), CellInput::Cell(literal)],
    };
    assert_eq!(result(&evaluate(&mut e, &outside, &cells)), types["Null"]);
    Ok(())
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
    evaluate(&mut e, &f, &cells).validate_inputs(&f).unwrap();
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

#[test]
fn an_inapplicable_cyclic_member_is_watched_but_not_applied() {
    use crate::storage::CellNameKey;
    let (types, item) = setup();
    let mut evaluator = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let all = set(&mut cells, &item);
    let aside = set(&mut cells, &nominal("Aside"));
    let broad = constant(&mut cells, &all, &item, &types["Integer"], 1);
    let read = |cells: &mut Cells, receiver| {
        file_selection(cells, &receiver, Some("rate"), None, vec![imported("demo")])
    };
    let (wide, scope, scope_cell) = read(&mut cells, all);
    let (narrow, _, _) = read(&mut cells, aside);
    let (interface, _, _) = file_selection(
        &mut cells,
        &all,
        None,
        Some("interface"),
        vec![imported("demo")],
    );
    let failed = insert(
        &mut cells,
        narrow.clone(),
        Completed::new(Value::Error("cyclic rate".into()), StaticType::Error).unwrap(),
    );
    let generic = CellNameKey::metric("demo", "rate", all);
    let special = CellNameKey::metric("demo", "rate", aside);
    let family = CellNameKey::MetricFamily {
        namespace: "demo".into(),
        name: "rate".into(),
    };
    let bindings = BTreeMap::from([
        (generic.clone(), vec![broad]),
        (special.clone(), vec![failed]),
        (scope, vec![scope_cell]),
    ]);
    let mut select = |read: &CellFormula| {
        evaluator
            .select_decision(
                read,
                |key: &CellNameKey| {
                    Ok(name_rows(key, &bindings)
                        .into_iter()
                        .map(Into::into)
                        .collect())
                },
                |id: &CellId| Ok(cells[id].clone()),
            )
            .unwrap()
    };
    for read in [&wide, &interface] {
        let selection = select(read);
        assert!(selection.formula.operation.condition().is_none());
        assert_eq!(selection.names, [(generic.clone(), broad)]);
        // The family wakes the read if the other declaration ever applies.
        assert!(selection
            .formula
            .inputs
            .contains(&CellInput::Name(family.clone())));
        assert!(!selection.formula.inputs.contains(&CellInput::Cell(failed)));
    }
    assert!(matches!(
        select(&narrow).formula.operation.condition(),
        Some(SelectionCondition::RejectedNameCycle { .. })
    ));
}

#[test]
fn membership_and_observation_are_independent_causes_of_null() {
    use crate::semantic_plan::application::Presence;
    let (types, item) = setup();
    let mut evaluator = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let all = set(&mut cells, &item);
    let optional = nullable(&mut evaluator, &types["String"]);
    let email = field(&mut cells, &all, &item, &optional, "email", false, true);
    let defined = CellFormula {
        operation: Operation::Defined,
        inputs: vec![CellInput::Cell(email)],
    };
    let value = evaluate(&mut evaluator, &defined, &cells);
    let present = insert(&mut cells, defined, value);
    for (receiver, presence, expected) in [
        (all, Presence::MayBeNull, &optional),
        (present, Presence::Defined, &types["String"]),
    ] {
        let hint = evaluator
            .member_analysis(
                &receiver,
                &cells[&receiver].1,
                &email,
                &cells[&email].1,
                &mut |id: &CellId| Ok(cells[id].clone()),
            )
            .unwrap();
        assert_eq!(hint.presence, presence);
        assert_eq!(&hint.returns, expected);
        assert!(!hint.guard_domain && !hint.guard_null);
        let expression = evaluate(&mut evaluator, &member(&receiver, &email), &cells);
        let StaticType::Metric(dtype) = &expression.r#type else {
            panic!("metric")
        };
        assert_eq!(dtype.result, hint.returns);
        assert_eq!(
            metric_plan(&expression).properties.nullable,
            receiver == all
        );
    }
}
