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
pub(crate) type Fetch<'a> = dyn crate::storage::ReadCells + 'a;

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
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Invertibility {
    pub rule: InvertibilityRule,
    /// Declared metrics (`inverse = true`) the proof relies on.
    pub premises: im::Vector<CellId>,
}

impl Invertibility {
    fn new(rule: InvertibilityRule, premises: im::Vector<CellId>) -> Self {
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
        if !matches!(fetch.read(&cell)?.0.operation, Operation::Scope(_)) {
            inputs.push(cell);
        }
    }
    Ok(match inputs.as_slice() {
        [receiver, selected] => Some((*receiver, *selected)),
        _ => None,
    })
}

/// The fact dimension and role path followed by a structural projection.
/// Keep the original root while following nested projections, even when
/// a named read goes through the prepared fields of an image.
pub(crate) fn fact_projection(
    mut cell: CellId,
    fetch: &mut dyn crate::storage::ReadCells,
) -> Result<Option<(CellId, Vec<String>)>> {
    let mut reversed = Vec::new();
    loop {
        let (formula, value) = fetch.read(&cell)?;
        if matches!(value.value, Value::Set { .. }) {
            reversed.reverse();
            return Ok(Some((cell, reversed)));
        }
        let Value::Metric(plan) = value.value else { return Ok(None); };
        cell = match (&formula.operation, plan.expression) {
            (Operation::PreparedProjection(path), _) => {
                reversed.extend(path.iter().rev().cloned());
                let Some(CellInput::Cell(receiver)) = formula.inputs.first() else {
                    return Ok(None);
                };
                *receiver
            }
            (Operation::Member(member), _) if member.projection => {
                let (Some(role), Some(CellInput::Cell(receiver))) =
                    (&member.name, formula.inputs.first())
                else {
                    return Ok(None);
                };
                reversed.push(role.clone());
                *receiver
            }
            (Operation::Member(_), Expr::Apply { function, receiver })
                if matches!(fetch.read(&receiver)?.1.value, Value::Set { .. }) => function,
            (Operation::NamedValue { .. }, Expr::Input(input)) => input,
            _ => return Ok(None),
        };
    }
}

fn image_projection(
    cell: CellId,
    fetch: &mut dyn crate::storage::ReadCells,
) -> Result<Option<(Domain, Vec<String>)>> {
    let Some((root, path)) = fact_projection(cell, fetch)? else { return Ok(None); };
    let Some(image) = Domain::dimension_cell(&root, fetch)? else { return Ok(None); };
    let Some(domain) = Domain::metric_cell(&cell, fetch)? else { return Ok(None); };
    Ok((image.is_image() && domain.equivalent(&image)?).then_some((domain, path)))
}

/// The direct projections cover the tuple's source image. The product
/// evaluator has already checked that all nonconstant components share
/// one source. Component nulls are values of the image fact.
pub(crate) fn image_projection_tuple(
    fields: &[crate::storage::cell_operation::Component],
    inputs: &[CellId],
    fetch: &mut dyn crate::storage::ReadCells,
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
        paths.insert(path);
    }
    let Some(image) = image else {
        return Ok(false);
    };
    let null = Type::builtin(BuiltinKind::Null);
    crate::semantic_plan::product::projections_cover(image.upper(), &mut Vec::new(), &paths, &null)
}

/// Whether `metric` is total injective by the first rule set, with its proof.
pub(crate) fn invertibility(metric: &CellId, fetch: &mut Fetch) -> Result<Option<Invertibility>> {
    invertibility_at(metric, fetch, 0)
}

pub(crate) fn prepare(
    metric: &CellId,
    cell: &crate::storage::GraphCell,
    fetch: &mut Fetch,
) -> Result<()> {
    let proof = prove(metric, cell, fetch, 0)?;
    let _ = cell.inverse.set(proof);
    Ok(())
}

fn invertibility_at(
    metric: &CellId,
    fetch: &mut Fetch,
    depth: usize,
) -> Result<Option<Invertibility>> {
    if depth > crate::semantic_plan::depth::MAX_FORMULA_DEPTH {
        return Ok(None);
    }
    let cell = fetch.cell(metric)?;
    let complete = depth + cell.result.depth as usize <= crate::semantic_plan::depth::MAX_FORMULA_DEPTH;
    if complete {
        if let Some(proof) = cell.inverse.get() {
            return Ok(proof.clone());
        }
    }
    let proof = prove(metric, &cell, fetch, depth)?;
    if complete {
        let _ = cell.inverse.set(proof.clone());
    }
    Ok(proof)
}

fn prove(
    metric: &CellId,
    cell: &crate::storage::GraphCell,
    fetch: &mut Fetch,
    depth: usize,
) -> Result<Option<Invertibility>> {
    let Value::Metric(plan) = &cell.result.value else {
        return Ok(None);
    };
    // A null value on an ordinary fact breaks invertibility (§5.1).
    if plan.properties.nullable {
        return Ok(None);
    }
    crate::interrupt::count_work(crate::interrupt::WorkKind::InvertibilityProofs);
    let formula = &cell.formula;
    let declared = || Invertibility::new(InvertibilityRule::Declared, im::vector![*metric]);
    match &formula.operation {
        Operation::SourceField { unique, .. } => return Ok(unique.then(declared)),
        Operation::Formula { unique: true } => return Ok(Some(declared())),
        _ => {}
    }
    let inputs = cells(formula);
    let nested = |cell: &CellId, fetch: &mut Fetch| invertibility_at(cell, fetch, depth + 1);
    Ok(match &formula.operation {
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
            let Some((receiver_cell, function_cell)) = member_inputs(formula, fetch)? else {
                return Ok(None);
            };
            let Some(function) = nested(&function_cell, fetch)? else {
                return Ok(None);
            };
            let (_, receiver) = fetch.read(&receiver_cell)?;
            match receiver.value {
                Value::Set { .. } => Some(Invertibility::new(
                    InvertibilityRule::Restriction,
                    function.premises,
                )),
                Value::Metric(_) => nested(&receiver_cell, fetch)?.map(|receiver| {
                    let mut premises = function.premises;
                    for premise in receiver.premises {
                        if !premises.contains(&premise) {
                            premises.push_back(premise);
                        }
                    }
                    Invertibility::new(InvertibilityRule::Composition, premises)
                }),
                _ => None,
            }
        }
        Operation::Binary { .. } | Operation::Unary(_) => {
            match inverse_step(cell, fetch)? {
                // The step itself is a premise of the explanation, like an
                // explicit inverse (semantics §5.4: rule, columns, premises).
                InverseStep::Arithmetic(input, _) => nested(&input, fetch)?.map(|proof| {
                    let mut premises = proof.premises;
                    premises.push_back(*metric);
                    Invertibility::new(InvertibilityRule::Arithmetic, premises)
                }),
                _ => None,
            }
        }
        Operation::Call {
            method: Method::WithInverse,
            ..
        } => match inverse_step(cell, fetch)? {
            InverseStep::Explicit(explicit) => nested(&explicit.input, fetch)?.map(|proof| {
                let mut premises = proof.premises;
                premises.push_back(*metric);
                Invertibility::new(InvertibilityRule::Explicit, premises)
            }),
            _ => None,
        },
        Operation::Product { .. } if plan.unique => Some(Invertibility::new(
            InvertibilityRule::ImageProjections,
            im::Vector::new(),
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

#[derive(Clone, Debug)]
pub(crate) enum InverseStep {
    None,
    Arithmetic(CellId, Undo),
    Explicit(ExplicitInverse),
}

pub(crate) fn inverse_step(cell: &crate::storage::GraphCell, fetch: &mut Fetch) -> Result<InverseStep> {
    if let Some(step) = cell.inverse_step.get() {
        return Ok(step.clone());
    }
    let step = match cell.formula.operation {
        Operation::Binary { .. } | Operation::Unary(_) => arithmetic_inverse(&cell.formula, fetch)?
            .map_or(InverseStep::None, |(input, undo)| InverseStep::Arithmetic(input, undo)),
        Operation::Call { method: Method::WithInverse, .. } => explicit_inverse(&cell.formula, fetch)?
            .map_or(InverseStep::None, InverseStep::Explicit),
        _ => InverseStep::None,
    };
    let _ = cell.inverse_step.set(step.clone());
    Ok(step)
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
    let (_, value) = fetch.read(&input)?;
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

/// Which single input an explicit inverse may recover. Once two distinct
/// leaves are known, the others cannot change the decision.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum MetricLeaves {
    None,
    One(CellId),
    Several,
}

pub(crate) fn metric_leaves(cell: &CellId, fetch: &mut Fetch) -> Result<MetricLeaves> {
    let entry = fetch.cell(cell)?;
    leaves(cell, &entry, fetch)
}

fn leaves(cell: &CellId, entry: &crate::storage::GraphCell, fetch: &mut Fetch) -> Result<MetricLeaves> {
    use MetricLeaves::{None, One, Several};
    if let Some(result) = entry.metric_leaves.get() {
        return Ok(*result);
    }
    let mut result = None;
    if matches!(entry.result.value, Value::Metric(_)) {
        if !value_operation(&entry.formula) {
            result = One(*cell);
        } else {
            for input in cells(&entry.formula) {
                let nested = metric_leaves(&input, fetch)?;
                result = match (result, nested) {
                    (None, leaves) | (leaves, None) => leaves,
                    (One(a), One(b)) if a == b => One(a),
                    _ => Several,
                };
                if result == Several {
                    break;
                }
            }
        }
    }
    let _ = entry.metric_leaves.set(result);
    Ok(result)
}

/// The single metric input of a `with_inverse` forward formula, or the
/// diagnostic for a formula with none or several.
pub(crate) fn forward_input(
    forward: &CellId,
    fetch: &mut Fetch,
) -> Result<std::result::Result<CellId, String>> {
    let (formula, _) = fetch.read(forward)?;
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
        // The formula is the metric itself: its inverse is the identity.
        if matches!(metric_leaves(forward, fetch)?, MetricLeaves::One(input) if input == *forward) {
            return Ok(Err(
                "with_inverse: формула — сама метрика, без преобразования; её обратная тождественна, with_inverse не нужен (колонка читается прямо)".into(),
            ));
        }
        return Ok(Err(
            "with_inverse: формула должна быть выражением от одной метрики и литералов".into(),
        ));
    }
    Ok(match metric_leaves(forward, fetch)? {
        MetricLeaves::One(input) => Ok(input),
        MetricLeaves::None => Err("with_inverse: у формулы нет входа-метрики".into()),
        MetricLeaves::Several => Err(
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
        invertibility(metric, &mut self.fetch())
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
