//! Strict metric composition. Both original members and saved substitutions
//! pass typed operands here, after the unique Name binding has been selected.
use super::{
    membership::{self, Population},
    Expr, Type,
};
use crate::{
    formula::{Branch, Expression, Metadata},
    temporal::Builtins,
};
type Result<T> = std::result::Result<T, crate::CoreError>;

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
pub(crate) struct Input<I, P, S> {
    pub function: I,
    pub receiver: I,
    pub receiver_type: Type,
    pub domain: Type,
    pub result: Type,
    /// Exact domain population, read through the selected function input.
    pub population: Population<I, P, S>,
}
pub(crate) struct Output<I, P, S> {
    pub expression: Expr<I, P, S>,
    pub analysis: Analysis,
}
pub(crate) fn apply<I: Clone, P: Clone, S: Clone>(
    input: Input<I, P, S>,
    types: &crate::temporal::Types,
) -> Result<Output<I, P, S>> {
    let mut analysis = analyze(
        &input.receiver_type,
        &input.domain,
        &input.result,
        types,
    )?;
    if !analysis.empty && input.population.dynamic {
        analysis.guard_domain = true;
        analysis.nullable = true;
        analysis.returns = analysis.returns.union(types.require("Null")?)?;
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
