//! Evaluate a scalar on the vertices of a single graph. Mixing independent
//! mutable operands loses the exact table and keeps their union of effects.
use super::*;
use crate::formula::Operator;
use std::sync::Arc;

#[derive(Clone)]
pub(super) struct States {
    pub id: usize,
    paths: Arc<TransitionGraph>,
}

type Outputs = BTreeMap<String, Datum>;

#[derive(Clone)]
pub(super) enum Known {
    Constant(Datum),
    Graph(States, Arc<Outputs>),
}

impl States {
    pub fn new(id: usize, paths: TransitionGraph) -> Self {
        Self {
            id,
            paths: Arc::new(paths),
        }
    }

    pub fn can_change(&self) -> bool {
        self.paths.values().any(|targets| targets.len() > 1)
    }

    pub fn identity(&self) -> Known {
        Known::Graph(
            self.clone(),
            Arc::new(
                self.paths
                    .keys()
                    .map(|name| (name.clone(), Datum::String(name.clone())))
                    .collect(),
            ),
        )
    }

    fn any_path(
        &self,
        allowed: Option<&BTreeSet<String>>,
        test: impl Fn(&str, &str) -> bool,
    ) -> bool {
        let eligible = |name: &str| allowed.is_none_or(|set| set.contains(name));
        self.paths.iter().any(|(start, ends)| {
            eligible(start) && ends.iter().any(|end| eligible(end) && test(start, end))
        })
    }

    pub fn differs(&self, values: &Outputs, allowed: Option<&BTreeSet<String>>) -> bool {
        self.any_path(allowed, |a, b| values[a] != values[b])
    }
}

impl Membership {
    pub(super) fn filter(&mut self, test: Scalar) {
        self.reasons.extend(test.reasons);
        match test.known {
            Some(Known::Constant(value)) => {
                if value.as_bool() != Some(true) {
                    self.added = false;
                    self.removed = false;
                }
            }
            Some(Known::Graph(states, values)) => {
                let allowed = self.allowed.get(&states.id);
                let selected = |s: &str| values[s].as_bool() == Some(true);
                let accepts = states
                    .paths
                    .keys()
                    .filter(|s| allowed.is_none_or(|set| set.contains(*s)) && selected(s))
                    .cloned()
                    .collect::<BTreeSet<_>>();
                let enter = states.any_path(allowed, |a, b| !selected(a) && selected(b));
                let exit = states.any_path(allowed, |a, b| selected(a) && !selected(b));
                self.added = (self.added && !accepts.is_empty()) || enter;
                self.removed = (self.removed && !accepts.is_empty()) || exit;
                self.allowed.insert(states.id, accepts);
                self.reasons.insert(Reason::Rule(if exit {
                    "an allowed transition can leave the filter"
                } else {
                    "the filter is closed under reachable transitions"
                }));
            }
            None => {
                self.added |= test.changed;
                self.removed |= test.changed;
                self.reasons.insert(Reason::Rule(if test.changed {
                    "the predicate can change on existing facts"
                } else {
                    "the predicate is stable on existing facts"
                }));
            }
        }
    }
}

impl Known {
    pub fn evaluate(
        node: &Expression<Expr, Source, Source>,
        inputs: &[Option<Self>],
    ) -> Option<Self> {
        let mut graph: Option<&States> = None;
        for input in inputs {
            if let Self::Graph(states, _) = input.as_ref()? {
                if graph.is_some_and(|g| g.id != states.id) {
                    return None;
                }
                graph = Some(states);
            }
        }
        let evaluate = |state: &str| {
            let args = inputs
                .iter()
                .map(|input| match input.as_ref()? {
                    Self::Constant(value) => Some(value),
                    Self::Graph(_, values) => values.get(state),
                })
                .collect::<Option<Vec<_>>>()?;
            scalar(node, &args)
        };
        match graph {
            None => Some(Self::Constant(evaluate("")?)),
            Some(states) => {
                let outputs = states
                    .paths
                    .keys()
                    .map(|name| Some((name.clone(), evaluate(name)?)))
                    .collect::<Option<Outputs>>()?;
                Some(Self::Graph(states.clone(), Arc::new(outputs)))
            }
        }
    }
}

// This fragment only equates string and Boolean literals of the same
// carrier. It never uses printed values or treats null as a false metric.
fn scalar(node: &Expression<Expr, Source, Source>, args: &[&Datum]) -> Option<Datum> {
    use Datum::{Boolean, Null, String};
    use Operator::*;
    let result = match (&node.kind, args) {
        (
            Kind::Literal {
                value: value @ (String(_) | Boolean(_) | Null),
            },
            [],
        ) => value.clone(),
        (Kind::Null {}, []) => Null,
        (Kind::NullCheck { .. }, [value]) => Boolean(value.is_null() != node.meta.negated),
        (
            Kind::Compare {
                operator: op @ (Equal | NotEqual),
                ..
            },
            [a, b],
        ) => {
            if a.is_null() || b.is_null() {
                Null
            } else {
                Boolean((a == b) == (*op == Equal))
            }
        }
        (Kind::Boolean { operator, .. }, [Boolean(a), Boolean(b)]) => match operator {
            And => Boolean(*a && *b),
            Or => Boolean(*a || *b),
            _ => return None,
        },
        (Kind::Unary { operator: Not, .. }, [Boolean(a)]) => Boolean(!a),
        (Kind::Coalesce { .. }, _) => args
            .iter()
            .copied()
            .find(|v| !v.is_null())
            .cloned()
            .unwrap_or(Null),
        (Kind::Case { .. }, _) => {
            let (default, pairs) = args.split_last()?;
            pairs
                .chunks_exact(2)
                .find(|pair| pair[0].as_bool() == Some(true))
                .map_or(*default, |pair| pair[1])
                .clone()
        }
        (Kind::In { .. }, [value, rest @ ..])
            if !value.is_null() && !rest.iter().any(|v| v.is_null()) =>
        {
            Boolean(rest.contains(value) != node.meta.negated)
        }
        _ => return None,
    };
    Some(result)
}
