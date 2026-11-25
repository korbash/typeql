//! Invertibility of logical metrics (semantics §5.1, §5.4.1 rule 3).
//!
//! A metric is invertible when it is total (never null on its exact domain)
//! and injective there. This is a property of logical cells: it is computed
//! from formulas and declarations only and never reads physical bindings.
//! `None` means that no rule proves it, not that the metric is proven to
//! collide; there is no search for algebraic equivalences.
use crate::formula::Operator;
use crate::semantic_plan::{
    domains::Domain,
    identity::BuiltinKind,
    values::{Completed, StaticType, Value},
    Expr, Type,
};
use crate::storage::{
    cell_operation::{Datum, Method, Operation},
    CellFormula, CellId, CellInput,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

type Result<T> = std::result::Result<T, crate::CoreError>;
pub(crate) type Fetch<'a> = dyn FnMut(&CellId) -> Result<(CellFormula, Completed)> + 'a;

/// The rule that proves a metric invertible.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum InvertibilityRule {
    /// A base property declared `inverse = true`, or a formula published
    /// with that declaration.
    Declared,
    /// A total injective metric read on a dimension: its own domain or a
    /// subset. Restriction keeps injectivity.
    Restriction,
    /// `K(g)` with total injective `K` and `g`.
    Composition,
    /// A tuple with a total injective component.
    TupleComponent { role: String },
    /// Rule 5: `x + c`, `x - c`, `-x` or `x * c` (`c ≠ 0`) of an exact number.
    Arithmetic,
    /// A formula with an explicit `:with_inverse` of an injective input.
    Explicit,
    /// A tuple covering the original image fact by its projections.
    ImageProjections,
}

/// A proof that a metric is total and injective on its exact domain.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Invertibility {
    pub rule: InvertibilityRule,
    /// Declared metrics (`inverse = true`) the proof relies on.
    pub premises: Vec<CellId>,
}

impl Invertibility {
    fn new(rule: InvertibilityRule, premises: Vec<CellId>) -> Self {
        Self { rule, premises }
    }
}

fn cells(formula: &CellFormula) -> Vec<CellId> {
    formula
        .inputs
        .iter()
        .filter_map(|input| match input {
            CellInput::Cell(cell) => Some(*cell),
            CellInput::Name(_) => None,
        })
        .collect()
}

/// `(receiver, selected metric)` of a member: its cell inputs without the
/// lookup scope, as the evaluator reads them.
pub(crate) fn member_inputs(
    formula: &CellFormula,
    fetch: &mut Fetch,
) -> Result<Option<(CellId, CellId)>> {
    let mut inputs = Vec::new();
    for cell in cells(formula) {
        if !matches!(fetch(&cell)?.0.operation, Operation::Scope(_)) {
            inputs.push(cell);
        }
    }
    Ok(match inputs.as_slice() {
        [receiver, selected] => Some((*receiver, *selected)),
        _ => None,
    })
}

/// The original domain and path of a prepared projection read on the image.
fn image_projection(
    mut cell: CellId,
    fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
) -> Result<Option<(Domain, Vec<String>)>> {
    let origin = cell;
    loop {
        let (formula, value) = fetch(&cell)?;
        let Value::Metric(plan) = value.value else {
            return Ok(None);
        };
        cell = match (formula.operation, plan.expression) {
            (Operation::PreparedProjection(path), _) => {
                let Some(CellInput::Cell(image)) = formula.inputs.first() else {
                    return Ok(None);
                };
                let (image_formula, image_value) = fetch(image)?;
                let Some(image_domain) = Domain::dimension(&image_formula, &image_value, fetch)?
                else {
                    return Ok(None);
                };
                let (origin_formula, origin_value) = fetch(&origin)?;
                let Some(domain) = Domain::metric(&origin_formula, &origin_value, fetch)? else {
                    return Ok(None);
                };
                return Ok(
                    (image_domain.is_image() && domain.equivalent(&image_domain)?)
                        .then_some((domain, path)),
                );
            }
            (Operation::Member(_), Expr::Apply { function, receiver })
                if matches!(fetch(&receiver)?.1.value, Value::Set { .. }) =>
            {
                function
            }
            (Operation::NamedValue { .. }, Expr::Input(input)) => input,
            _ => return Ok(None),
        };
    }
}

/// The direct projections cover the tuple's source image. The product
/// evaluator has already checked that all nonconstant components share
/// one source. Component nulls are values of the image fact.
pub(crate) fn image_projection_tuple(
    fields: &[crate::storage::cell_operation::Component],
    inputs: &[CellId],
    fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
) -> Result<bool> {
    let mut image: Option<Domain> = None;
    let mut paths = BTreeSet::new();
    for field in fields {
        let Some(input) = field.value.input().and_then(|index| inputs.get(index)) else {
            continue;
        };
        let Some((domain, path)) = image_projection(*input, fetch)? else {
            continue;
        };
        if let Some(image) = &image {
            if !image.equivalent(&domain)? {
                return Ok(false);
            }
        } else {
            image = Some(domain);
        }
        paths.insert((path.len(), path));
    }
    // Two sibling projections recover their parent. Reducing the deepest
    // paths first leaves the root exactly when the original fact is covered.
    while let Some((length, mut path)) = paths.pop_last() {
        let Some(side) = path.pop() else {
            return Ok(true);
        };
        path.push(if side == "left" { "right" } else { "left" }.into());
        if paths.remove(&(length, path.clone())) {
            path.pop();
            paths.insert((path.len(), path));
        }
    }
    Ok(false)
}

/// Whether `metric` is total injective by the first rule set, with its proof.
pub(crate) fn invertibility(metric: &CellId, fetch: &mut Fetch) -> Result<Option<Invertibility>> {
    invertibility_at(metric, fetch, 0)
}

fn invertibility_at(
    metric: &CellId,
    fetch: &mut Fetch,
    depth: usize,
) -> Result<Option<Invertibility>> {
    if depth > crate::semantic_plan::depth::MAX_FORMULA_DEPTH {
        return Ok(None);
    }
    let (formula, value) = fetch(metric)?;
    let Value::Metric(plan) = &value.value else {
        return Ok(None);
    };
    // A null value on an ordinary fact breaks invertibility (§5.1).
    if plan.properties.nullable {
        return Ok(None);
    }
    let inputs = cells(&formula);
    let declared = || Invertibility::new(InvertibilityRule::Declared, vec![*metric]);
    let nested = |cell: &CellId, fetch: &mut Fetch| invertibility_at(cell, fetch, depth + 1);
    Ok(match &formula.operation {
        Operation::SourceField { unique, .. } => unique.then(declared),
        Operation::Formula { unique: true } => Some(declared()),
        // A published formula restricts its body to the declared domain.
        Operation::Formula { unique: false } => match inputs.get(1) {
            Some(body) => nested(body, fetch)?
                .map(|proof| Invertibility::new(InvertibilityRule::Restriction, proof.premises)),
            None => None,
        },
        Operation::NamedValue { .. } => match inputs.first() {
            Some(selected) => nested(selected, fetch)?,
            None => None,
        },
        Operation::Member(member) if !member.projection => {
            // A qualified member has scope inputs too; its plan names the
            // receiver and the selected metric.
            let Some((receiver_cell, function_cell)) = member_inputs(&formula, fetch)? else {
                return Ok(None);
            };
            let Some(function) = nested(&function_cell, fetch)? else {
                return Ok(None);
            };
            let (_, receiver) = fetch(&receiver_cell)?;
            match receiver.value {
                Value::Set { .. } => Some(Invertibility::new(
                    InvertibilityRule::Restriction,
                    function.premises,
                )),
                Value::Metric(_) => nested(&receiver_cell, fetch)?.map(|receiver| {
                    let mut premises = function.premises;
                    for premise in receiver.premises {
                        if !premises.contains(&premise) {
                            premises.push(premise);
                        }
                    }
                    Invertibility::new(InvertibilityRule::Composition, premises)
                }),
                _ => None,
            }
        }
        Operation::Binary { .. } | Operation::Unary(_) => {
            match arithmetic_inverse(&formula, fetch)? {
                // The step itself is a premise of the explanation, like an
                // explicit inverse (semantics §5.4: rule, columns, premises).
                Some((input, _)) => nested(&input, fetch)?.map(|proof| {
                    let mut premises = proof.premises;
                    premises.push(*metric);
                    Invertibility::new(InvertibilityRule::Arithmetic, premises)
                }),
                None => None,
            }
        }
        Operation::Call {
            method: Method::WithInverse,
            ..
        } => match explicit_inverse(&formula, fetch)? {
            Some(explicit) => nested(&explicit.input, fetch)?.map(|proof| {
                let mut premises = proof.premises;
                premises.push(*metric);
                Invertibility::new(InvertibilityRule::Explicit, premises)
            }),
            None => None,
        },
        Operation::Product { .. } if plan.unique => Some(Invertibility::new(
            InvertibilityRule::ImageProjections,
            Vec::new(),
        )),
        Operation::Product { fields, .. } => {
            let mut proof = None;
            for (position, field) in fields.iter().enumerate() {
                let Some(cell) = field.value.input().and_then(|index| inputs.get(index)) else {
                    continue;
                };
                if let Some(component) = nested(cell, fetch)? {
                    proof = Some(Invertibility::new(
                        InvertibilityRule::TupleComponent {
                            role: field.name.clone().unwrap_or_else(|| position.to_string()),
                        },
                        component.premises,
                    ));
                    break;
                }
            }
            proof
        }
        _ => None,
    })
}

/// How rule 5 computes the input of an arithmetic step from its value.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Undo {
    /// The value at the `None` position of a binary operation with a literal.
    Binary {
        operator: Operator,
        operands: [Option<Datum>; 2],
        /// The input is an `Integer`: the inverse keeps that type, and a
        /// value it maps outside the integers lies outside the image and
        /// gives `null` (rule 5).
        #[serde(default)]
        integer: bool,
    },
    /// `-value`.
    Negate,
}

fn exact_number(value: &Completed) -> Result<bool> {
    let StaticType::Metric(dtype) = &value.r#type else {
        return Ok(false);
    };
    let null = Type::builtin(BuiltinKind::Null);
    dtype
        .result
        .without_null(&null)?
        .subtype(&Type::builtin(BuiltinKind::Number))
}

/// Whether the input of an arithmetic step is an `Integer`.
fn integer_input(value: &Completed) -> Result<bool> {
    let StaticType::Metric(dtype) = &value.r#type else {
        return Ok(false);
    };
    let null = Type::builtin(BuiltinKind::Null);
    let result = dtype.result.without_null(&null)?;
    let integer = Type::refined(
        Type::builtin(BuiltinKind::Number),
        crate::sets::Predicate::Integer,
    );
    Ok(!result.is_empty()? && result.subtype(&integer)?)
}

/// An integral literal: adding or subtracting it keeps an `Integer` exact.
fn integral(value: &Datum) -> bool {
    match value {
        Datum::Integer(_) | Datum::Unsigned(_) => true,
        Datum::Number(value) => value.is_finite() && value.fract() == 0.0,
        _ => false,
    }
}

fn numeric(value: &Datum) -> Option<f64> {
    match value {
        Datum::Integer(value) => Some(*value as f64),
        Datum::Unsigned(value) => Some(*value as f64),
        Datum::Number(value) if value.is_finite() => Some(*value),
        _ => None,
    }
}

/// The rule-5 inverse of `operator` with one literal operand and the value
/// at the `None` position.
fn undo(operator: Operator, operands: &[Option<Datum>; 2]) -> Option<Undo> {
    let (literal, value_first) = match operands {
        [None, Some(literal)] => (literal, true),
        [Some(literal), None] => (literal, false),
        _ => return None,
    };
    let number = numeric(literal)?;
    let literal = Some(literal.clone());
    Some(match (operator, value_first) {
        // y = x + c or c + x: x = y - c.
        (Operator::Add, _) => Undo::Binary {
            operator: Operator::Subtract,
            operands: [None, literal],
            integer: false,
        },
        // y = x - c: x = y + c.
        (Operator::Subtract, true) => Undo::Binary {
            operator: Operator::Add,
            operands: [None, literal],
            integer: false,
        },
        // y = c - x: x = c - y.
        (Operator::Subtract, false) => Undo::Binary {
            operator: Operator::Subtract,
            operands: [literal, None],
            integer: false,
        },
        // y = x * c or c * x with c ≠ 0: x = y / c.
        (Operator::Multiply, _) if number != 0.0 => Undo::Binary {
            operator: Operator::Divide,
            operands: [None, literal],
            integer: false,
        },
        _ => return None,
    })
}

/// Rule 5 (semantics §5.4.1): the metric input of `x + c`, `c + x`,
/// `x - c`, `c - x`, `-x` or `x * c`, `c * x` with `c ≠ 0` on exact numbers
/// and the operation that computes it from the result. Division, rounding
/// and string operations have no such inverse.
pub(crate) fn arithmetic_inverse(
    formula: &CellFormula,
    fetch: &mut Fetch,
) -> Result<Option<(CellId, Undo)>> {
    let [input] = cells(formula)[..] else {
        return Ok(None);
    };
    let (_, value) = fetch(&input)?;
    if !matches!(value.value, Value::Metric(_)) || !exact_number(&value)? {
        return Ok(None);
    }
    let undo = match &formula.operation {
        Operation::Unary(Operator::Subtract) => Undo::Negate,
        Operation::Binary { operator, operands } => match undo(*operator, operands) {
            Some(Undo::Binary {
                operator: inverse,
                operands: inverse_operands,
                ..
            }) => Undo::Binary {
                integer: integer_input(&value)?
                    && !(matches!(inverse, Operator::Add | Operator::Subtract)
                        && operands.iter().flatten().all(integral)),
                operator: inverse,
                operands: inverse_operands,
            },
            Some(undo) => undo,
            None => return Ok(None),
        },
        _ => return Ok(None),
    };
    Ok(Some((input, undo)))
}

/// An explicit inverse attached with `expr:with_inverse(f)`: `body` computes
/// `input` from `parameter`, the symbolic result of `forward`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct ExplicitInverse {
    pub forward: CellId,
    pub input: CellId,
    pub parameter: CellId,
    pub body: CellId,
}

/// Operations a `with_inverse` formula and its inverse body may consist of
/// around their single metric input: arithmetic, literals and scalar calls.
fn value_operation(formula: &CellFormula) -> bool {
    match &formula.operation {
        Operation::Binary { .. } | Operation::Unary(_) => true,
        Operation::Call { method, .. } => {
            matches!(method.evaluator(), crate::operations::Evaluation::Basic(_))
        }
        _ => false,
    }
}

/// Distinct metric leaves of a value expression: metrics reached through
/// [`value_operation`]s; literal cells are skipped.
pub(crate) fn metric_leaves(cell: &CellId, fetch: &mut Fetch) -> Result<Vec<CellId>> {
    fn walk(cell: &CellId, fetch: &mut Fetch, out: &mut Vec<CellId>, depth: usize) -> Result<()> {
        let (formula, value) = fetch(cell)?;
        if !matches!(value.value, Value::Metric(_)) {
            return Ok(());
        }
        if !value_operation(&formula) || depth > crate::semantic_plan::depth::MAX_FORMULA_DEPTH {
            if !out.contains(cell) {
                out.push(*cell);
            }
            return Ok(());
        }
        for input in cells(&formula) {
            walk(&input, fetch, out, depth + 1)?;
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(cell, fetch, &mut out, 0)?;
    Ok(out)
}

/// The single metric input of a `with_inverse` forward formula, or the
/// diagnostic for a formula with none or several.
pub(crate) fn forward_input(
    forward: &CellId,
    fetch: &mut Fetch,
) -> Result<std::result::Result<CellId, String>> {
    let (formula, _) = fetch(forward)?;
    if matches!(
        formula.operation,
        Operation::Call {
            method: Method::WithInverse,
            ..
        }
    ) {
        return Ok(Err(
            "with_inverse уже задан для этой формулы; у формулы одна обратная".into(),
        ));
    }
    if !value_operation(&formula) {
        return Ok(Err(
            "with_inverse: формула должна быть выражением от одной метрики и литералов".into(),
        ));
    }
    Ok(match metric_leaves(forward, fetch)?[..] {
        [input] => Ok(input),
        [] => Err("with_inverse: у формулы нет входа-метрики".into()),
        _ => Err(
            "with_inverse: у формулы должен быть ровно один вход-метрика; остальное — литералы"
                .into(),
        ),
    })
}

/// The parts of a `with_inverse` cell: inputs `[forward, body]`; the body
/// reads the `inverse_value` parameter of `forward`.
pub(crate) fn explicit_inverse(
    formula: &CellFormula,
    fetch: &mut Fetch,
) -> Result<Option<ExplicitInverse>> {
    let Operation::Call {
        method: Method::WithInverse,
        ..
    } = formula.operation
    else {
        return Ok(None);
    };
    let [forward, body] = cells(formula)[..] else {
        return Ok(None);
    };
    let Ok(input) = forward_input(&forward, fetch)? else {
        return Ok(None);
    };
    let parameter = inverse_value(forward).id()?;
    Ok(Some(ExplicitInverse {
        forward,
        input,
        parameter,
        body,
    }))
}

/// The formula of the symbolic argument an inverse function receives.
pub(crate) fn inverse_value(forward: CellId) -> CellFormula {
    CellFormula {
        operation: Operation::Call {
            method: Method::InverseValue,
            arguments: vec![],
        },
        inputs: vec![CellInput::Cell(forward)],
    }
}

impl crate::storage::Store {
    /// [`invertibility`] over the current saved cells.
    pub(crate) fn invertibility(&self, metric: &CellId) -> Result<Option<Invertibility>> {
        invertibility(metric, &mut |id: &CellId| {
            Ok((
                self.cell_formula(id)?
                    .ok_or("missing metric formula for invertibility")?,
                self.cell_result_required(id)?,
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binary(operator: Operator, operands: [Option<Datum>; 2]) -> Option<Undo> {
        Some(Undo::Binary {
            operator,
            operands,
            integer: false,
        })
    }

    #[test]
    fn rule_five_inverts_addition_subtraction_and_nonzero_multiplication() {
        let c = || Some(Datum::Integer(100));
        assert_eq!(
            undo(Operator::Add, &[None, c()]),
            binary(Operator::Subtract, [None, c()])
        );
        assert_eq!(
            undo(Operator::Add, &[c(), None]),
            binary(Operator::Subtract, [None, c()])
        );
        assert_eq!(
            undo(Operator::Subtract, &[None, c()]),
            binary(Operator::Add, [None, c()])
        );
        assert_eq!(
            undo(Operator::Subtract, &[c(), None]),
            binary(Operator::Subtract, [c(), None])
        );
        assert_eq!(
            undo(Operator::Multiply, &[c(), None]),
            binary(Operator::Divide, [None, c()])
        );
    }

    #[test]
    fn rule_five_rejects_division_zero_factors_and_non_numbers() {
        let c = || Some(Datum::Integer(100));
        assert_eq!(undo(Operator::Divide, &[None, c()]), None);
        assert_eq!(undo(Operator::Modulo, &[None, c()]), None);
        assert_eq!(
            undo(Operator::Multiply, &[None, Some(Datum::Integer(0))]),
            None
        );
        assert_eq!(
            undo(Operator::Multiply, &[None, Some(Datum::Number(0.0))]),
            None
        );
        assert_eq!(
            undo(Operator::Concat, &[None, Some(Datum::String("-x".into()))]),
            None
        );
        assert_eq!(
            undo(Operator::Add, &[None, Some(Datum::String("x".into()))]),
            None
        );
        assert_eq!(undo(Operator::Add, &[None, None]), None);
    }
}
