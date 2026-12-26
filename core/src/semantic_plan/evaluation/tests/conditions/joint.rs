//! Contexts of actual evaluated formula cells, with an independent
//! finite truth table for the image and preimage laws.
use super::*;

fn binary(model: &mut Model, op: Method, left: CellId, right: CellId) -> CellId {
    model.call(op, vec![Syntax::Input(1)], &[left, right])
}

#[test]
fn nullable_order_excludes_the_whole_shadowed_interval() {
    let mut m = Model::new(true, false);
    let [one, two, three, missing] = [1, 2, 3, 4].map(|v| m.number(Some(v)));
    let nonnegative = m.compared(Method::Gte, 0);
    let large = m.compared(Method::Gte, 5);
    let absent = m.call(Method::Is, vec![], &[m.fields[3]]);
    let result = m.case(
        &[(nonnegative, one), (large, two), (absent, missing)],
        three,
    );
    assert!(
        m.is_exactly(result, &[Some(1), Some(3), Some(4)]),
        "{}",
        m.shown(result)
    );

    let shadowed = m.call(Method::Is, vec![Syntax::Scalar(2.into())], &[result]);
    let rows = m.rows;
    let filtered = binary(&mut m, Method::Filter, rows, shadowed);
    let StaticType::Set(bound) = &m.cells[&filtered].1.r#type else {
        panic!("expected filter")
    };
    assert!(bound.is_empty().unwrap());
}

#[test]
fn two_applications_of_the_same_property_keep_their_own_bound_argument() {
    let mut m = Model::new(false, false);
    let rows = m.rows;
    let item = super::super::setup().1;
    let people = super::work::references(&mut m).bases[0];
    let StaticType::Set(person) = m.cells[&people].1.r#type.clone() else {
        unreachable!()
    };
    let [buyer, seller] = ["buyer", "seller"].map(|role| {
        super::super::application::field(&mut m.cells, &rows, &item, &person, role, true, false)
    });
    let bool_type = m.types["Bool"].clone();
    let country = super::super::application::field(
        &mut m.cells,
        &people,
        &person,
        &bool_type,
        "domestic",
        true,
        false,
    );
    let [x, y] = [buyer, seller].map(|id| m.save(CellFormula::application(id, country)));
    let [no_x, no_y] = [x, y].map(|id| m.call(Method::Not, vec![], &[id]));
    let xy = binary(&mut m, Method::And, x, no_y);
    let yx = binary(&mut m, Method::And, no_x, y);
    let opposite = binary(&mut m, Method::Or, xy, yx);
    let filtered = binary(&mut m, Method::Filter, rows, opposite);
    let only_x = binary(&mut m, Method::Filter, filtered, x);
    let [one, two, three] = [1, 2, 3].map(|v| m.number(Some(v)));
    let report = m.save(case(&only_x, &[(y, one), (x, two)], &three));
    assert!(m.is_exactly(report, &[Some(2)]), "{}", m.shown(report));
    let both = m.case(&[(x, one), (y, two)], three);
    assert!(m.is_exactly(both, &[Some(1), Some(2), Some(3)]));
    let same = binary(&mut m, Method::Eq, buyer, seller);
    for (a, b) in [(same, opposite), (opposite, same)] {
        let impossible = binary(&mut m, Method::And, a, b);
        let same_report = m.case(&[(impossible, one)], two);
        assert!(
            m.is_exactly(same_report, &[Some(2)]),
            "{}",
            m.shown(same_report)
        );
    }
}

#[test]
fn an_or_condition_preserves_a_joint_dependency_inside_the_next_case() {
    let mut m = Model::new(true, false);
    let [p, q, _, _] = m.fields;
    let [one, two, three, four] = [1, 2, 3, 4].map(|v| m.number(Some(v)));
    let either = binary(&mut m, Method::Or, p, q);
    let inner = m.case(&[(p, one), (q, two)], three);
    let outer = m.case(&[(either, inner)], four);
    assert!(
        m.is_exactly(outer, &[Some(1), Some(2), Some(4)]),
        "{}",
        m.shown(outer)
    );
    let both = binary(&mut m, Method::And, p, q);
    let rest = m.case(&[(both, one), (p, inner)], four);
    assert!(m.is_exactly(rest, &[Some(1), Some(4)]), "{}", m.shown(rest));
}

fn membership(m: &mut Model, value: CellId, values: &[Datum; 3], mask: usize) -> CellId {
    let method = if mask == 0 { Method::IsNot } else { Method::Is };
    let args = values
        .iter()
        .enumerate()
        .filter(|(index, _)| mask == 0 || mask & (1 << index) != 0)
        .map(|(_, v)| Syntax::Scalar(v.clone()))
        .collect();
    m.call(method, args, &[value])
}

#[test]
fn all_ternary_functions_agree_on_full_image_and_inverse_membership() {
    // The input flag has three values. The outputs are 0, 1 and null.
    // Every function, input subset and target subset is represented.
    let mut m = Model::new(false, false);
    let rows = m.rows;
    let p = m.fields[0];
    let flag = [false.into(), true.into(), Datum::Null];
    let images = [0.into(), 1.into(), Datum::Null];
    let literals = [Some(0), Some(1), None].map(|value| m.number(value));
    let tests = [1, 2].map(|mask| membership(&mut m, p, &flag, mask));
    let domains = (0..8)
        .map(|mask| {
            let condition = membership(&mut m, p, &flag, mask);
            binary(&mut m, Method::Filter, rows, condition)
        })
        .collect::<Vec<_>>();
    for code in 0..27 {
        let indices = [code % 3, (code / 3) % 3, code / 9];
        let [a, b, fallback] = indices.map(|index| literals[index]);
        let f = m.case(&[(tests[0], a), (tests[1], b)], fallback);
        let answers = (0..8)
            .map(|mask| membership(&mut m, f, &images, mask))
            .collect::<Vec<_>>();
        for (domain_mask, domain) in domains.iter().enumerate() {
            let actual = m.save(case(domain, &[], &f));
            for (target_mask, predicate) in answers.iter().enumerate() {
                let fits = (0..3)
                    .all(|x| domain_mask & (1 << x) == 0 || target_mask & (1 << indices[x]) != 0);
                let mut target = Type::empty();
                for (index, literal) in literals.iter().enumerate() {
                    if target_mask & (1 << index) != 0 {
                        let StaticType::Literal(t) = &m.cells[literal].1.r#type else {
                            unreachable!()
                        };
                        target = target.join(t).unwrap();
                    }
                }
                let identity = format!("f={indices:?} A={domain_mask} T={target_mask}");
                let mut evaluator = Evaluator::new(&m.types).unwrap();
                let mut saved = Saved {
                    cells: &m.cells,
                    graph: &mut m.graph,
                };
                let (bound, decision, no_violation) = evaluator
                    .check_inference(*domain, f, &target, &mut saved)
                    .unwrap();
                assert_eq!(bound, *m.result(actual), "TypeOf {identity}");
                assert_eq!(
                    decision == crate::semantic_plan::domains::Decision::Proved,
                    fits,
                    "Fits {identity}"
                );
                assert_eq!(no_violation, fits, "InputsIn {identity}");
                let violates = m.save(case(domain, &[(*predicate, literals[0])], &literals[1]));
                assert_eq!(!m.contains(violates, &[Some(1)]), fits, "Pre {identity}");
            }
        }
    }
}

#[test]
fn either_finite_side_of_a_comparison_restricts_the_other() {
    let mut m = Model::new(false, false);
    let rows = m.rows;
    let item = super::super::setup().1;
    let number = m.types["Number"].clone();
    let pair = number
        .literal(&1.into())
        .unwrap()
        .join(&number.literal(&2.into()).unwrap())
        .unwrap();
    let [a, b] = ["a", "b"].map(|role| {
        super::super::application::field(&mut m.cells, &rows, &item, &pair, role, true, false)
    });
    let unknown = m.fields[3];
    let one = m.number(Some(1));
    let two = m.number(Some(2));
    let smaller = binary(&mut m, Method::Lt, a, b);
    let select_a = m.case(&[(smaller, a)], one);
    let select_b = m.case(&[(smaller, b)], two);
    assert!(m.is_exactly(select_a, &[Some(1)]), "{}", m.shown(select_a));
    assert!(m.is_exactly(select_b, &[Some(2)]), "{}", m.shown(select_b));
    for (left, right) in [(unknown, b), (b, unknown)] {
        let equal = binary(&mut m, Method::Eq, left, right);
        let narrowed = m.case(&[(equal, unknown)], one);
        assert!(
            m.is_exactly(narrowed, &[Some(1), Some(2)]),
            "{}",
            m.shown(narrowed)
        );
    }
}

#[test]
fn a_later_literal_restriction_crosses_a_proved_equality() {
    let mut m = Model::new(false, false);
    let rows = m.rows;
    let item = super::super::setup().1;
    let number = m.types["Number"].clone();
    let a = m.fields[3];
    let b = super::super::application::field(&mut m.cells, &rows, &item, &number, "b", true, false);
    let equal = binary(&mut m, Method::Eq, a, b);
    let a_is_one = m.call(Method::Is, vec![Syntax::Scalar(1.into())], &[a]);
    let both = binary(&mut m, Method::And, equal, a_is_one);
    let one = m.number(Some(1));
    let result = m.case(&[(both, b)], one);
    assert!(m.is_exactly(result, &[Some(1)]), "{}", m.shown(result));
}

fn optional_rows(m: &mut Model) -> CellId {
    let null = m.save(CellFormula {
        operation: Operation::Set(cell_operation::SetRecipe::Structural(m.types["Null"].clone())),
        inputs: vec![],
    });
    m.save(CellFormula {
        operation: Operation::OneOf,
        inputs: vec![CellInput::Cell(m.rows), CellInput::Cell(null)],
    })
}

#[test]
fn the_common_nullable_receiver_keeps_the_same_application_in_either_order() {
    let mut m = Model::new(false, false);
    let domain = optional_rows(&mut m);
    let present = m.call(Method::IsNot, vec![], &[domain]);
    let missing = m.call(Method::Is, vec![], &[domain]);
    let value = m.fields[3];
    let other = m.number(None);
    let plans = [(present, missing), (missing, present)].map(|(p, q)| {
        let condition = binary(&mut m, Method::Or, p, q);
        let result = m.save(case(&domain, &[(condition, value)], &other));
        let ty = m.result(result);
        assert!(m.types["Number"].subtype(ty).unwrap());
        assert!(m.types["Null"].subtype(ty).unwrap());
        let Value::Metric(plan) = &m.cells[&result].1.value else {
            unreachable!()
        };
        let printed = serde_json::to_string(&plan.expression).unwrap();
        assert!(printed.contains(&value.to_string()), "{printed}");
        printed
    });
    assert_eq!(plans[0], plans[1]);
}

#[test]
fn inverse_of_a_choice_keeps_null_and_the_first_non_null_operand_separate() {
    let mut m = Model::new(true, false);
    let [p, q, _, n] = m.fields;
    let [one, two, three, negative] = [1, 2, 3, -1].map(|v| m.number(Some(v)));
    let choice = m.call(
        Method::Choose,
        vec![Syntax::Input(1), Syntax::Input(2)],
        &[p, one, two],
    );
    let missing = m.call(Method::Is, vec![], &[choice]);
    let no_flag = m.call(Method::Is, vec![], &[p]);
    let flag_value = m.case(&[(no_flag, one), (p, two)], three);
    let observed = m.case(&[(missing, flag_value)], one);
    assert!(m.is_exactly(observed, &[Some(1)]), "{}", m.shown(observed));

    let fallback = binary(&mut m, Method::Coalesce, p, q);
    let when = binary(&mut m, Method::And, fallback, no_flag);
    let q_value = m.case(&[(q, one)], two);
    let observed = m.case(&[(when, q_value)], one);
    assert!(m.is_exactly(observed, &[Some(1)]), "{}", m.shown(observed));

    let mixed = m.case(&[(p, negative)], n);
    let positive = m.call(Method::Gt, vec![Syntax::Scalar(0.into())], &[mixed]);
    let p_value = m.case(&[(p, one)], two);
    let observed = m.case(&[(positive, p_value)], two);
    assert!(m.is_exactly(observed, &[Some(2)]), "{}", m.shown(observed));
}

#[test]
fn the_declared_image_keeps_null_and_partial_filters_keep_their_guard() {
    let mut m = Model::new(true, false);
    let flag = m.fields[0];
    let mut evaluator = Evaluator::new(&m.types).unwrap();
    let mut saved = Saved {
        cells: &m.cells,
        graph: &mut m.graph,
    };
    let (bound, nullable, source, value) = evaluator.declared_image(flag, &mut saved).unwrap();
    assert!(matches!(source, Source::Input(id) if id == flag));
    assert!(matches!(value, Expr::Input(id) if id == flag));
    assert!(nullable && m.types["Null"].subtype(&bound).unwrap());

    let item = super::super::setup().1;
    let domain = optional_rows(&mut m);
    let filtered = binary(&mut m, Method::Filter, domain, flag);
    let Value::Set {
        source: Some(Source::Filter { predicate, .. }),
        ..
    } = &m.cells[&filtered].1.value
    else {
        panic!("{:?}", m.cells[&filtered].1)
    };
    assert!(
        matches!(predicate, Expr::Node(node) if matches!(node.kind, ExpressionKind::Case { .. }))
    );
    let StaticType::Set(bound) = &m.cells[&filtered].1.r#type else {
        unreachable!()
    };
    assert!(bound.subtype(&item).unwrap());
    let [one, two] = [1, 2].map(|v| m.number(Some(v)));
    let report = m.save(case(&filtered, &[(flag, one)], &two));
    assert!(m.is_exactly(report, &[Some(1)]), "{}", m.shown(report));
}

#[test]
fn choose_adds_null_only_for_a_reachable_missing_condition() {
    let mut m = Model::new(true, false);
    let [p, _, required, _] = m.fields;
    let opposite = m.call(Method::Not, vec![], &[required]);
    let impossible = binary(&mut m, Method::And, required, opposite);
    let always_false = binary(&mut m, Method::And, p, impossible);
    let [one, two] = [1, 2].map(|v| m.number(Some(v)));
    let [first, second] = [always_false, p].map(|condition| {
        m.call(
            Method::Choose,
            vec![Syntax::Input(1), Syntax::Input(2)],
            &[condition, one, two],
        )
    });
    assert!(m.is_exactly(first, &[Some(2)]), "{}", m.shown(first));
    assert!(
        m.is_exactly(second, &[Some(1), Some(2), None]),
        "{}",
        m.shown(second)
    );
}

