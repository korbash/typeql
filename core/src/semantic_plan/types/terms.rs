//! Visit conjunctions of a type in left-to-right order. A disjunction
//! remembers the rest of the current conjunction by index. Each alternative
//! shares that suffix, even when it contains another disjunction.
use super::{Node, Result, Type, TypeId};
use std::collections::{hash_map::Entry, HashMap};

#[derive(Clone, Copy)]
enum Goal<'a> {
    Set(&'a Type, bool),
    Parts {
        parts: &'a [Type],
        negated: bool,
        union: bool,
    },
    Refinement(&'a Type, bool),
}

#[derive(Default)]
struct Path<'a> {
    // The pending list is immutable until backtracking. The last goal
    // saved for each alternative heads its own list in this same arena.
    goals: Vec<(Goal<'a>, Option<usize>)>,
    next: Option<usize>,
    choices: Vec<Choice>,
    signs: HashMap<TypeId, bool>,
    trail: Vec<TypeId>,
    positive: Vec<&'a Type>,
    negative: Vec<&'a Type>,
}

struct Choice {
    goals: usize,
    trail: usize,
    positive: usize,
    negative: usize,
}

impl<'a> Path<'a> {
    fn schedule(&mut self, goal: Goal<'a>, alternative: bool) {
        self.goals.push((goal, self.next));
        if alternative {
            self.choices.push(Choice {
                goals: self.goals.len(),
                trail: self.trail.len(),
                positive: self.positive.len(),
                negative: self.negative.len(),
            });
        } else {
            self.next = Some(self.goals.len() - 1);
        }
    }

    fn backtrack(&mut self) -> bool {
        let Some(choice) = self.choices.pop() else {
            return false;
        };
        self.goals.truncate(choice.goals);
        self.next = Some(choice.goals - 1);
        self.positive.truncate(choice.positive);
        self.negative.truncate(choice.negative);
        for id in self.trail.drain(choice.trail..) {
            self.signs.remove(&id);
        }
        true
    }

    fn atom(&mut self, dtype: &'a Type, negated: bool) {
        if negated {
            self.negative.push(dtype);
        } else {
            self.positive.push(dtype);
        }
    }

    // False means this conjunction contains a contradiction. Identical
    // factors share the choice already made on this path, including when
    // the factor is a union. Other paths restore their own signs.
    fn expand(&mut self, dtype: &'a Type, negated: bool) -> bool {
        let id = dtype.identity();
        match self.signs.entry(id) {
            Entry::Occupied(entry) => return *entry.get() == negated,
            Entry::Vacant(entry) => {
                entry.insert(negated);
                self.trail.push(id);
            }
        }
        if let Some(parent) = dtype.refinement_parent() {
            // A refinement is its parent AND its predicate.
            self.schedule(Goal::Refinement(dtype, negated), negated);
            self.schedule(Goal::Set(parent, negated), false);
            return true;
        }
        match dtype.expanded_set_node() {
            Some(Node::Empty) => return negated,
            Some(Node::Any) => return !negated,
            Some(Node::Negate { parent }) => self.schedule(Goal::Set(parent, !negated), false),
            Some(node @ (Node::Union { parts } | Node::Intersection { parts })) => {
                let union = matches!(node, Node::Union { .. }) != negated;
                self.schedule(
                    Goal::Parts {
                        parts,
                        negated,
                        union,
                    },
                    false,
                );
            }
            _ => self.atom(dtype, negated),
        }
        true
    }

    fn complete(&mut self) -> Result<bool> {
        while let Some(index) = self.next {
            crate::interrupt::check()?;
            let (goal, rest) = self.goals[index];
            self.next = rest;
            match goal {
                Goal::Set(dtype, negated) => {
                    if !self.expand(dtype, negated) {
                        return Ok(false);
                    }
                }
                Goal::Refinement(dtype, negated) => self.atom(dtype, negated),
                Goal::Parts {
                    parts,
                    negated,
                    union,
                } => {
                    let Some((first, tail)) = parts.split_first() else {
                        if union {
                            return Ok(false);
                        }
                        continue;
                    };
                    if !tail.is_empty() {
                        self.schedule(
                            Goal::Parts {
                                parts: tail,
                                negated,
                                union,
                            },
                            union,
                        );
                    }
                    self.schedule(Goal::Set(first, negated), false);
                }
            }
        }
        Ok(true)
    }
}

impl Type {
    pub(super) fn any_term<'a>(
        &'a self,
        mut accepts: impl FnMut(&[&'a Type], &[&'a Type]) -> Result<bool>,
    ) -> Result<bool> {
        let mut path = Path::default();
        path.schedule(Goal::Set(self, false), false);
        loop {
            if path.complete()? && accepts(&path.positive, &path.negative)? {
                return Ok(true);
            }
            if !path.backtrack() {
                return Ok(false);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interrupt::{cancel_after, measured_work, CANCELLED};
    use crate::semantic_plan::identity::BuiltinKind;
    use crate::sets::Predicate;

    fn all(parts: Vec<Type>) -> Type {
        Node::Intersection { parts }.into()
    }

    fn either(left: Type, right: Type) -> Type {
        Node::Union {
            parts: vec![left, right],
        }
        .into()
    }

    #[test]
    fn repeated_factor_chooses_once_even_when_all_terms_are_needed() -> Result<()> {
        let boolean = Type::builtin(BuiltinKind::Bool);
        let number = Type::builtin(BuiltinKind::Number);
        let factor = either(boolean.clone(), number.clone());
        let repeated = all(vec![factor; 24]);
        let mut terms = Vec::new();
        repeated.any_term(|positive, negative| {
            assert_eq!(positive.len(), 1);
            assert!(negative.is_empty());
            terms.push(positive[0]);
            Ok(false)
        })?;
        assert_eq!(terms, [&boolean, &number]);
        assert!(all(vec![repeated, boolean.negate(), number.negate()]).is_empty()?);
        Ok(())
    }

    #[test]
    fn both_consumers_stop_at_the_first_scalar_witness_and_retry_after_cancellation() -> Result<()>
    {
        let null = Type::builtin(BuiltinKind::Null);
        let boolean = Type::builtin(BuiltinKind::Bool);
        let number = Type::builtin(BuiltinKind::Number);
        let mut previous = None;
        for width in [12, 24, 48] {
            // Different factors. Expanding every term would require 2^width combinations.
            let parts = (0..width)
                .map(|i: i64| Ok(either(boolean.clone(), number.literal(&i.into())?)))
                .collect::<Result<Vec<_>>>()?;
            let intersection = all(parts);
            assert!(matches!(cancel_after(5, || intersection.is_empty()),
                Err(crate::CoreError::Limit(m)) if m == CANCELLED));
            let (result, work) = measured_work(|| -> Result<()> {
                assert!(!intersection.is_empty()?);
                assert!(intersection.product_alternatives(&null)?.is_none());
                Ok(())
            });
            result?;
            if let Some(smaller) = previous {
                assert!(work <= 2 * smaller);
            }
            previous = Some(work);
        }
        Ok(())
    }

    #[test]
    fn alternatives_restore_the_suffix_and_refinement_signs() -> Result<()> {
        let boolean = Type::builtin(BuiltinKind::Bool);
        let string = Type::builtin(BuiltinKind::String);
        let number = Type::builtin(BuiltinKind::Number);
        let null = Type::builtin(BuiltinKind::Null);
        let expression = all(vec![
            either(boolean.clone(), string.clone()),
            either(number.clone(), null.clone()),
        ]);
        let mut terms = Vec::new();
        expression.any_term(|positive, negative| {
            assert!(negative.is_empty());
            terms.push(positive.to_vec());
            Ok(false)
        })?;
        assert_eq!(
            terms,
            [
                [&boolean, &number],
                [&boolean, &null],
                [&string, &number],
                [&string, &null],
            ]
        );
        assert!(expression.is_empty()?);

        let integer = Type::refined(number.clone(), Predicate::Integer);
        let not_integer = all(vec![number.clone(), integer.negate()]);
        assert!(not_integer.any_term(|positive, negative| {
            assert_eq!(positive, [&number]);
            assert_eq!(negative, [&integer]);
            Ok(true)
        })?);
        assert!(all(vec![integer, not_integer]).is_empty()?);
        assert!(!all(vec![]).is_empty()?);
        assert!(all(vec![Type::empty(), number]).is_empty()?);
        Ok(())
    }
}
