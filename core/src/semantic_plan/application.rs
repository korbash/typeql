//! Metric composition. Both original members and saved substitutions
//! pass typed operands here, after the unique Name binding has been selected.
use super::{
    membership::{self, Population},
    Expr, Type,
};
use crate::formula::ExpressionKind;
use crate::formula::{Branch, Expression, Metadata};
type Result<T> = std::result::Result<T, crate::CoreError>;

/// Only an unguarded application on the current set is the selected
/// metric itself. A guarded application may be Null outside its domain,
/// and a relation evaluates the function on a different fact.
pub(crate) fn direct_set_metric(
    value: &super::values::Value,
    fetch: &mut dyn crate::storage::ReadCells,
) -> Result<Option<crate::storage::CellId>> {
    use super::values::Value;
    let Value::Metric(plan) = value else { return Ok(None) };
    let Expr::Apply { function, receiver } = &plan.expression else { return Ok(None) };
    Ok(matches!(fetch.cell(receiver)?.result.value, Value::Set { .. }).then_some(*function))
}

/// Presence on an input inside the declaration domain. The two
/// outer guards of an application remain independent of this proof.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Presence {
    MayBeNull,
    Total,
    Defined,
    ObservedGroup,
    Refined,
}

pub(crate) struct Analysis {
    pub returns: Type,
    pub presence: Presence,
    pub empty: bool,
    pub guard_domain: bool,
    pub guard_null: bool,
    /// The declared target set contains the referenced fact, so the type has no
    /// Null. Its row may still be missing from the data, and then the result
    /// is null rather than a default computed on the far side.
    pub guard_target: bool,
}
impl Analysis {
    pub fn nullable(&self) -> bool {
        self.guard_null || self.guard_domain || self.presence == Presence::MayBeNull
    }
}

pub(crate) fn analyze(
    receiver: &Type,
    domain: &Type,
    result: &Type,
    dynamic: bool,
    proof: Presence,
    types: &crate::temporal::Types,
) -> Result<Analysis> {
    let null = types.require("Null")?;
    // Outside D the extended value is null. Inside D the operation itself
    // decides what to do with its argument, including a null fact (§3).
    let excludes_null = domain.disjoint(null)?;
    let argument = if excludes_null {
        receiver.without_null(null)?
    } else {
        receiver.clone()
    };
    let empty = argument.is_empty()?;
    if !empty && argument.disjoint(domain)? {
        return Err("selected metric is not applicable to receiver domain".into());
    }
    let guard_domain = !empty && (!argument.subtype(domain)? || dynamic);
    let guard_null = !empty && excludes_null && !receiver.disjoint(null)?;
    let returns = if empty && receiver.is_empty()? {
        Type::empty()
    } else if empty {
        null.clone()
    } else if guard_domain || guard_null {
        result.union(null)?
    } else {
        result.clone()
    };
    let presence = if empty {
        if returns == *null { Presence::MayBeNull } else { Presence::Total }
    } else if result.disjoint(null)? {
        proof
    } else {
        Presence::MayBeNull
    };
    Ok(Analysis {
        returns,
        presence,
        empty,
        guard_domain,
        guard_null,
        guard_target: false,
    })
}
/// Materialize guards only for consumers that need an expression. The
/// editor can stop after the very same analysis of these two inputs.
pub(crate) fn expression(
    function: crate::storage::CellId,
    receiver: crate::storage::CellId,
    population: Population,
    analysis: &Analysis,
) -> Result<Expr> {
    let null = || {
        Expr::Node(Box::new(Expression {
            meta: Metadata::default(),
            kind: ExpressionKind::Null {},
        }))
    };
    let mut expression = if analysis.empty {
        null()
    } else {
        Expr::Apply { function, receiver }
    };
    let guard = |when, then_value| {
        Expr::Node(Box::new(Expression {
            meta: Metadata::default(),
            kind: ExpressionKind::Case {
                branches: vec![Branch { when, then_value }],
                default: null(),
            },
        }))
    };
    if analysis.guard_domain || analysis.guard_target {
        // The selected function supplies one exact domain population, including
        // its predicates. Type decomposition cannot invent component populations.
        let check = crate::membership::Check::Lookup(population.target.clone());
        let when = membership::build(&check, &Expr::Input(receiver), &[population])?;
        expression = guard(when, expression);
    }
    if analysis.guard_null {
        expression = guard(
            Expr::Node(Box::new(Expression {
                meta: Metadata {
                    negated: true,
                    ..Default::default()
                },
                kind: ExpressionKind::NullCheck {
                    value: Expr::Input(receiver),
                },
            })),
            expression,
        );
    }
    Ok(expression)
}
