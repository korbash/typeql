//! Strict metric composition. Both original members and saved substitutions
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

pub(crate) struct Analysis {
    pub returns: Type,
    pub nullable: bool,
    pub empty: bool,
    pub guard_domain: bool,
    pub guard_null: bool,
}
pub(crate) fn analyze(
    receiver: &Type,
    domain: &Type,
    result: &Type,
    types: &crate::temporal::Types,
) -> Result<Analysis> {
    let null = types.require("Null")?;
    let nonnull = receiver.without_null(null)?;
    let empty = nonnull.is_empty()?;
    if !empty && nonnull.disjoint(domain)? {
        return Err("selected metric is not applicable to receiver domain".into());
    }
    let guard_domain = !empty && !nonnull.subtype(domain)?;
    let guard_null = !empty && !receiver.disjoint(null)?;
    let returns = if empty {
        null.clone()
    } else if guard_domain || guard_null {
        result.union(null)?
    } else {
        result.clone()
    };
    let nullable = !returns.disjoint(null)?;
    Ok(Analysis {
        returns,
        nullable,
        empty,
        guard_domain,
        guard_null,
    })
}
pub(crate) struct Input {
    pub function: crate::storage::CellId,
    pub receiver: crate::storage::CellId,
    pub receiver_type: Type,
    pub domain: Type,
    pub result: Type,
    /// Exact domain population, read through the selected function input.
    pub population: Population,
}
pub(crate) struct Output {
    pub expression: Expr,
    pub analysis: Analysis,
}
pub(crate) fn apply(input: Input, types: &crate::temporal::Types) -> Result<Output> {
    let mut analysis = analyze(&input.receiver_type, &input.domain, &input.result, types)?;
    if !analysis.empty && input.population.dynamic {
        analysis.guard_domain = true;
        analysis.nullable = true;
        analysis.returns = analysis.returns.union(types.require("Null")?)?;
    }
    let null = || {
        Expr::Node(Box::new(Expression {
            meta: Metadata::default(),
            kind: ExpressionKind::Null {},
        }))
    };
    let mut expression = if analysis.empty {
        null()
    } else {
        Expr::Apply {
            function: input.function,
            receiver: input.receiver.clone(),
        }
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
    if analysis.guard_domain {
        // The selected function supplies one exact domain population, including
        // its predicates. Type decomposition cannot invent component populations.
        let check = crate::membership::Check::Lookup(input.domain);
        let when = membership::build(
            &check,
            &Expr::Input(input.receiver.clone()),
            &[input.population],
        )?;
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
                    value: Expr::Input(input.receiver),
                },
            })),
            expression,
        );
    }
    Ok(Output {
        expression,
        analysis,
    })
}
