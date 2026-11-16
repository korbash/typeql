//! Strict metric composition. Both original members and saved substitutions
//! pass typed operands here, after the unique Name binding has been selected.
use super::{
    membership::{self, Population},
    Expr,
};
use crate::{
    formula::{Branch, Expression, Metadata},
    temporal::Builtins,
};
type Result<T> = std::result::Result<T, crate::CoreError>;

pub(crate) struct Analysis {
    pub returns: String,
    pub nullable: bool,
    pub empty: bool,
    pub guard_domain: bool,
    pub guard_null: bool,
}
pub(crate) fn analyze(
    sets: &mut crate::sets::Engine,
    receiver: &str,
    domain: &str,
    result: &str,
    types: &impl Builtins,
) -> Result<Analysis> {
    let null = types.get("Null")?;
    let nonnull = crate::set_ops::nonnull(sets, receiver, null)?;
    let empty = sets.is_empty(&nonnull)?;
    if !empty && sets.disjoint(&nonnull, domain)? {
        return Err("selected metric is not applicable to receiver domain".into());
    }
    let guard_domain = !empty && !sets.subtype(&nonnull, domain)?;
    let guard_null = !empty && !sets.disjoint(receiver, null)?;
    let returns = if empty {
        null.into()
    } else if guard_domain || guard_null {
        sets.combine("union", result, null)?
    } else {
        result.into()
    };
    let nullable = !sets.disjoint(&returns, null)?;
    Ok(Analysis {
        returns,
        nullable,
        empty,
        guard_domain,
        guard_null,
    })
}
pub(crate) struct Input<I, P, S> {
    pub function: I,
    pub receiver: I,
    pub receiver_type: String,
    pub domain: String,
    pub result: String,
    /// Exact domain population, read through the selected function input.
    pub population: Population<I, P, S>,
}
pub(crate) struct Output<I, P, S> {
    pub expression: Expr<I, P, S>,
    pub analysis: Analysis,
}
pub(crate) fn apply<I: Clone, P: Clone, S: Clone>(
    sets: &mut crate::sets::Engine,
    input: Input<I, P, S>,
    types: &impl Builtins,
) -> Result<Output<I, P, S>> {
    let mut analysis = analyze(
        sets,
        &input.receiver_type,
        &input.domain,
        &input.result,
        types,
    )?;
    if !analysis.empty && input.population.dynamic {
        analysis.guard_domain = true;
        analysis.nullable = true;
        analysis.returns = sets.combine("union", &analysis.returns, types.get("Null")?)?;
    }
    let null = || {
        Expr::Node(Box::new(Expression::Null {
            meta: Metadata::default(),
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
        Expr::Node(Box::new(Expression::Case {
            meta: Metadata::default(),
            branches: vec![Branch { when, then_value }],
            default: null(),
        }))
    };
    if analysis.guard_domain {
        // The selected function supplies one exact domain population, including
        // its predicates. Type decomposition cannot invent component populations.
        let check = crate::membership::symbolic(
            sets,
            &input.receiver_type,
            &input.domain,
            types,
            true,
        )?;
        let when = membership::build(
            &check,
            &Expr::Input(input.receiver.clone()),
            &[input.population],
        )?;
        expression = guard(when, expression);
    }
    if analysis.guard_null {
        expression = guard(
            Expr::Node(Box::new(Expression::NullCheck {
                meta: Metadata {
                    negated: Some(true),
                    ..Default::default()
                },
                value: Expr::Input(input.receiver),
            })),
            expression,
        );
    }
    Ok(Output {
        expression,
        analysis,
    })
}
