use super::dates::{scalar, temporal_types};
use super::*;
use cell_operation::{Argument as Syntax, TableKey};
use crate::{membership::Check, semantic_plan::membership as kernel};
fn set(cells: &mut Cells, dtype: &Type) -> CellId {
    insert(
        cells,
        CellFormula { operation: crate::storage::cell_operation::Operation::Fixture("test-target".into(), crate::storage::cell_operation::Datum::from(json!(dtype))), inputs: vec![] },
        Completed::new(
            Value::Set {
                plan: SetPlan::Static(dtype.clone()),
                source: None,
            },
            StaticType::Set(dtype.clone()),
        )
        .unwrap(),
    )
}
fn check(value: &CellId, target: &CellId) -> CellFormula {
    CellFormula { operation: crate::storage::cell_operation::Operation::Call { method: crate::storage::cell_operation::Method::Is, arguments: vec![crate::storage::cell_operation::Argument::Input(1)] }, inputs: vec![
            CellInput::Cell(value.clone()),
            CellInput::Cell(target.clone()),
        ] }
}
fn plan(result: &Completed) -> &MetricPlan {
    let Value::Metric(plan) = &result.value else {
        panic!("{result:?}")
    };
    assert!(!plan.properties.nullable);
    plan
}
fn nullable(e: &mut Evaluator, t: &Type) -> Type {
    let t = t.clone();
    let null = e.owned_builtins.get("Null").unwrap().to_owned();
    let t = t.union(&null).unwrap();
    t.clone()
}
#[test]
fn literal_membership_is_total_and_keeps_false_zero_empty_string_and_nominal_facts() {
    let (types, item) = temporal_types();
    let mut e = Evaluator::new(&types).unwrap();
    for (target, value, want) in [
        ("Null", json!(null), true),
        ("Number", json!(null), false),
        ("Bool", json!(false), true),
        ("Number", json!(0), true),
        ("String", json!(""), true),
    ] {
        let target = e.owned_builtins.get(target).unwrap().to_owned();
        assert_eq!(
            crate::membership::contains(&target, &value, &e.owned_builtins).unwrap(),
            want
        );
    }
    for value in [json!(null), json!(false), json!(0), json!("")] {
        assert!(crate::membership::contains(&Type::any(), &value, &e.owned_builtins).unwrap());
        assert!(!crate::membership::contains(&Type::empty(), &value, &e.owned_builtins).unwrap());
    }
    let nullable = nullable(&mut e, &types["Number"])
        .clone();
    assert!(crate::membership::contains(&nullable, &json!(null), &e.owned_builtins).unwrap());
    let item = item.clone();
    let other = Type::Base(crate::semantic_plan::identity::BaseIdentity::Declared(
        crate::semantic_plan::identity::NominalDeclKey {
            namespace: "demo".into(),
            name: "Other".into(),
        },
    ))
    .clone();
    assert!(item.disjoint(&other).unwrap());
    let fact = json!({"$typeql_fact":{"type":item.wire_key().unwrap(),"value":0}});
    assert!(crate::membership::contains(&item, &fact, &e.owned_builtins).unwrap());
    assert!(!crate::membership::contains(&other, &fact, &e.owned_builtins).unwrap());
    assert!(!crate::membership::contains(&item, &json!(0), &e.owned_builtins).unwrap());
    let literal = json!({"$typeql_fact":{"type":item.wire_key().unwrap(),"value":0,"annotated":true}});
    let error = crate::membership::contains(&item, &literal, &e.owned_builtins).unwrap_err();
    assert!(error.to_string().contains("invalid literal for Item"));
    let contains = |dtype: &Type, value: Json| crate::membership::contains(dtype, &value, &e.owned_builtins).unwrap();
    let time = &types["Time"];
    let stamp = |value: &str| json!({"$typeql_fact":{"type":time.wire_key().unwrap(),"value":value,"annotated":true}});
    let week_month = types["Week"].intersection(&types["Month"]).unwrap();
    assert!(contains(&week_month, stamp("2026-06-01")));
    assert!(!contains(&week_month, stamp("2026-07-01")));
    assert!(contains(&types["Day"], stamp("2024-02-29")));
    assert!(!contains(&types["Hour"], stamp("2026-01-01T01:01:00Z")));
    assert!(!contains(time, json!("2026-01-01")));
    assert!(!contains(&types["String"], stamp("2026-01-01")));

    let exact = |dtype: &Type, value| crate::membership::fact_identity(dtype, &value, true, &e.owned_builtins).unwrap();
    assert_eq!(exact(time, json!("2026-06-01")), exact(&types["Day"], json!("2026-06-01T00:00:00.000+00:00")));
    assert_ne!(exact(time, json!("2026-06-01")), exact(&types["String"], json!("2026-06-01")));
    assert_eq!(exact(&types["Number"], json!(1)), exact(&types["Number"], json!(1.0)));
    assert!(types["Day"].subtype(&types["Hour"]).unwrap());
    assert!(types["Day"].disjoint(&types["String"]).unwrap());
    assert!(!types["Week"].disjoint(&types["Month"]).unwrap());
    assert!(contains(&types["Integer"], json!(0)));
    assert!(!contains(&types["Integer"], json!(0.5)));
    assert!(contains(&types["Number"].literal(&json!(0.1)).unwrap(), json!(0.1)));
    let unit = &types["Unit"];
    assert!(contains(unit, json!({"$typeql_fact":{"type":unit.wire_key().unwrap(),"value":"unit"}})));
    for value in [Json::Null, json!(false), json!("unit"), json!(0), json!("")] {
        assert!(!contains(unit, value));
    }
    let record = types["Number"].product(&types["String"]).named_product(&[
        ("amount".into(), types["Number"].clone()),
        ("currency".into(), types["String"].clone()),
    ]).unwrap();
    assert!(contains(&record, json!({"amount":0,"currency":"usd"})));
    assert!(!contains(&record, json!([0,"usd"])));
    assert!(!contains(&record, json!({"amount":0,"currency":"usd","extra":true})));
}
#[test]
fn nullable_symbolic_checks_match_the_initial_kernel_and_have_boolean_types_and_distinct_cells() {
    let (types, item) = temporal_types();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let domain = domain(&mut cells, &item);
    let nullable_number = nullable(&mut e, &types["Number"]);
    let value = scalar(&mut cells, &domain, &item, &nullable_number, json!(0), true);
    let other_value = scalar(&mut cells, &domain, &item, &nullable_number, json!(1), true);
    let null_value = scalar(
        &mut cells,
        &domain,
        &item,
        &types["Null"],
        json!(null),
        true,
    );
    let any = Type::any();
    let empty = Type::empty();
    for (target, want) in [
        (&types["Null"], "null"),
        (&types["Number"], "nonnull"),
        (&nullable_number, "true"),
        (&any, "true"),
        (&empty, "false"),
    ] {
        let target_cell = set(&mut cells, target);
        let f = check(&value, &target_cell);
        let r = evaluate(&mut e, &f, &cells);
        r.validate_inputs(&f).unwrap();
        let p = plan(&r);
        let StaticType::Metric(dtype) = &r.r#type else {
            panic!()
        };
        assert_eq!(dtype.result.hash().unwrap(), types["Bool"].hash().unwrap());
        match (&p.expression, want) {
            (Expr::Node(n), "null" | "nonnull") => assert!(
                matches!(n.as_ref(),Expression::NullCheck{meta,..} if meta.negated==Some(want=="nonnull"))
            ),
            (Expr::Node(n), _) => assert!(
                matches!(n.as_ref(),Expression::Literal{value,..} if *value==json!(want=="true"))
            ),
            _ => panic!("{p:?}"),
        }
        let input = Input {
            cell: value.clone(),
            formula: cells[&value].0.clone(),
            value: cells[&value].1.clone(),
        };
        let receiver = e
            .basic_input(&input, &mut |id| Ok(cells[id].clone()))
            .unwrap()
            .value;
        let target_key = target.clone();
        let direct =
            kernel::apply_many::<_, Source, _, _>(receiver, vec![(target_key, None)], false, &e.owned_builtins)
                .unwrap();
        assert_eq!(
            crate::storage::canonical_key(&expression(direct.expression).unwrap()).unwrap(),
            crate::storage::canonical_key(&p.expression).unwrap()
        );
        let changed = check(&other_value, &target_cell);
        let changed_result = evaluate(&mut e, &changed, &cells);
        assert_ne!(f.id().unwrap(), changed.id().unwrap());
        assert_eq!(r.type_hash, changed_result.type_hash);
        let all_null = check(&null_value, &target_cell);
        assert!(
            !plan(&evaluate(&mut e, &all_null, &cells))
                .properties
                .nullable
        );
    }
    assert!(
        matches!(
            crate::membership::symbolic(&Type::any(), &Type::any(), &e.owned_builtins, true).unwrap(),
            Check::Lookup(_)
        ),
        "Defined(f) with domain Any still needs its actual population"
    );
    let null = e.owned_builtins.get("Null").unwrap().to_owned();
    let num = e.owned_builtins.get("Number").unwrap().to_owned();
    assert!(matches!(
        crate::membership::symbolic(&null, &num, &e.owned_builtins, false).unwrap(),
        Check::Null { negated: true }
    ));
    let integer = e.owned_builtins.get("Integer").unwrap().to_owned();
    let number = nullable_number.clone();
    assert!(matches!(
        crate::membership::symbolic(&number, &integer, &e.owned_builtins, false).unwrap(),
        Check::Integer
    ));
    let time = e.owned_builtins.get("Time").unwrap().to_owned();
    let day = e.owned_builtins.get("Day").unwrap().to_owned();
    assert!(
        matches!(crate::membership::symbolic(&time,&day,&e.owned_builtins,false).unwrap(),Check::UtcAlignment(Some(call)) if call=="utc_period_day")
    );
}
#[test]
fn metric_as_dimension_uses_nonnullness_and_preserves_target_and_filtered_grouped_sources() {
    let (types, item) = temporal_types();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let domain = domain(&mut cells, &item);
    let false_target = scalar(
        &mut cells,
        &domain,
        &item,
        &types["Bool"],
        json!(false),
        false,
    );
    let zero_target = scalar(
        &mut cells,
        &domain,
        &item,
        &types["Number"],
        json!(0),
        false,
    );
    let mut prior = None;
    for target in [&false_target, &zero_target] {
        let f = check(&domain, target);
        let r = evaluate(&mut e, &f, &cells);
        let p = plan(&r);
        let Expr::Node(n) = &p.expression else {
            panic!()
        };
        let Expression::Coalesce { arguments, .. } = n.as_ref() else {
            panic!("{n:?}")
        };
        assert!(
            matches!(&arguments[0],Expr::Node(n) if matches!(n.as_ref(),Expression::InQuery{candidate_source:Source::Filter{predicate:Expr::Node(predicate),..},..} if matches!(predicate.as_ref(),Expression::NullCheck{meta,value:Expr::Input(id)} if meta.negated==Some(true)&&id==target)))
        );
        r.validate_inputs(&f).unwrap();
        if let Some((old_id, hash)) = &prior {
            assert_ne!(&f.id().unwrap(), old_id);
            assert_eq!(&r.type_hash, hash);
        }
        prior = Some((f.id().unwrap(), r.type_hash));
    }
    let number_target = set(&mut cells, &types["Number"]);
    let aggregate = CellFormula { operation: crate::storage::cell_operation::Operation::Call { method: crate::storage::cell_operation::Method::Sum, arguments: vec![] }, inputs: vec![CellInput::Cell(zero_target.clone())] };
    let result = evaluate(&mut e, &aggregate, &cells);
    let aggregate = insert(&mut cells, aggregate, result);
    let f = check(&aggregate, &number_target);
    let result = evaluate(&mut e, &f, &cells);
    assert!(matches!(&plan(&result).source,Source::Input(id) if id==&aggregate));
    let (mut filtered_formula, mut filtered_result) = cells[&zero_target].clone();
    filtered_formula.operation = Operation::Fixture("membership test".into(), cell_operation::Datum::from(json!("filtered")));
    let Value::Metric(p) = &mut filtered_result.value else {
        panic!()
    };
    p.source = Source::Filter {
        input: Box::new(Source::Input(domain.clone())),
        predicate: Expr::Node(Box::new(Expression::Literal {
            meta: Metadata::default(),
            value: json!(false),
        })),
    };
    let filtered = insert(&mut cells, filtered_formula, filtered_result);
    let f = check(&filtered, &number_target);
    let r = evaluate(&mut e, &f, &cells);
    assert!(matches!(&plan(&r).source,Source::Input(id) if id==&filtered));
}
#[test]
fn fixed_finite_set_check_and_its_not_complement_lower_to_total_sql_with_an_explicit_query_source()
{
    let (types, item) = temporal_types();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let dtype = nullable(&mut e, &types["Number"]);
    let number = e.owned_builtins.get("Number").unwrap().to_owned();
    let exact = &number.literal(&json!(0)).unwrap();
    let exact = exact.clone();
    let target = set(&mut cells, &exact);
    let domain = domain(&mut cells, &item);
    let candidate = scalar(&mut cells, &domain, &item, &dtype, Json::Null, true);
    let positive = check(&candidate, &target);
    let positive_result = evaluate(&mut e, &positive, &cells);
    let positive = insert(&mut cells, positive, positive_result);
    let negative = CellFormula { operation: crate::storage::cell_operation::Operation::Call { method: crate::storage::cell_operation::Method::IsNot, arguments: vec![crate::storage::cell_operation::Argument::Input(1)] }, inputs: vec![CellInput::Cell(candidate.clone()),CellInput::Cell(target.clone())] };
    let negative_result = evaluate(&mut e, &negative, &cells);
    assert_eq!(negative_result.type_hash, cells[&positive].1.type_hash);
    let negative = insert(&mut cells, negative, negative_result);
    for (cell, complement) in [(&positive, false), (&negative, true)] {
        let graph = crate::semantic_plan::presentation::graph(
            cell,
            "checked",
            "snowflake",
            |id| Ok(cells[id].clone()),
            |_, _| Ok(serde_json::from_value::<crate::model::Plan>(json!({"id":0,"tag":"values","name":"Anchor","identity":"id","schema":[{"name":"id","kind":"number"}],"rows":[{"id":1}]})).unwrap()),
        )
        .unwrap();
        let sql = crate::sql::compile_graph(graph).unwrap()["sql"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(sql.contains("COALESCE") && sql.contains("FALSE"), "{sql}");
        assert_eq!(sql.contains("NOT"), complement, "{sql}");
    }
}
#[test]
fn static_namespace_name_reads_reselect_current_cells_with_same_and_different_types() {
    let (types, _) = temporal_types();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let first = set(&mut cells, &types["Number"]);
    let mut other_formula = cells[&first].0.clone();
    other_formula.operation = Operation::Fixture("membership test".into(), cell_operation::Datum::from(json!({"same-type-distinct-body":true})));
    let same_type = cells[&first].1.clone();
    let other = insert(&mut cells, other_formula, same_type);
    let boolean = set(&mut cells, &types["Bool"]);
    let key = crate::storage::CellNameKey {domain:None,
        namespace: "core".into(),
        name: "Target".into(),
    };
    let seed = CellFormula { operation: crate::storage::cell_operation::Operation::NamedValue { key: key.clone(), condition: None }, inputs: vec![CellInput::Name(key.clone())] };
    let select = |e: &mut Evaluator, selected: &CellId| {
        e.select(
            &seed,
            |got| {
                assert_eq!(got, &key);
                Ok(vec![(key.name.clone(), selected.clone())])
            },
            |id| Ok(cells[id].clone()),
        )
        .unwrap()
    };
    let a = select(&mut e, &first);
    let b = select(&mut e, &other);
    let c = select(&mut e, &boolean);
    let av = evaluate(&mut e, &a, &cells);
    let bv = evaluate(&mut e, &b, &cells);
    let cv = evaluate(&mut e, &c, &cells);
    assert_ne!(a.id().unwrap(), b.id().unwrap());
    assert_eq!(av.type_hash, bv.type_hash);
    assert_ne!(av.type_hash, cv.type_hash);
    for formula in [&a, &b, &c] {
        assert!(formula.inputs.contains(&CellInput::Name(key.clone())));
        evaluate(&mut e, formula, &cells)
            .validate_inputs(formula)
            .unwrap();
    }
}

// Evaluate the public check plan with ordinary SQL null comparison semantics.
// This catches accidental null propagation, rather than asserting only its type.
fn value_of(plan: &ExpressionPlan, cells: &Cells) -> Json {
    match plan {
        Expr::Input(id) => match &cells[id].1.value {
            Value::Metric(plan) => value_of(&plan.expression,cells),
            other => panic!("unexpected check input {other:?}"),
        },
        Expr::Node(node) => match node.as_ref() {
            Expression::Literal{value,..} => value.clone(),
            Expression::Null{..} => Json::Null,
            Expression::NullCheck{meta,value} => json!(value_of(value,cells).is_null() != meta.negated.unwrap_or(false)),
            Expression::Coalesce{arguments,..} => arguments.iter().map(|v|value_of(v,cells)).find(|v|!v.is_null()).unwrap_or(Json::Null),
            Expression::Compare{operator:Operator::Equal,left,right,..} => {
                let (l,r)=(value_of(left,cells),value_of(right,cells));
                if l.is_null() || r.is_null() {Json::Null} else {json!(l==r)}
            }
            Expression::Unary{operator:Operator::Not,operand,..} => json!(!value_of(operand,cells).as_bool().unwrap()),
            Expression::Boolean{operator:Operator::Or,left,right,..} => json!(value_of(left,cells).as_bool().unwrap() || value_of(right,cells).as_bool().unwrap()),
            other => panic!("unexpected check operation {other:?}"),
        },
        _=>panic!("unexpected check leaf"),
    }
}
#[test]
fn public_is_truth_table_distinguishes_no_arguments_empty_list_explicit_null_and_long_lists() {
    let (types,item)=temporal_types();let mut e=Evaluator::new(&types).unwrap();let mut cells=Cells::new();
    let domain=domain(&mut cells,&item);
    let args=[
        (vec![],vec![true,false,false,false]),
        (vec![cell_operation::Argument::Table([].into())],vec![false,false,false,false]),
        (vec![cell_operation::Argument::NULL],vec![true,false,false,false]),
        (vec![cell_operation::Argument::Scalar(cell_operation::Scalar { kind: crate::semantic_plan::LiteralKind::Boolean, value: cell_operation::Datum::Boolean(false) }), cell_operation::Argument::Scalar(cell_operation::Scalar { kind: crate::semantic_plan::LiteralKind::Number, value: cell_operation::Datum::Integer(0) }), cell_operation::Argument::Scalar(cell_operation::Scalar { kind: crate::semantic_plan::LiteralKind::String, value: cell_operation::Datum::String("".into()) })],vec![false,true,true,true]),
        (vec![cell_operation::Argument::NULL, cell_operation::Argument::Table([(cell_operation::TableKey::Index(1), cell_operation::Argument::Scalar(cell_operation::Scalar { kind: crate::semantic_plan::LiteralKind::Boolean, value: cell_operation::Datum::Boolean(false) })), (cell_operation::TableKey::Index(2), cell_operation::Argument::Scalar(cell_operation::Scalar { kind: crate::semantic_plan::LiteralKind::Number, value: cell_operation::Datum::Integer(0) })), (cell_operation::TableKey::Index(3), cell_operation::Argument::Scalar(cell_operation::Scalar { kind: crate::semantic_plan::LiteralKind::String, value: cell_operation::Datum::String("".into()) }))].into())],vec![true,true,true,true]),
    ];
    for (index,(v,carrier)) in [(Json::Null,"Null"),(json!(false),"Bool"),(json!(0),"Number"),(json!(""),"String")].into_iter().enumerate() {
        let dtype=nullable(&mut e,&types[carrier]);
        let value=scalar(&mut cells,&domain,&item,&dtype,v,true);
        for (arguments,want) in &args {for (method,negated) in [("is",false),("is_not",true)] {
            let formula=CellFormula{operation: Operation::Call { method: Method::from_name(method).unwrap(), arguments: arguments.clone() }, inputs: vec![CellInput::Cell(value.clone())]};
            let result=evaluate(&mut e,&formula,&cells);result.validate_inputs(&formula).unwrap();
            assert_eq!(value_of(&plan(&result).expression,&cells),json!(want[index] != negated),"{carrier} {method} {arguments:?}");
            assert_eq!(plan(&result).properties.nullable,false);
        }}
    }
    let value=scalar(&mut cells,&domain,&item,&types["Number"],json!(299),false);
    let entries=(1..=300).map(|i| (TableKey::Index(i), cell_operation::Argument::Scalar(cell_operation::Scalar { kind: crate::semantic_plan::LiteralKind::Number, value: cell_operation::Datum::from(json!(i)) }))).collect();
    let formula=CellFormula{operation: Operation::Call { method: Method::Is, arguments: vec![Syntax::Table(entries)] }, inputs: vec![CellInput::Cell(value.clone())]};
    let result=evaluate(&mut e,&formula,&cells);assert_eq!(value_of(&plan(&result).expression,&cells),json!(true));
    let number=set(&mut cells,&types["Number"]);let boolean=set(&mut cells,&types["Bool"]);
    let mixed=CellFormula{ operation: crate::storage::cell_operation::Operation::Call { method: crate::storage::cell_operation::Method::Is, arguments: vec![crate::storage::cell_operation::Argument::Dimension(1), crate::storage::cell_operation::Argument::Dimension(2), crate::storage::cell_operation::Argument::NULL] }, inputs:vec![CellInput::Cell(value),CellInput::Cell(number),CellInput::Cell(boolean)] };
    assert_eq!(value_of(&plan(&evaluate(&mut e,&mixed,&cells)).expression,&cells),json!(true));
    let always_null=scalar(&mut cells,&domain,&item,&types["Null"],Json::Null,true);
    let checked=check(&domain,&always_null);let result=evaluate(&mut e,&checked,&cells);
    assert_eq!(value_of(&plan(&result).expression,&cells),json!(false),"Defined(always-null) is Empty, not Null");
}

#[test]
fn public_target_lists_keep_defined_populations_and_always_null_metrics_distinct_from_null_literals() {
    let (types,item)=temporal_types();let mut e=Evaluator::new(&types).unwrap();let mut cells=Cells::new();
    let domain=domain(&mut cells,&item);
    let f=scalar(&mut cells,&domain,&item,&types["Bool"],json!(false),false);
    let g=scalar(&mut cells,&domain,&item,&types["String"],json!(""),false);
    let absent=scalar(&mut cells,&domain,&item,&types["Null"],Json::Null,true);
    let multiple=CellFormula{ operation: crate::storage::cell_operation::Operation::Call { method: crate::storage::cell_operation::Method::Is, arguments: vec![crate::storage::cell_operation::Argument::Input(1), crate::storage::cell_operation::Argument::Table([(crate::storage::cell_operation::TableKey::Index(1), crate::storage::cell_operation::Argument::Input(2))].into())] }, inputs:vec![CellInput::Cell(domain.clone()),CellInput::Cell(f.clone()),CellInput::Cell(g.clone())] };
    let result=evaluate(&mut e,&multiple,&cells);result.validate_inputs(&multiple).unwrap();
    let encoded=serde_json::to_string(&plan(&result).expression).unwrap();
    assert!(encoded.contains(&f.0) && encoded.contains(&g.0),"both exact Defined populations must survive {encoded}");
    let value=scalar(&mut cells,&domain,&item,&types["Null"],Json::Null,true);
    let result=evaluate(&mut e,&check(&value,&absent),&cells);
    assert_eq!(value_of(&plan(&result).expression,&cells),json!(false));
    let null=CellFormula{ operation: crate::storage::cell_operation::Operation::Call { method: crate::storage::cell_operation::Method::Is, arguments: vec![crate::storage::cell_operation::Argument::NULL] }, inputs:vec![CellInput::Cell(value.clone())] };
    assert_eq!(value_of(&plan(&evaluate(&mut e,&null,&cells)).expression,&cells),json!(true));
    let value=scalar(&mut cells,&domain,&item,&types["Number"],json!(299),false);
    let entries=(1..=300).map(|i| (TableKey::Index(i), cell_operation::Argument::Scalar(cell_operation::Scalar { kind: crate::semantic_plan::LiteralKind::Number, value: cell_operation::Datum::from(json!(i)) }))).collect();
    let long=CellFormula{operation: Operation::Call { method: Method::Is, arguments: vec![Syntax::Table(entries)] }, inputs: vec![CellInput::Cell(value.clone())]};
    let result=evaluate(&mut e,&long,&cells);result.validate_inputs(&long).unwrap();
    assert_eq!(value_of(&plan(&result).expression,&cells),json!(true));
    serde_json::to_value(&result).unwrap(); // balanced plan stays within codec depth
    let number=set(&mut cells,&types["Number"]);
    let mixed=CellFormula{ operation: crate::storage::cell_operation::Operation::Call { method: crate::storage::cell_operation::Method::Is, arguments: vec![crate::storage::cell_operation::Argument::Scalar(crate::storage::cell_operation::Scalar { kind: crate::semantic_plan::LiteralKind::Boolean, value: crate::storage::cell_operation::Datum::Boolean(false) }), crate::storage::cell_operation::Argument::Dimension(1), crate::storage::cell_operation::Argument::NULL] }, inputs:vec![CellInput::Cell(value.clone()),CellInput::Cell(number)] };
    assert_eq!(value_of(&plan(&evaluate(&mut e,&mixed,&cells)).expression,&cells),json!(true));
    for entries in [[(TableKey::Name("name".into()), cell_operation::Argument::Scalar(cell_operation::Scalar { kind: crate::semantic_plan::LiteralKind::Number, value: cell_operation::Datum::Integer(1) }))].into(), [(TableKey::Index(2), cell_operation::Argument::Scalar(cell_operation::Scalar { kind: crate::semantic_plan::LiteralKind::Number, value: cell_operation::Datum::Integer(1) }))].into(), [(TableKey::Index(1), Syntax::Table(Default::default()))].into()] {
        let bad=CellFormula{operation: Operation::Call { method: Method::Is, arguments: vec![Syntax::Table(entries)] }, inputs: vec![CellInput::Cell(value.clone())]};
        assert!(matches!(evaluate(&mut e,&bad,&cells).value,Value::Error(cause) if cause.contains("list")));
    }
}
