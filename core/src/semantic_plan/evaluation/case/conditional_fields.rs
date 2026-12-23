//! A declaration keeps its full domain. Only the return type of a read
//! depends on whether the current fact satisfies the field's condition.
use super::*;
use crate::semantic_plan::values::metric_behind;

pub(in crate::semantic_plan::evaluation) type Known = (Option<Type>, Option<Interval>);

/// A nominal child can read its parent's property directly. Such an
/// application keeps the fact, even though its population is not just
/// a filter on the parent. Never follow a relation or a guarded read.
pub(in crate::semantic_plan::evaluation) fn property_at_read(
    value: CellId,
    fetch: &mut Fetch<'_>,
) -> Result<Arc<crate::storage::GraphCell>> {
    let origin = metric_behind(value, fetch)?;
    let field = fetch.source_cell(&origin)?;
    if matches!(field.formula.operation, Operation::Member(_)) {
        if let Some(selected) =
            crate::semantic_plan::application::direct_set_metric(&field.result.value, fetch)?
        {
            return fetch.source_cell(&selected);
        }
    }
    Ok(field)
}

impl FilterAssumptions {
    pub(in crate::semantic_plan::evaluation) fn known(&self, subject: &Term) -> Result<Known> {
        Ok((self.bound_of(subject)?, self.range(subject)))
    }
}

impl Evaluator {
    /// Even a whole base can have a finite carrier entirely on one side
    /// of the test. Ordinary applications already have their saved type.
    pub(in crate::semantic_plan::evaluation) fn unfiltered_field_type(
        &mut self,
        value: CellId,
        dtype: Type,
        fetch: &mut Fetch<'_>,
    ) -> Result<Type> {
        let field = fetch.source_cell(&value)?;
        if field.formula.source_when().is_none() {
            return Ok(dtype);
        }
        self.conditional_read(value, dtype, &FilterAssumptions::default(), fetch)
    }

    /// Resolve publications and unguarded set applications only. In
    /// particular a filter on the current fact proves nothing about a field
    /// on the fact at the other end of a relation.
    pub(in crate::semantic_plan::evaluation) fn conditional_read(
        &mut self,
        value: CellId,
        dtype: Type,
        facts: &FilterAssumptions,
        fetch: &mut Fetch<'_>,
    ) -> Result<Type> {
        let field = property_at_read(value, fetch)?;
        match self.conditional_bound(&field.formula, |subject| facts.known(subject), fetch)? {
            Some(bound) => dtype.restrict(&bound),
            None => Ok(dtype),
        }
    }

    /// Non-null observations imply applicability, even if the declared
    /// type admits null. The converse is not generally valid. A validated
    /// when only reads unconditional properties, so this stops in one step.
    pub(in crate::semantic_plan::evaluation) fn add_presence_premises(
        &mut self,
        id: CellId,
        facts: &mut FilterAssumptions,
        fetch: &mut Fetch<'_>,
    ) -> Result<()> {
        if let Some(condition) = property_at_read(id, fetch)?.formula.source_when() {
            self.add_predicate_premises(condition, facts, fetch)?;
        }
        Ok(())
    }

    pub(in crate::semantic_plan::evaluation) fn conditional_bound(
        &mut self,
        field: &CellFormula,
        known: impl Fn(&Term) -> Result<Known>,
        fetch: &mut Fetch<'_>,
    ) -> Result<Option<Type>> {
        if matches!(field.operation, Operation::HistoryProjection(_)) {
            return self.history_bound(field.id()?, known, fetch);
        }
        self.declaration_bound(field, known, fetch)
    }

    pub(super) fn declaration_bound(
        &mut self,
        field: &CellFormula,
        known: impl Fn(&Term) -> Result<Known>,
        fetch: &mut Fetch<'_>,
    ) -> Result<Option<Type>> {
        let Some(predicate) = field.source_when() else {
            return Ok(None);
        };
        match self.condition_decision(predicate, known, fetch)? {
            Decision::Disproved => Ok(Some(self.builtins.require("Null")?.clone())),
            Decision::Proved => {
                // T may itself admit Null. Removing Null from the wide
                // return type would lose this part of the declaration.
                let declared = field.source_declared_type().ok_or_else(|| {
                    crate::CoreError::Internal("conditional field has no declared type".into())
                })?;
                let input = fetch.source_cell(&declared)?;
                Ok(Some(super::super::declarations::set_type(&input.result)?))
            }
            _ => Ok(None),
        }
    }

    pub(in crate::semantic_plan::evaluation) fn condition_decision(
        &mut self,
        predicate: CellId,
        known: impl Fn(&Term) -> Result<Known>,
        fetch: &mut Fetch<'_>,
    ) -> Result<Decision> {
        let null = self.builtins.require("Null")?.clone();
        let integer = self.builtins.require("Integer")?.clone();
        let mut selected = Decision::Proved;
        // The operand of a true `not_` is decided through the `not_` itself.
        let residual = self.for_each_test(predicate, Outcome::True, fetch, |test, outcome| {
            if outcome == Outcome::True && selected != Decision::Disproved {
                selected = selected.and(test.selected_under(&known, &null, &integer)?);
            }
            Ok(())
        })?;
        Ok(selected.and(residual))
    }
}

impl BranchBounds {
    /// Local branch bounds are keyed by cell. Filter assumptions compare
    /// normalized terms, so two unguarded reads of a field share evidence.
    pub(super) fn add_field_premises(
        &self,
        evaluator: &mut Evaluator,
        facts: &mut FilterAssumptions,
        fetch: &mut Fetch<'_>,
    ) -> Result<()> {
        let null = evaluator.builtins.require("Null")?.clone();
        for (id, dtype) in &self.types {
            facts.insert(term(id, fetch)?, dtype.clone())?;
            if dtype.disjoint(&null)? {
                evaluator.add_presence_premises(*id, facts, fetch)?;
            }
        }
        for (id, range) in &self.ranges {
            facts.insert_range(term(id, fetch)?, range.clone());
            evaluator.add_presence_premises(*id, facts, fetch)?;
        }
        Ok(())
    }
}

impl PredicateEvidence {
    fn selected_under(
        &self,
        facts: impl Fn(&Term) -> Result<Known>,
        null: &Type,
        integer: &Type,
    ) -> Result<Decision> {
        if let Some(test) = &self.range {
            return test.selected_under(facts(&test.term)?, null, integer);
        }
        if let (
            Proposition::Comparison(
                operator,
                Compared::Expression(left),
                Compared::Expression(right),
            ),
            truth,
        ) = &self.filter.proposition
        {
            let (left, right) = (facts(left)?.0, facts(right)?.0);
            for bound in [left.as_ref(), right.as_ref()].into_iter().flatten() {
                if bound.subtype(null)? {
                    return Ok(Decision::Disproved);
                }
            }
            // A catalog row or a pair of equality filters can identify
            // both values. Use the same exact order as for range bounds.
            if let (Some(left), Some(right)) = (&left, &right) {
                if let (Some(result), Some(truth)) = (
                    compare_values(*operator, left, right)?,
                    truth
                        .single_literal()
                        .and_then(|(_, value)| value.as_bool()),
                ) {
                    return Ok(if truth == result {
                        Decision::Proved
                    } else {
                        Decision::Disproved
                    });
                }
            }
        }
        // The test itself: known TRUE (for example from an accepted filter
        // or a catalog row) or impossible (for example a comparison with
        // Null) decides it, whatever its operands allow.
        let own = &self.own;
        let known = facts(&own.term)?.0;
        let known = own.entire.restrict(known.as_ref().unwrap_or(&own.entire))?;
        let decided = Decision::selected(Some(&known), &own.bound(Outcome::True)?.bound)?;
        if decided != Decision::Unknown {
            return Ok(decided);
        }
        let (Some(test), Some(subject)) = (&self.value, &self.subject_term) else {
            // A one-sided bound on a dynamic population cannot establish
            // that a membership test will succeed.
            return Ok(Decision::Unknown);
        };
        let (bound, range) = facts(subject)?;
        let known = test
            .entire
            .restrict(bound.as_ref().unwrap_or(&test.entire))?;
        let Some(range) = range else {
            return Decision::selected(Some(&known), &test.bound);
        };
        // A comparison that passed excludes Null. A range can also rule
        // out every literal of a membership test, or of its complement.
        let known = known.without_null(null)?;
        Ok(if range.excludes(&known.restrict(&test.bound)?)? {
            Decision::Disproved
        } else if range.excludes(&known.restrict(&test.bound.negate())?)? {
            Decision::Proved
        } else {
            Decision::Unknown
        })
    }
}

fn compare_values(operator: Operator, left: &Type, right: &Type) -> Result<Option<bool>> {
    let (Some((a, _)), Some((b, _))) = (left.single_literal(), right.single_literal()) else {
        return Ok(None);
    };
    let order = super::super::premises::literal_order(left, right);
    Ok(match operator {
        Operator::Equal if order.is_none() && a == b => Some(!left.disjoint(right)?),
        Operator::Equal => order.map(|value| value.is_eq()),
        Operator::Less => order.map(|value| value.is_lt()),
        Operator::LessEqual => order.map(|value| value.is_le()),
        _ => None,
    })
}

impl Interval {
    fn excludes(&self, dtype: &Type) -> Result<bool> {
        if self.is_empty() {
            return Ok(true);
        }
        if let (Some(lower), Some(upper)) = (&self.lower, &self.upper) {
            if lower.inclusive && upper.inclusive && lower.literal == upper.literal {
                return dtype.disjoint(&lower.literal);
            }
        }
        if let Some(literals) = dtype.finite_literals() {
            for (primitive, value) in literals {
                crate::interrupt::check()?;
                if self.contains(&primitive.literal(&value)?) != Some(false) {
                    return Ok(false);
                }
            }
            return Ok(true);
        }
        dtype.is_empty()
    }
}

impl OrderedTest {
    fn selected_under(
        &self,
        (bound, known): Known,
        null: &Type,
        integer: &Type,
    ) -> Result<Decision> {
        let required = &self.intervals[1];
        if let Some(range) = &known {
            if required.encloses(range) {
                return Ok(Decision::Proved);
            }
            if required.intersect(range).is_empty() {
                return Ok(Decision::Disproved);
            }
        }
        let values = self
            .entire
            .restrict(bound.as_ref().unwrap_or(&self.entire))?;
        let nonnull = values.without_null(null)?;
        // On a finite carrier, test both sides of the comparison. A NULL
        // observation cannot select either side, but it does reject when.
        let excludes = |interval: &Interval| {
            let range = match &known {
                Some(known) => known.intersect(interval),
                None => interval.clone(),
            };
            // Compare on a discrete carrier only when the subject is
            // provably integral. Number still admits values between 1 and 2.
            if range.contains_no_integer() && nonnull.subtype(integer)? {
                return Ok(true);
            }
            range.excludes(&nonnull)
        };
        Ok(if excludes(required)? {
            Decision::Disproved
        } else if (known.is_some() || values.disjoint(null)?) && excludes(&self.intervals[0])? {
            Decision::Proved
        } else {
            Decision::Unknown
        })
    }
}
