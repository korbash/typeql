//! Definitions of the language on small finite worlds.
//!
//! A set is enumerated and a metric is a function called on one fact. There
//! are no plans, types, joins or rewrites here, and nothing is imported from
//! the engine, so the answers do not depend on the code they check. Facts are
//! compared by their system ID. Only the constructions used by differential
//! tests are defined.
#![allow(dead_code)]
use std::collections::{BTreeMap, BTreeSet};

/// A fact or a value. A nominal fact is its carrier and flat key, so equal
/// keys of two carriers differ and one fact in two sets is counted once.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Value {
    Null,
    Unit,
    Bool(bool),
    Int(i64),
    Text(String),
    /// An exact average, in lowest terms.
    Ratio(i64, i64),
    Fact(&'static str, Vec<Value>),
    Tuple(Vec<Value>),
}
use Value::*;

pub fn fact(carrier: &'static str, key: i64) -> Value {
    Fact(carrier, vec![Int(key)])
}
pub fn text(value: &str) -> Value {
    Text(value.into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compare {
    Eq,
    Ne,
    Lt,
    Lte,
    Gt,
    Gte,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reduction {
    Sum,
    Count,
    Uniq,
    Avg,
    Min,
    Max,
}

#[derive(Clone, Debug)]
pub enum Set {
    /// Every fact of an independently declared base on this snapshot.
    Carrier(&'static str),
    Unit,
    Values(Vec<Value>),
    Union(Vec<Set>),
    Intersect(Box<Set>, Box<Set>),
    Minus(Box<Set>, Box<Set>),
    Filter(Box<Set>, Box<Metric>),
    Defined(Box<Set>, Box<Metric>),
    Image(Box<Set>, Box<Metric>),
}

#[derive(Clone, Debug)]
pub enum Metric {
    /// The receiver itself.
    This,
    Constant(Value),
    /// A declared base property.
    Field(&'static str),
    /// One component of the local key, counted from one.
    KeyPart(usize),
    /// A formula published on its own domain. It is null elsewhere.
    On(Set, Box<Metric>),
    /// `then` on the fact selected by the first metric.
    Path(Box<Metric>, Box<Metric>),
    Tuple(Vec<Metric>),
    Role(Box<Metric>, usize),
    Add(Box<Metric>, Box<Metric>),
    Multiply(Box<Metric>, Box<Metric>),
    Compare(Compare, Box<Metric>, Box<Metric>),
    And(Box<Metric>, Box<Metric>),
    Or(Box<Metric>, Box<Metric>),
    Not(Box<Metric>),
    /// Membership is a check and answers for null as well.
    Is(Box<Metric>, Set),
    Coalesce(Box<Metric>, Box<Metric>),
    /// The first branch whose condition is true. A missing default is null.
    Case(Vec<(Metric, Metric)>, Box<Metric>),
    /// `true`, `false` and null of the condition have separate outcomes.
    Choose(Box<Metric>, Box<Metric>, Box<Metric>),
    /// The receiver is the group. Facts with a null key belong to no group.
    Aggregate {
        reduction: Reduction,
        source: Set,
        value: Box<Metric>,
        by: Box<Metric>,
    },
    /// The unique fact of the set with this value.
    Inverse(Set, Box<Metric>, Box<Metric>),
}

/// One snapshot: the facts of each base and their stored properties.
#[derive(Clone, Debug, Default)]
pub struct World {
    pub carriers: BTreeMap<&'static str, BTreeSet<Value>>,
    pub fields: BTreeMap<(&'static str, Value), Value>,
}

impl World {
    pub fn insert(&mut self, fact: Value, fields: &[(&'static str, Value)]) {
        let Fact(carrier, _) = &fact else { panic!("only a base is stored") };
        assert!(self.carriers.entry(carrier).or_default().insert(fact.clone()), "repeated {fact:?}");
        for (name, value) in fields {
            self.fields.insert((name, fact.clone()), value.clone());
        }
    }

    pub fn set(&self, set: &Set) -> BTreeSet<Value> {
        match set {
            Set::Carrier(name) => self.carriers.get(name).cloned().unwrap_or_default(),
            Set::Unit => [Unit].into(),
            Set::Values(values) => values.iter().cloned().collect(),
            Set::Union(parts) => parts.iter().flat_map(|part| self.set(part)).collect(),
            Set::Intersect(a, b) => &self.set(a) & &self.set(b),
            Set::Minus(a, b) => &self.set(a) - &self.set(b),
            Set::Filter(base, test) => {
                self.set(base).into_iter().filter(|x| self.at(test, x) == Bool(true)).collect()
            }
            Set::Defined(base, value) => {
                self.set(base).into_iter().filter(|x| self.at(value, x) != Null).collect()
            }
            Set::Image(base, value) => {
                self.set(base).iter().map(|x| self.at(value, x)).filter(|y| *y != Null).collect()
            }
        }
    }

    pub fn at(&self, metric: &Metric, x: &Value) -> Value {
        // A publication restricts the argument before the body is evaluated.
        // Inside it each operation handles null according to its own rule.
        match metric {
            Metric::This => x.clone(),
            Metric::Constant(value) => value.clone(),
            Metric::Is(value, set) => Bool(self.set(set).contains(&self.at(value, x))),
            Metric::Coalesce(a, b) => {
                let value = self.at(a, x);
                if value == Null { self.at(b, x) } else { value }
            }
            Metric::Field(name) => self.fields.get(&(*name, x.clone())).cloned().unwrap_or(Null),
            Metric::KeyPart(n) => match x {
                Null => Null,
                Fact(_, key) => key[n - 1].clone(),
                other => panic!("no local key in {other:?}"),
            },
            Metric::On(domain, body) => {
                if self.set(domain).contains(x) { self.at(body, x) } else { Null }
            }
            Metric::Path(first, then) => self.at(then, &self.at(first, x)),
            Metric::Tuple(roles) => Tuple(roles.iter().map(|role| self.at(role, x)).collect()),
            Metric::Role(value, n) => match self.at(value, x) {
                Null => Null,
                Tuple(values) => values[n - 1].clone(),
                other => panic!("no roles in {other:?}"),
            },
            Metric::Add(a, b) => self.numbers(a, b, x, |a, b| a + b),
            Metric::Multiply(a, b) => self.numbers(a, b, x, |a, b| a * b),
            Metric::Compare(op, a, b) => {
                let (a, b) = (self.at(a, x), self.at(b, x));
                if a == Null || b == Null {
                    return Null;
                }
                Bool(match op {
                    Compare::Eq => a == b,
                    Compare::Ne => a != b,
                    Compare::Lt => a < b,
                    Compare::Lte => a <= b,
                    Compare::Gt => a > b,
                    Compare::Gte => a >= b,
                })
            }
            Metric::And(a, b) => match (self.at(a, x), self.at(b, x)) {
                (Bool(false), _) | (_, Bool(false)) => Bool(false),
                (Bool(true), Bool(true)) => Bool(true),
                _ => Null,
            },
            Metric::Or(a, b) => match (self.at(a, x), self.at(b, x)) {
                (Bool(true), _) | (_, Bool(true)) => Bool(true),
                (Bool(false), Bool(false)) => Bool(false),
                _ => Null,
            },
            Metric::Not(a) => match self.at(a, x) {
                Bool(value) => Bool(!value),
                _ => Null,
            },
            Metric::Case(branches, default) => {
                let chosen = branches.iter().find(|(test, _)| self.at(test, x) == Bool(true));
                self.at(chosen.map_or(default, |(_, value)| value), x)
            }
            Metric::Choose(test, yes, no) => match self.at(test, x) {
                Bool(true) => self.at(yes, x),
                Bool(false) => self.at(no, x),
                _ => Null,
            },
            Metric::Aggregate { .. } if *x == Null => Null,
            Metric::Aggregate { reduction, source, value, by } => {
                let observed = self
                    .set(source)
                    .iter()
                    .filter(|fact| self.at(by, fact) == *x)
                    .map(|fact| self.at(value, fact))
                    .filter(|value| *value != Null)
                    .collect::<Vec<_>>();
                reduce(*reduction, observed)
            }
            Metric::Inverse(set, key, value) => {
                let value = self.at(value, x);
                if value == Null {
                    return Null;
                }
                let found =
                    self.set(set).into_iter().filter(|y| self.at(key, y) == value).collect::<Vec<_>>();
                assert!(found.len() < 2, "the inverse of {value:?} is not unique: {found:?}");
                found.into_iter().next().unwrap_or(Null)
            }
        }
    }

    fn numbers(&self, a: &Metric, b: &Metric, x: &Value, op: impl Fn(i64, i64) -> i64) -> Value {
        match (self.at(a, x), self.at(b, x)) {
            (Null, _) | (_, Null) => Null,
            (Int(a), Int(b)) => Int(op(a, b)),
            other => panic!("not numbers: {other:?}"),
        }
    }

    /// The rows of a report: one per fact, each with its columns.
    pub fn rows(&self, set: &Set, columns: &[Metric]) -> Vec<Vec<Value>> {
        self.set(set).iter().map(|x| columns.iter().map(|column| self.at(column, x)).collect()).collect()
    }
}

fn reduce(reduction: Reduction, observed: Vec<Value>) -> Value {
    if observed.is_empty() {
        return Null;
    }
    let count = observed.len() as i64;
    let sum = || {
        observed
            .iter()
            .map(|value| match value {
                Int(n) => *n,
                other => panic!("not a number: {other:?}"),
            })
            .sum::<i64>()
    };
    match reduction {
        Reduction::Sum => Int(sum()),
        Reduction::Count => Int(count),
        Reduction::Uniq => Int(observed.iter().collect::<BTreeSet<_>>().len() as i64),
        Reduction::Min => observed.into_iter().min().unwrap(),
        Reduction::Max => observed.into_iter().max().unwrap(),
        Reduction::Avg => {
            let (a, b) = (sum(), count);
            let mut gcd = (a.abs(), b);
            while gcd.1 != 0 {
                gcd = (gcd.1, gcd.0 % gcd.1);
            }
            if b == gcd.0 { Int(a / b) } else { Ratio(a / gcd.0, b / gcd.0) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field(name: &'static str) -> Box<Metric> {
        Box::new(Metric::Field(name))
    }
    fn sample() -> World {
        let mut world = World::default();
        for n in [1, 2] {
            world.insert(fact("User", n), &[]);
        }
        world.insert(fact("Company", 1), &[]);
        world.insert(fact("Deal", 1), &[("buyer", fact("User", 1)), ("amount", Int(5))]);
        world.insert(fact("Deal", 2), &[("buyer", fact("User", 1)), ("amount", Int(5))]);
        world.insert(fact("Deal", 3), &[("buyer", fact("Company", 1)), ("amount", Int(7))]);
        world.insert(fact("Deal", 4), &[("amount", Int(9))]);
        world.insert(fact("Deal", 5), &[("buyer", fact("User", 2))]);
        world
    }

    #[test]
    fn equal_keys_of_two_bases_are_two_facts_and_a_shared_fact_is_one() {
        let world = sample();
        let users = Set::Carrier("User");
        let both = Set::Union(vec![users.clone(), Set::Carrier("Company"), users.clone()]);
        assert_eq!(world.set(&both).len(), 3);
        assert_eq!(world.set(&Set::Minus(Box::new(both), Box::new(users))), [fact("Company", 1)].into());
    }

    #[test]
    fn a_published_check_can_observe_the_null_fact_but_only_on_its_domain() {
        let world = sample();
        let null = Set::Values(vec![Null]);
        let absent = Metric::Is(Box::new(Metric::This), null.clone());
        let published = Metric::On(null.clone(), Box::new(absent));
        let through_buyer = Metric::Path(field("buyer"), Box::new(published.clone()));
        assert_eq!(world.at(&published, &Null), Bool(true));
        assert_eq!(world.at(&through_buyer, &fact("Deal", 4)), Bool(true));
        assert_eq!(world.at(&through_buyer, &fact("Deal", 1)), Null);
        assert_eq!(world.set(&Set::Image(Box::new(null.clone()), Box::new(published.clone()))),
            [Bool(true)].into());
        let defined = Set::Defined(Box::new(null), Box::new(published));
        assert_eq!(world.set(&defined), [Null].into());
        let count = Metric::Aggregate {
            reduction: Reduction::Count,
            source: defined,
            value: Box::new(Metric::Constant(Int(1))),
            by: Box::new(Metric::Constant(Unit)),
        };
        assert_eq!(world.at(&count, &Unit), Int(1));
    }

    #[test]
    fn aggregates_count_facts_and_skip_null_values_and_null_groups() {
        let world = sample();
        let by_buyer = |reduction, value: Metric| Metric::Aggregate {
            reduction,
            source: Set::Carrier("Deal"),
            value: Box::new(value),
            by: field("buyer"),
        };
        let sum = by_buyer(Reduction::Sum, Metric::Field("amount"));
        assert_eq!(world.at(&sum, &fact("User", 1)), Int(10));
        assert_eq!(world.at(&sum, &fact("Company", 1)), Int(7));
        assert_eq!(world.at(&sum, &fact("User", 2)), Null);
        assert_eq!(world.at(&sum, &Null), Null);
        assert_eq!(world.at(&by_buyer(Reduction::Count, Metric::This), &fact("User", 2)), Int(1));
        assert_eq!(world.at(&by_buyer(Reduction::Uniq, Metric::Field("amount")), &fact("User", 1)), Int(1));
        // Four present amounts: (5 + 5 + 7 + 9) / 4.
        let average = Metric::Aggregate {
            reduction: Reduction::Avg,
            source: Set::Carrier("Deal"),
            value: field("amount"),
            by: Box::new(Metric::Constant(Unit)),
        };
        assert_eq!(world.at(&average, &Unit), Ratio(13, 2));
    }

    #[test]
    fn case_continues_after_null_while_choose_returns_it() {
        let world = sample();
        let large = Metric::Compare(Compare::Gt, field("amount"), Box::new(Metric::Constant(Int(6))));
        let (yes, no) = (Metric::Constant(text("yes")), Metric::Constant(text("no")));
        let case = Metric::Case(vec![(large.clone(), yes.clone())], Box::new(no.clone()));
        let choose = Metric::Choose(Box::new(large), Box::new(yes), Box::new(no));
        assert_eq!(world.at(&case, &fact("Deal", 5)), text("no"));
        assert_eq!(world.at(&choose, &fact("Deal", 5)), Null);
        assert_eq!(world.at(&choose, &fact("Deal", 3)), text("yes"));
        // Membership is defined on null, an ordinary comparison is not.
        let absent = Metric::Is(field("buyer"), Set::Values(vec![Null]));
        assert_eq!(world.at(&absent, &fact("Deal", 4)), Bool(true));
        assert_eq!(world.at(&absent, &fact("Deal", 1)), Bool(false));
    }
}
