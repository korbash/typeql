//! Facts connected through other metrics, `when`, a declaration domain or a
//! second reading path. Leaving out the assumptions a value does not depend
//! on must never lose such a connection.
use super::*;

/// The fields of `Model`, two conditional ones and the sets and metrics
/// that connect them.
pub(super) struct Linked {
    pub model: Model,
    /// `fee` when `p`, and `rate` when `n > 2`.
    fee: CellId,
    rate: CellId,
    /// `paid = rows:filter(p)` and a metric declared on it only.
    pub paid: CellId,
    net: CellId,
    flags: Vec<(CellId, Metric)>,
    numbers: Vec<(CellId, Metric)>,
}

fn boxed(metric: &Metric) -> Box<Metric> {
    Box::new(metric.clone())
}

fn number(value: i64) -> Metric {
    Metric::Constant(Fact::Int(value))
}

impl Linked {
    pub(super) fn new(whole: bool) -> Self {
        let mut model = Model::new(true, whole);
        let [p, q, r, n] = model.fields;
        let paid = model.call(Method::Filter, vec![Syntax::Input(1)], &[model.rows, p]);
        let large = model.call(Method::Gt, vec![Syntax::Scalar(2.into())], &[n]);
        let fee = Self::declare(&mut model, "fee", p);
        let rate = Self::declare(&mut model, "rate", large);
        let one = model.number(Some(1));
        let body = model.save(add(&fee, &one));
        let net = Self::formula(&mut model, paid, body);
        let flags = [p, q, r].into_iter().zip(["p", "q", "r"]).map(|(id, name)| (id, Metric::Field(name)));
        let mut linked = Self {
            flags: flags.collect(),
            numbers: vec![(n, Metric::Field("n")), (fee, Metric::Field("fee")), (rate, Metric::Field("rate"))],
            model, fee, rate, paid, net,
        };
        let net = linked.read(net);
        linked.numbers.push((net, Self::net_metric()));
        // The same fields published on `paid` are Null outside it.
        for (field, name) in [(q, "q"), (n, "n")] {
            let published = Self::formula(&mut linked.model, paid, field);
            let read = linked.read(published);
            let metric = Metric::On(Self::paid_set(), Box::new(Metric::Field(name)));
            if name == "q" { &mut linked.flags } else { &mut linked.numbers }.push((read, metric));
        }
        linked
    }

    fn declare(model: &mut Model, name: &str, when: CellId) -> CellId {
        let declared = model.save(CellFormula {
            operation: Operation::Set(cell_operation::SetRecipe::Structural(model.types["Number"].clone())),
            inputs: vec![],
        });
        model.save(CellFormula {
            operation: Operation::SourceField {
                key: crate::semantic_plan::identity::MetricDeclKey {
                    namespace: "demo".into(),
                    name: name.into(),
                    domain: model.rows,
                },
                fixture_identity: false,
                unique: false,
            },
            inputs: [model.rows, declared, when].map(CellInput::Cell).to_vec(),
        })
    }

    pub(super) fn formula(model: &mut Model, domain: CellId, body: CellId) -> CellId {
        model.save(CellFormula {
            operation: Operation::Formula { unique: false },
            inputs: vec![CellInput::Cell(domain), CellInput::Cell(body)],
        })
    }

    /// `rows.name` of a published metric.
    pub(super) fn read(&mut self, metric: CellId) -> CellId {
        self.model.save(CellFormula::application(self.model.rows, metric))
    }

    /// Publish an expression on all rows and read it by name.
    pub(super) fn named(&mut self, body: CellId) -> CellId {
        let rows = self.model.rows;
        let published = Self::formula(&mut self.model, rows, body);
        self.read(published)
    }

    fn paid_set() -> Set {
        Set::Filter(Box::new(Set::Carrier("Row")), Box::new(Metric::Field("p")))
    }

    fn net_metric() -> Metric {
        Metric::On(Self::paid_set(), Box::new(Metric::Add(Box::new(Metric::Field("fee")), Box::new(number(1)))))
    }

    pub(super) fn test(&mut self, method: Method, subject: CellId, value: Datum) -> CellId {
        self.model.call(method, vec![Syntax::Scalar(value)], &[subject])
    }

    pub(super) fn present(&mut self, subject: CellId) -> CellId {
        self.model.call(Method::IsNot, vec![], &[subject])
    }

    fn is_paid(&mut self) -> CellId {
        let inputs = [self.model.rows, self.paid];
        self.model.call(Method::Is, vec![Syntax::Input(1)], &inputs)
    }

    fn numbers<const N: usize>(&mut self, values: [i64; N]) -> [CellId; N] {
        values.map(|value| self.model.number(Some(value)))
    }

    #[track_caller]
    fn exactly(&self, id: CellId, values: &[Option<i64>]) {
        assert!(self.model.is_exactly(id, values), "{values:?}: {}", self.model.shown(id));
    }

    pub(super) fn condition(&mut self, random: &mut Random) -> (CellId, Metric) {
        let flag = self.flags[random.below(self.flags.len() as u64) as usize].clone();
        let value = self.numbers[random.below(self.numbers.len() as u64) as usize].clone();
        match random.below(12) {
            0..=2 => flag,
            3 => (self.model.call(Method::Not, vec![], &[flag.0]), Metric::Not(boxed(&flag.1))),
            4 => {
                let id = self.present(value.0);
                (id, Metric::Not(Box::new(Metric::Is(boxed(&value.1), Set::Values(vec![Fact::Null])))))
            }
            5 | 6 => {
                let bound = random.below(5) as i64;
                let (method, compare) = [
                    (Method::Gt, Compare::Gt), (Method::Gte, Compare::Gte), (Method::Lt, Compare::Lt),
                    (Method::Lte, Compare::Lte), (Method::Eq, Compare::Eq), (Method::Ne, Compare::Ne),
                ][random.below(6) as usize];
                let id = self.test(method, value.0, bound.into());
                (id, Metric::Compare(compare, boxed(&value.1), Box::new(number(bound))))
            }
            7 => {
                let literal = random.below(4) as i64;
                let id = self.test(Method::Is, value.0, literal.into());
                (id, Metric::Is(boxed(&value.1), Set::Values(vec![Fact::Int(literal)])))
            }
            8 => (self.is_paid(), Metric::Is(Box::new(Metric::This), Self::paid_set())),
            9 => {
                let inner = self.condition(random);
                (self.named(inner.0), inner.1)
            }
            _ => {
                let (left, right) = (self.condition(random), self.condition(random));
                let and = random.below(3) > 0;
                let method = if and { Method::And } else { Method::Or };
                let id = self.model.call(method, vec![Syntax::Input(1)], &[left.0, right.0]);
                let (left, right) = (Box::new(left.1), Box::new(right.1));
                (id, if and { Metric::And(left, right) } else { Metric::Or(left, right) })
            }
        }
    }

    pub(super) fn value(&mut self, random: &mut Random, depth: usize) -> (CellId, Metric) {
        match random.below(if depth == 0 { 4 } else { 10 }) {
            0 => {
                let value = random.below(4) as i64;
                (self.model.number(Some(value)), number(value))
            }
            1 => (self.model.number(None), Metric::Constant(Fact::Null)),
            2 => self.numbers[random.below(self.numbers.len() as u64) as usize].clone(),
            3 => {
                let value = self.numbers[random.below(self.numbers.len() as u64) as usize].clone();
                let one = self.model.number(Some(1));
                (self.model.save(add(&value.0, &one)), Metric::Add(boxed(&value.1), Box::new(number(1))))
            }
            4 => {
                let when = self.condition(random);
                let yes = self.case(random, depth - 1);
                let no = self.value(random, depth - 1);
                let id = self.model.call(
                    Method::Choose, vec![Syntax::Input(1), Syntax::Input(2)], &[when.0, yes.0, no.0],
                );
                (id, Metric::Choose(Box::new(when.1), Box::new(yes.1), Box::new(no.1)))
            }
            5 => {
                let inner = self.case(random, depth - 1);
                (self.named(inner.0), inner.1)
            }
            _ => self.case(random, depth - 1),
        }
    }

    fn case(&mut self, random: &mut Random, depth: usize) -> (CellId, Metric) {
        let mut cells = Vec::new();
        let mut branches = Vec::new();
        for _ in 0..1 + random.below(2) {
            let (when, value) = (self.condition(random), self.value(random, depth));
            cells.push((when.0, value.0));
            branches.push((when.1, value.1));
        }
        let default = self.value(random, depth);
        (self.model.case(&cells, default.0), Metric::Case(branches, Box::new(default.1)))
    }

    /// Metrics that connect the fields: a flag and a number chosen by others.
    fn link(&mut self, random: &mut Random) {
        let (when, yes, no) = (self.condition(random), self.condition(random), self.condition(random));
        let id = self.model.case(&[(when.0, yes.0)], no.0);
        self.flags.push((id, Metric::Case(vec![(when.1, yes.1)], Box::new(no.1))));
        let value = self.case(random, 0);
        let id = if random.below(2) == 0 { self.named(value.0) } else { value.0 };
        self.numbers.push((id, value.1));
    }
}

fn linked_world() -> World {
    let mut world = super::world();
    for row in world.carriers["Row"].clone() {
        let field = |name| world.fields.get(&(name, row.clone())).cloned().unwrap_or(Fact::Null);
        let fee = if field("p") == Fact::Bool(true) { Fact::Int(3) } else { Fact::Null };
        let rate = if matches!(field("n"), Fact::Int(3..)) { Fact::Int(2) } else { Fact::Null };
        world.fields.insert(("fee", row.clone()), fee);
        world.fields.insert(("rate", row), rate);
    }
    world
}

#[test]
fn a_filtered_read_never_reuses_another_branches_overridden_operand() {
    for exhaustive in [false, true] {
        let mut linked = Linked::new(exhaustive);
        let n = linked.model.fields[3];
        let paid_n = linked.numbers[4].0;
        let absent = linked.test(Method::Is, n, Datum::Null);
        let result = linked.model.case(&[(absent, paid_n)], paid_n);
        let expected = linked.model.types["Number"].union(&linked.model.types["Null"]).unwrap();
        let actual = linked.model.result(result);
        assert!(expected.subtype(actual).unwrap() && actual.subtype(&expected).unwrap());
    }
}

/// The same random model with projected and with whole contexts: every cell
/// has the same completed value, plan and diagnostics included, and no value
/// of any fact lies outside its type.
#[test]
fn connected_facts_are_typed_alike_with_projected_and_whole_contexts() {
    let world = linked_world();
    let (mut contexts, mut errors, mut kinds) = ([0, 0], 0, std::collections::BTreeMap::new());
    for seed in 1..=400_u64 {
        let [projected, whole] = [false, true].map(|whole| {
            let mut linked = Linked::new(whole);
            let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
            linked.link(&mut random);
            linked.link(&mut random);
            let (cell, metric) = linked.case(&mut random, 2);
            contexts[usize::from(whole)] += linked.model.contexts;
            (linked.model, cell, metric)
        });
        assert_eq!((projected.1, projected.0.cells.len()), (whole.1, whole.0.cells.len()), "seed {seed}");
        for (id, (formula, value)) in &projected.0.cells {
            let expected = &whole.0.cells[id].1;
            assert_eq!(
                (value.type_id(), crate::canonical::key(value).unwrap()),
                (expected.type_id(), crate::canonical::key(expected).unwrap()),
                "seed {seed}: {formula:?}\nprojected {value:?}\nwhole {expected:?}",
            );
        }
        let (model, cell, metric) = projected;
        if let Value::Error(cause) = &model.cells[&cell].1.value {
            errors += 1;
            *kinds.entry(cause.to_string()).or_insert(0) += 1;
            continue;
        }
        let mut values = world.carriers["Row"].iter().map(|row| match world.at(&metric, row) {
            Fact::Null => None,
            Fact::Int(n) => Some(n),
            other => panic!("not a number: {other:?}"),
        }).collect::<Vec<_>>();
        values.sort_unstable();
        values.dedup();
        assert!(model.contains(cell, &values), "seed {seed}: {metric:?}\n{values:?}\n{:?}", model.result(cell));
    }
    eprintln!("contexts {} projected, {} whole, {errors} diagnostics {kinds:?}", contexts[0], contexts[1]);
    assert!(contexts[0] < contexts[1]);
}

/// `state` is chosen by `p`, then by `q`. Knowing its value decides both,
/// also with an unrelated condition between the two tests.
#[test]
fn a_condition_known_through_an_intermediate_metric_reaches_the_value() {
    let mut linked = Linked::new(false);
    let [p, q, r, _] = linked.model.fields;
    let [one, two, three, four, five] = linked.numbers([1, 2, 3, 4, 5]);
    let state = linked.model.case(&[(p, one), (q, two)], three);
    let second = linked.test(Method::Is, state, 2.into());
    let by_p = linked.model.case(&[(p, four)], five);
    let by_q = linked.model.case(&[(q, four)], five);
    for (value, expected) in [(by_p, 5), (by_q, 4)] {
        let between = linked.model.case(&[(r, value)], three);
        let outer = linked.model.case(&[(second, between)], one);
        linked.exactly(outer, &[Some(1), Some(3), Some(expected)]);
        let outer = linked.model.case(&[(r, value)], three);
        let outer = linked.model.case(&[(second, outer)], one);
        linked.exactly(outer, &[Some(1), Some(3), Some(expected)]);
    }
}

/// `fee` exists only when `p` is TRUE (§3.2, rule 7), whichever of them is
/// tested and whichever is read below.
#[test]
fn a_present_conditional_field_proves_its_condition_in_a_branch() {
    let mut linked = Linked::new(false);
    let [p, _, r, n] = linked.model.fields;
    let [one, two, three] = linked.numbers([1, 2, 3]);
    let (fee, rate) = (linked.fee, linked.rate);
    let (present, positive) = (linked.present(fee), linked.test(Method::Gt, fee, 0.into()));
    let by_p = linked.model.case(&[(p, one)], two);
    let inner = linked.model.case(&[(r, by_p)], one);
    for when in [present, positive] {
        let outer = linked.model.case(&[(when, inner)], three);
        linked.exactly(outer, &[Some(1), Some(3)]);
    }
    // The condition of `rate` is a range of `n`.
    let known = linked.present(rate);
    let small = linked.test(Method::Lt, n, 1.into());
    let by_n = linked.model.case(&[(small, two)], one);
    let outer = linked.model.case(&[(known, by_n)], three);
    linked.exactly(outer, &[Some(1), Some(3)]);
    // And the other way round: a true `when` makes the field present.
    let missing = linked.test(Method::Is, fee, Datum::Null);
    let by_fee = linked.model.case(&[(missing, two)], one);
    let outer = linked.model.case(&[(p, by_fee)], three);
    linked.exactly(outer, &[Some(1), Some(3)]);
}

/// `x:is(paid)` is `p` on the same fact, in both directions, and a metric
/// declared on `paid` applies there without Null.
#[test]
fn a_declaration_domain_and_its_predicate_decide_each_other() {
    let mut linked = Linked::new(false);
    let [p, _, r, _] = linked.model.fields;
    let [one, two, three] = linked.numbers([1, 2, 3]);
    let is_paid = linked.is_paid();
    for (known, read) in [(p, is_paid), (is_paid, p)] {
        let value = linked.model.case(&[(read, one)], two);
        let value = linked.model.case(&[(r, value)], one);
        let outer = linked.model.case(&[(known, value)], three);
        linked.exactly(outer, &[Some(1), Some(3)]);
    }
    let net = linked.net;
    let net = linked.read(net);
    let missing = linked.test(Method::Is, net, Datum::Null);
    let value = linked.model.case(&[(missing, one)], two);
    for known in [p, is_paid] {
        let outer = linked.model.case(&[(known, value)], three);
        linked.exactly(outer, &[Some(2), Some(3)]);
    }
}

/// A field read directly, by a published name and by a name of that name is
/// one subject (§3.2), whichever spelling is tested and whichever is read.
#[test]
fn every_reading_path_of_one_metric_is_the_same_subject() {
    let mut linked = Linked::new(false);
    let [_, q, r, n] = linked.model.fields;
    let [one, two, three] = linked.numbers([1, 2, 3]);
    let paths = |linked: &mut Linked, base| {
        let first = linked.named(base);
        let second = linked.named(first);
        [base, first, second]
    };
    let flags = paths(&mut linked, q);
    let amounts = paths(&mut linked, n);
    for tested in 0..3 {
        for read in 0..3 {
            let value = linked.model.case(&[(flags[read], one)], two);
            let value = linked.model.case(&[(r, value)], one);
            let outer = linked.model.case(&[(flags[tested], value)], three);
            assert!(
                linked.model.is_exactly(outer, &[Some(1), Some(3)]),
                "flag {tested} {read}: {}", linked.model.shown(outer),
            );
            let above = linked.test(Method::Gt, amounts[tested], 5.into());
            let below = linked.test(Method::Lt, amounts[read], 5.into());
            let value = linked.model.case(&[(below, two)], one);
            let outer = linked.model.case(&[(above, value)], three);
            assert!(
                linked.model.is_exactly(outer, &[Some(1), Some(3)]),
                "range {tested} {read}: {}", linked.model.shown(outer),
            );
        }
    }
}

/// A case on a subset of the receiver is read on the same fact, so what the
/// enclosing case knows holds inside it, also when `choose` lies between.
#[test]
fn a_case_on_a_subset_of_the_receiver_keeps_the_enclosing_facts() {
    let mut linked = Linked::new(false);
    let [_, q, r, n] = linked.model.fields;
    let [one, two, three] = linked.numbers([1, 2, 3]);
    let small = linked.test(Method::Lt, n, 2.into());
    let large = linked.test(Method::Gt, n, 5.into());
    let is_paid = linked.is_paid();
    let paid = linked.paid;
    for (outer, inner) in [(q, q), (large, small)] {
        let (yes, no) = if outer == inner { (one, two) } else { (two, one) };
        let body = linked.model.save(super::case(&paid, &[(inner, yes)], &no));
        let published = Linked::formula(&mut linked.model, paid, body);
        let on_paid = linked.read(published);
        let known = linked.model.case(&[(outer, on_paid)], three);
        let known = linked.model.case(&[(is_paid, known)], three);
        linked.exactly(known, &[Some(1), Some(3)]);
        let chosen = linked.model.call(
            Method::Choose, vec![Syntax::Input(1), Syntax::Input(2)], &[r, on_paid, three],
        );
        let known = linked.model.case(&[(outer, chosen)], three);
        let known = linked.model.case(&[(is_paid, known)], three);
        linked.exactly(known, &[Some(1), Some(3)]);
    }
}

/// The key of a current user is a known key (§4.4). A test of one of the
/// two sets decides the other on the same reference and says nothing about
/// another reference.
#[test]
fn a_current_reference_is_known_and_an_unknown_one_is_not_current() {
    let mut linked = Linked::new(false);
    let model = &mut linked.model;
    let history = History::new(model);
    let known = model.save(crate::history::recipe(Operation::KnownKeys, [history.states]));
    let current = model.save(crate::history::recipe(Operation::Current, [history.states]));
    let StaticType::Set(users) = model.cells[&known].1.r#type.clone() else {
        panic!("{:?}", model.cells[&known].1)
    };
    let optional = users.union(&model.types["Null"]).unwrap();
    let (rows, item) = (model.rows, super::super::setup().1);
    let mut reference = |name| {
        super::super::application::field(&mut model.cells, &rows, &item, &optional, name, false, true)
    };
    let (buyer, seller) = (reference("buyer"), reference("seller"));
    let [one, two, three] = linked.numbers([1, 2, 3]);
    let r = linked.model.fields[2];
    let is = |linked: &mut Linked, method, value, set| linked.model.call(method, vec![Syntax::Input(1)], &[value, set]);
    let (buyer_current, buyer_known) = (is(&mut linked, Method::Is, buyer, current), is(&mut linked, Method::Is, buyer, known));
    let (seller_known, buyer_unknown) = (is(&mut linked, Method::Is, seller, known), is(&mut linked, Method::IsNot, buyer, known));
    for (when, then, possible) in [
        (buyer_current, buyer_known, [true, false]),
        (buyer_known, buyer_current, [true, true]),
        (buyer_unknown, buyer_current, [false, true]),
        (buyer_current, seller_known, [true, true]),
    ] {
        let inner = linked.model.case(&[(then, one)], two);
        let inner = linked.model.case(&[(r, inner)], three);
        let outer = linked.model.case(&[(when, inner)], three);
        let mut values = Vec::new();
        for (value, possible) in [1, 2].into_iter().zip(possible) {
            values.extend(possible.then_some(Some(value)));
        }
        values.push(Some(3));
        linked.exactly(outer, &values);
    }
}

/// A named flag chosen by `case` is TRUE only on the paths that give TRUE
/// (§3.2, rules 1 and 6).
#[test]
fn a_named_flag_chosen_by_another_condition_decides_that_condition() {
    let mut linked = Linked::new(false);
    let [p, q, r, _] = linked.model.fields;
    let [one, two, three] = linked.numbers([1, 2, 3]);
    let no = {
        let mut evaluator = Evaluator::new(&linked.model.types).unwrap();
        literal(&mut evaluator, &mut linked.model.cells, json!(false))
    };
    let flag = linked.model.case(&[(p, q)], no);
    let flag = linked.named(flag);
    let inner = linked.model.case(&[(p, one)], two);
    let inner = linked.model.case(&[(r, inner)], one);
    let outer = linked.model.case(&[(flag, inner)], three);
    linked.exactly(outer, &[Some(1), Some(3)]);
}

/// Ranges and finite values of one subject restrict each other (§3.2,
/// rule 3): a chosen number above a bound keeps the literals above it, and
/// what is left of a rejected range is a single point.
#[test]
fn a_range_and_the_values_of_its_subject_decide_each_other() {
    let mut linked = Linked::new(false);
    let [p, q, _, _] = linked.model.fields;
    let [one, two, three] = linked.numbers([1, 2, 3]);
    let state = linked.model.case(&[(p, one), (q, two)], three);
    let above = linked.test(Method::Gt, state, 1.into());
    let outer = linked.model.case(&[(above, state)], three);
    linked.exactly(outer, &[Some(2), Some(3)]);
    let last = linked.test(Method::Eq, state, 3.into());
    let inner = linked.model.case(&[(last, one)], two);
    let highest = linked.test(Method::Gte, state, 3.into());
    let outer = linked.model.case(&[(highest, inner)], three);
    linked.exactly(outer, &[Some(1), Some(3)]);

    let mut model = Model::new(false, false);
    let n = model.fields[3];
    let mut test = |method, bound: i64| model.call(method, vec![Syntax::Scalar(bound.into())], &[n]);
    let (below, above, point, from) =
        (test(Method::Lt, 5), test(Method::Gt, 5), test(Method::Eq, 5), test(Method::Gte, 5));
    let [one, two, three, null] = [Some(1), Some(2), Some(3), None].map(|value| model.number(value));
    // The gap at 5 of (-inf,5) and (5,inf) is closed by the point itself.
    let all = model.case(&[(below, one), (above, two), (point, three)], null);
    assert!(model.is_exactly(all, &[Some(1), Some(2), Some(3)]), "{}", model.shown(all));
    // None of the inner tests is decided by the outer one alone.
    let inner = model.case(&[(above, one), (point, two)], null);
    let outer = model.case(&[(from, inner)], three);
    assert!(model.is_exactly(outer, &[Some(1), Some(2), Some(3)]), "{}", model.shown(outer));
}

/// A rejected `n:ne(v)` leaves the literal `v`, which decides orderings of
/// the same number, and an accepted one removes a closed end of a range.
#[test]
fn a_rejected_inequality_leaves_the_literal() {
    let mut model = Model::new(false, false);
    let [_, _, r, n] = model.fields;
    let [one, two, three] = [1, 2, 3].map(|value| model.number(Some(value)));
    let other = model.call(Method::Ne, vec![Syntax::Scalar(12.into())], &[n]);
    let below = model.call(Method::Lt, vec![Syntax::Scalar(2.into())], &[n]);
    let inner = model.case(&[(below, two)], one);
    let inner = model.case(&[(r, inner)], one);
    let outer = model.case(&[(other, three)], inner);
    assert!(model.is_exactly(outer, &[Some(1), Some(3)]), "{}", model.shown(outer));
}

/// Inference of connected facts stopped at any step reports the limit and
/// publishes nothing. What it left beside the saved cells is complete: a
/// run on the same graph gives the value of a clean build.
#[test]
fn stopped_inference_of_connected_facts_leaves_no_partial_evidence() {
    let mut linked = Linked::new(false);
    let [p, _, r, _] = linked.model.fields;
    let [one, two, three] = linked.numbers([1, 2, 3]);
    let net = linked.net;
    let net = linked.read(net);
    let missing = linked.test(Method::Is, net, Datum::Null);
    let inner = linked.model.case(&[(missing, one)], two);
    let inner = linked.model.case(&[(r, inner)], three);
    let formula = case(&linked.model.rows, &[(p, inner)], &three);
    let Linked { model, .. } = linked;
    let run = |graph: &mut BTreeMap<_, _>, steps| crate::interrupt::cancel_after(steps, || {
        let saved = Saved { cells: &model.cells, graph };
        let mut evaluator = Evaluator::new(&model.types).unwrap();
        crate::cell_evaluation::evaluate(&mut evaluator, &formula, saved)
    });
    let clean = run(&mut BTreeMap::new(), usize::MAX).unwrap();
    assert!(!matches!(clean.value, Value::Error(_)));
    let expected = crate::canonical::key(&clean).unwrap();
    let mut kept = BTreeMap::new();
    let mut stopped = 0;
    for steps in 0.. {
        let mut fresh = BTreeMap::new();
        let outcomes = [run(&mut fresh, steps), run(&mut kept, steps)];
        let done = outcomes.iter().all(|outcome| outcome.is_ok());
        for outcome in outcomes {
            match outcome {
                Ok(value) => assert_eq!(crate::canonical::key(&value).unwrap(), expected, "{steps} steps"),
                Err(error) => assert_eq!(error.code(), "resource-limit", "{error}"),
            }
        }
        let again = run(&mut fresh, usize::MAX).unwrap();
        assert_eq!(crate::canonical::key(&again).unwrap(), expected, "again after {steps} steps");
        if done {
            break;
        }
        stopped += 1;
    }
    assert!(stopped > 10, "only {stopped} stopping points");
}

/// Assumptions about other subjects are no part of a stored type.
#[test]
fn an_unrelated_condition_leaves_the_stored_type_of_a_value() {
    let mut linked = Linked::new(false);
    let [p, q, r, _] = linked.model.fields;
    let [one, two, _] = linked.numbers([1, 2, 3]);
    let value = linked.model.case(&[(q, one)], two);
    let expected = linked.model.result(value).identity();
    for when in [r, p] {
        let outer = linked.model.case(&[(when, value)], value);
        assert_eq!(linked.model.result(outer).identity(), expected);
    }
}

/// A history of `User` with one live version, errors and deletions.
struct History {
    states: CellId,
    live: CellId,
    error: CellId,
    deleted: CellId,
}

impl History {
    pub(super) fn new(model: &mut Model) -> Self {
        use crate::semantic_plan::identity::{MetricDeclKey, NominalDeclKey};
        let ty = |model: &mut Model, name: &str| model.save(CellFormula {
            operation: Operation::Set(cell_operation::SetRecipe::Structural(model.types[name].clone())),
            inputs: vec![],
        });
        let recipe = |operation, inputs: &[CellId]| crate::history::recipe(operation, inputs.iter().copied());
        let (text, integer) = (ty(model, "String"), ty(model, "Integer"));
        let family = NominalDeclKey { namespace: "demo".into(), name: "User".into() };
        let family = model.save(recipe(Operation::HistoryFamily(family), &[text, integer]));
        let [live, error, deleted] = [Some(1), Some(crate::history::ERROR), None]
            .map(|label| model.save(recipe(Operation::HistoryBranch(label), &[family])));
        let [name, reason] = [("name", live), ("reason", error)].map(|(name, domain)| model.save(CellFormula {
            operation: Operation::SourceField {
                key: MetricDeclKey { namespace: "demo".into(), name: name.into(), domain },
                fixture_identity: false,
                unique: false,
            },
            inputs: vec![CellInput::Cell(domain), CellInput::Cell(text)],
        }));
        let states = model.save(recipe(Operation::History, &[family, live, error, deleted, name, reason]));
        Self { states, live, error, deleted }
    }
}

/// The branches of a history are its disjoint parts, the error and deleted
/// ones included, and a field exists exactly on the version declaring it.
#[test]
fn history_branches_decide_each_other_and_their_fields() {
    let mut linked = Linked::new(false);
    let [one, two, three] = linked.numbers([1, 2, 3]);
    let null = linked.model.number(None);
    let model = &mut linked.model;
    let History { states, live, error, deleted } = History::new(model);
    let parts = [live, error, deleted];
    let is = parts.map(|part| model.call(Method::Is, vec![Syntax::Input(1)], &[states, part]));
    let choose = |model: &mut Model, pairs: &[(CellId, CellId)], default| model.save(case(&states, pairs, &default));
    for order in [[0, 1, 2], [2, 0, 1], [1, 2, 0]] {
        let all = choose(model, &order.map(|i| (is[i], [one, two, three][i])), null);
        assert!(model.is_exactly(all, &[Some(1), Some(2), Some(3)]), "{}", model.shown(all));
        let rest = choose(model, &[(is[order[0]], one), (is[order[1]], two)], null);
        assert!(model.is_exactly(rest, &[Some(1), Some(2), None]), "{}", model.shown(rest));
        let inner = choose(model, &[(is[order[1]], one)], two);
        let outer = choose(model, &[(is[order[0]], inner)], three);
        assert!(model.is_exactly(outer, &[Some(2), Some(3)]), "{}", model.shown(outer));
    }
    let field = |model: &mut Model, name| model.save(crate::history::field(states, name));
    let (name, reason) = (field(model, "name"), field(model, "reason"));
    let missing = [name, reason].map(|field| model.call(Method::Is, vec![Syntax::Scalar(Datum::Null)], &[field]));
    // The version tag selects the branch (§3.2, rule 7): a live state, an
    // error and a deleted one, which has no version.
    let version = field(model, "version");
    let tags = [Datum::from(1), crate::history::ERROR.into(), Datum::Null]
        .map(|tag| model.call(Method::Is, vec![Syntax::Scalar(tag)], &[version]));
    for (tag, absent) in tags.into_iter().zip([[false, true], [true, false], [true, true]]) {
        for (missing, absent) in missing.into_iter().zip(absent) {
            let inner = choose(model, &[(missing, one)], two);
            let outer = choose(model, &[(tag, inner)], three);
            let expected = [Some(if absent { 1 } else { 2 }), Some(3)];
            assert!(model.is_exactly(outer, &expected), "{absent}: {}", model.shown(outer));
        }
    }
}

/// The members of a `one_of` receiver are disjoint parts of one fact.
#[test]
fn members_of_a_union_receiver_decide_each_other_and_their_fields() {
    let mut linked = Linked::new(false);
    let r = linked.model.fields[2];
    let [one, two, three] = linked.numbers([1, 2, 3]);
    let (rows, paid) = (linked.model.rows, linked.paid);
    let null = linked.model.number(None);
    let model = &mut linked.model;
    let others = {
        let dtype = other();
        let set = SetPlan::Static(dtype.clone());
        let source = Some(Source::Nominal { domain: dtype.clone() });
        let formula = CellFormula {
            operation: Operation::Dimension {
                declaration: crate::semantic_plan::identity::NominalDeclKey { namespace: "demo".into(), name: "Other".into() },
            },
            inputs: vec![],
        };
        let value = Completed::new(Value::Set { plan: set, source }, StaticType::Set(dtype)).unwrap();
        insert(&mut model.cells, formula, value)
    };
    for (first, whole) in [(rows, true), (paid, false)] {
        let union = model.save(crate::history::recipe(Operation::OneOf, [first, others]));
        let choose = |model: &mut Model, pairs: &[(CellId, CellId)], default| model.save(case(&union, pairs, &default));
        let [is_first, is_other] = [first, others]
            .map(|part| model.call(Method::Is, vec![Syntax::Input(1)], &[union, part]));
        for pairs in [[(is_first, one), (is_other, two)], [(is_other, two), (is_first, one)]] {
            let all = choose(model, &pairs, null);
            assert!(model.is_exactly(all, &[Some(1), Some(2)]), "{whole}: {}", model.shown(all));
            let inner = choose(model, &[(pairs[1].0, one)], two);
            let outer = choose(model, &[(pairs[0].0, inner)], three);
            assert!(model.is_exactly(outer, &[Some(2), Some(3)]), "{whole}: {}", model.shown(outer));
        }
        // `r` is total on the first member.
        let missing = model.call(Method::Is, vec![Syntax::Scalar(Datum::Null)], &[r]);
        let inner = choose(model, &[(missing, one)], two);
        let outer = choose(model, &[(is_first, inner)], three);
        assert!(model.is_exactly(outer, &[Some(2), Some(3)]), "{whole}: {}", model.shown(outer));
    }
}

fn other() -> Type {
    use crate::semantic_plan::identity::{BaseIdentity, NominalDeclKey};
    Type::Base(BaseIdentity::Declared(NominalDeclKey { namespace: "demo".into(), name: "Other".into() }))
}

/// A metric published on a subset is Null outside it: it is no second name
/// of the original there, whether read by name or used directly.
#[test]
fn a_publication_on_a_subset_is_not_the_original_on_the_whole() {
    let mut linked = Linked::new(false);
    let [p, q, _, n] = linked.model.fields;
    let [one, two, three] = linked.numbers([1, 2, 3]);
    let paid = linked.paid;
    let [flag, amount] = [q, n].map(|field| Linked::formula(&mut linked.model, paid, field));
    for named in [false, true] {
        let [flag, amount] = [flag, amount].map(|metric| if named { linked.read(metric) } else { metric });
        // TRUE on the subset is TRUE of the original. A guarded read is a
        // subject of its own, so its type stays wider.
        let inner = linked.model.case(&[(q, one)], two);
        let outer = linked.model.case(&[(flag, inner)], three);
        assert!(linked.model.contains(outer, &[Some(1), Some(3)]));
        assert!(named || linked.model.is_exactly(outer, &[Some(1), Some(3)]), "{}", linked.model.shown(outer));
        // The original says nothing about the subset.
        let inner = linked.model.case(&[(flag, one)], two);
        let outer = linked.model.case(&[(q, inner)], three);
        linked.exactly(outer, &[Some(1), Some(2), Some(3)]);
        // Except where the fact is known to be in it.
        let outer = linked.model.case(&[(p, outer)], three);
        linked.exactly(outer, &[Some(1), Some(3)]);
        // A rejected publication says nothing about the original.
        let after = linked.model.case(&[(flag, three), (q, one)], two);
        linked.exactly(after, &[Some(1), Some(2), Some(3)]);
        let above = linked.test(Method::Gt, amount, 5.into());
        let original = linked.test(Method::Gt, n, 5.into());
        let after = linked.model.case(&[(above, three), (original, one)], two);
        linked.exactly(after, &[Some(1), Some(2), Some(3)]);
        let below = linked.test(Method::Lt, n, 5.into());
        let inner = linked.model.case(&[(below, one)], two);
        let outer = linked.model.case(&[(above, inner)], three);
        assert!(linked.model.contains(outer, &[Some(2), Some(3)]));
        assert!(named || linked.model.is_exactly(outer, &[Some(2), Some(3)]), "{}", linked.model.shown(outer));
    }
}

/// `value` is another row or a fact of another base. What is known about
/// the referenced row is not known about the row that refers to it.
#[test]
fn a_population_of_a_self_reference_is_not_one_of_the_current_fact() {
    let mut linked = Linked::new(false);
    let is_paid = linked.is_paid();
    let paid = linked.paid;
    let model = &mut linked.model;
    let n = model.fields[3];
    let above = model.call(Method::Gt, vec![Syntax::Scalar(2.into())], &[n]);
    let large = model.call(Method::Filter, vec![Syntax::Input(1)], &[model.rows, above]);
    let (rows, item) = (model.rows, super::super::setup().1);
    let previous = super::super::application::field(&mut model.cells, &rows, &item, &item, "previous", false, false);
    let elsewhere = super::super::application::field(&mut model.cells, &rows, &item, &other(), "elsewhere", false, false);
    let null = model.number(None);
    let refined = |model: &mut Model, value, sets: &[CellId], matched: bool| {
        let mut inputs = vec![value];
        for set in sets {
            inputs.push(model.call(Method::Is, vec![Syntax::Input(1)], &[value, *set]));
        }
        let id = model.save(crate::history::recipe(Operation::Refine(vec![matched; sets.len()]), inputs));
        item.subtype(model.result(id)).unwrap()
    };
    // A paid row can refer to an unpaid one.
    let value = model.case(&[(is_paid, previous)], elsewhere);
    assert!(refined(model, value, &[paid], false));
    // An unpaid row can refer to a paid and large one.
    let value = model.case(&[(is_paid, null)], previous);
    assert!(refined(model, value, &[paid, large], true));
}
