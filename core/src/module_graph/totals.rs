//! Totals in formulas over facts (semantics §6). An aggregate without `by` and
//! an expression built only from such have the domain `Unit`. Every fact reaches
//! `Unit` in exactly one way, so a total read on the current fact of another
//! domain means its value at `tq.unit`, one constant on all those facts.
//!
//! [`Graph::lift_totals`] is the only place that applies the rule: every
//! expression, field body and filter passes through it, and [`operands`] is the
//! only list of the inputs a construct reads on the current fact.
use super::*;
use crate::operations::{BasicMethod, Evaluation};
use crate::semantic_plan::identity::{BaseIdentity, BuiltinKind};
use crate::storage::CellInput;
use cell_operation::{Argument, Datum, Method, SetRecipe, TableKey};

/// Where a value is defined, from the narrowest claim to the widest. Read from
/// its recipe alone: names and types may change in a later wave that does not
/// execute this file again. A combination reaches as far as its widest operand.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Reach {
    /// A literal or a parameter.
    Constant,
    /// A value already taken at `tq.unit`.
    Taken,
    /// The domain is exactly `Unit`.
    Total,
    Facts,
}

/// The inputs a construct reads on one common fact.
#[derive(Default)]
struct Operands {
    /// The receiver dimension that declares the fact. It is no value.
    scope: Option<usize>,
    values: Vec<usize>,
}

fn operands(formula: &CellFormula) -> Operands {
    let from = |first: usize| {
        (first..formula.inputs.len())
            .filter(|index| matches!(formula.inputs[*index], CellInput::Cell(_)))
            .collect::<Vec<_>>()
    };
    let one = |index: usize| from(index).into_iter().take(1).collect();
    let (scope, values) = match &formula.operation {
        Operation::Binary { .. }
        | Operation::Unary(_)
        | Operation::Product { .. }
        | Operation::Refine(_) => (None, from(0)),
        Operation::Case => (Some(0), from(1)),
        Operation::Formula { .. } => (Some(0), one(1)),
        // The selected definitions are functions, not values on this fact.
        Operation::Member(_) | Operation::PiecewiseMember(_) => (None, one(0)),
        Operation::Call { method, .. } => match method.evaluator() {
            // A function and its argument: only the latter is read here.
            Evaluation::Apply | Evaluation::Lookup => (None, one(1)),
            // The other inputs of a test are populations.
            Evaluation::Membership | Evaluation::Inverse => (None, one(0)),
            Evaluation::Identity => (None, from(0)),
            Evaluation::Basic(BasicMethod::Special) => match method {
                Method::Filter => (Some(0), from(1)),
                // The other inputs are a type and a literal.
                Method::AsType | Method::Literal => (None, one(0)),
                _ => (None, from(0)),
            },
            Evaluation::Basic(_) => (None, from(0)),
            // An aggregate, a window or a ranking reads the facts of its own
            // source, and checks its keys against that source itself.
            _ => (None, Vec::new()),
        },
        _ => (None, Vec::new()),
    };
    Operands { scope, values }
}

fn unit_set(operation: &Operation) -> bool {
    matches!(
        operation,
        Operation::Set(SetRecipe::Base(BaseIdentity::Builtin(BuiltinKind::Unit)))
    )
}

/// The reach of a recipe that does not depend on its operands.
fn own_reach(formula: &CellFormula) -> Option<Reach> {
    let grouped = |arguments: &[Argument]| {
        arguments.iter().any(|argument| {
            argument
                .table()
                .and_then(|options| options.get(&TableKey::Name("by".into())))
                .is_some_and(|key| *key != Argument::NULL)
        })
    };
    match &formula.operation {
        operation if unit_set(operation) => Some(Reach::Total),
        Operation::Literal(_) | Operation::TypedLiteral { .. } | Operation::LiftLiteral => {
            Some(Reach::Constant)
        }
        Operation::Unit => Some(Reach::Taken),
        Operation::Call { method, arguments } => match method.evaluator() {
            Evaluation::Parameter => Some(Reach::Constant),
            Evaluation::Aggregate if grouped(arguments) => Some(Reach::Facts),
            Evaluation::Aggregate => Some(Reach::Total),
            // A subset of a dimension is never exactly `Unit`.
            _ if *method == Method::Filter => Some(Reach::Facts),
            _ => None,
        },
        _ => None,
    }
    .or_else(|| operands(formula).values.is_empty().then_some(Reach::Facts))
}

fn cell_at(formula: &CellFormula, index: usize) -> Option<CellId> {
    match formula.inputs.get(index) {
        Some(CellInput::Cell(cell)) => Some(*cell),
        _ => None,
    }
}

fn recipe(cell: &CellId) -> Result<CellFormula> {
    crate::context::with(|c| c.store.formula(cell))?.ok_or_else(|| "missing operand formula".into())
}

fn call(method: Method, arguments: Vec<Argument>, inputs: Vec<CellId>) -> Result<CellId> {
    complete(CellFormula {
        operation: Operation::Call { method, arguments },
        inputs: inputs.into_iter().map(CellInput::Cell).collect(),
    })
}

/// A literal as the metric that `tq.value` builds, so that a case of literals
/// alone is a value as well. Any other cell stays.
fn constant(cell: CellId) -> Result<CellId> {
    if !matches!(
        recipe(&cell)?.operation,
        Operation::Literal(_) | Operation::TypedLiteral { .. }
    ) {
        return Ok(cell);
    }
    let any = type_cell_for(&crate::semantic_plan::Type::any(), &mut complete)?;
    complete(CellFormula {
        operation: Operation::LiftLiteral,
        inputs: vec![CellInput::Cell(any), CellInput::Cell(cell)],
    })
}

fn unit_value() -> Result<CellId> {
    complete(CellFormula {
        operation: Operation::Unit,
        inputs: vec![],
    })
}

impl Graph {
    fn reach(&self, cell: &CellId) -> Result<Reach> {
        let mut pending = vec![*cell];
        while let Some(next) = pending.last().copied() {
            crate::interrupt::check()?;
            if self.reaches.borrow().contains_key(&next) {
                pending.pop();
                continue;
            }
            let formula = recipe(&next)?;
            let reach = match own_reach(&formula) {
                Some(reach) => reach,
                None => {
                    let Operands { scope, values } = operands(&formula);
                    let known = self.reaches.borrow();
                    let mut widest = Reach::Constant;
                    let mut unknown = Vec::new();
                    for index in scope.into_iter().chain(values) {
                        let Some(operand) = cell_at(&formula, index) else {
                            continue;
                        };
                        match known.get(&operand) {
                            Some(reach) => widest = widest.max(*reach),
                            None => unknown.push(operand),
                        }
                    }
                    drop(known);
                    if !unknown.is_empty() {
                        pending.extend(unknown);
                        continue;
                    }
                    // A metric read by name keeps its declared domain, also on
                    // `tq.Unit` itself.
                    let named = matches!(
                        formula.operation,
                        Operation::Member(_) | Operation::PiecewiseMember(_)
                    );
                    match cell_at(&formula, 0).filter(|_| named && widest == Reach::Total) {
                        Some(receiver) if unit_set(&recipe(&receiver)?.operation) => Reach::Facts,
                        _ => widest,
                    }
                }
            };
            self.reaches.borrow_mut().insert(next, reach);
            pending.pop();
        }
        Ok(self.reaches.borrow()[cell])
    }

    /// The value of a total at `tq.unit`: the aggregates of its recipe applied
    /// there and combined as written. Each shared part is built once.
    fn at_unit(&self, total: CellId) -> Result<CellId> {
        let mut pending = vec![total];
        while let Some(next) = pending.last().copied() {
            crate::interrupt::check()?;
            if self.taken.borrow().contains_key(&next) {
                pending.pop();
                continue;
            }
            let mut formula = recipe(&next)?;
            let mut unknown = Vec::new();
            for index in operands(&formula).values {
                let Some(operand) = cell_at(&formula, index) else {
                    continue;
                };
                if self.reach(&operand)? != Reach::Total {
                    continue;
                }
                match self.taken.borrow().get(&operand) {
                    Some(value) => formula.inputs[index] = CellInput::Cell(*value),
                    None => unknown.push(operand),
                }
            }
            if !unknown.is_empty() {
                pending.extend(unknown);
                continue;
            }
            let value = if unit_set(&formula.operation) {
                unit_value()?
            } else if own_reach(&formula).is_some() {
                call(
                    Method::At,
                    vec![Argument::Input(1)],
                    vec![next, unit_value()?],
                )?
            } else {
                Self::complete_taken(formula)?
            };
            self.taken.borrow_mut().insert(next, value);
            pending.pop();
        }
        Ok(self.taken.borrow()[&total])
    }

    fn complete_taken(formula: CellFormula) -> Result<CellId> {
        match formula.operation {
            // A case is written on a dimension, here on `tq.Unit`. Its value
            // there is a choice between constants: an unknown condition does
            // not match, as in the case.
            Operation::Case => {
                let cells = (1..formula.inputs.len())
                    .map(|index| constant(cell_at(&formula, index).ok_or("invalid case input")?))
                    .collect::<Result<Vec<_>>>()?;
                let (default, branches) = cells.split_last().ok_or("case has no default")?;
                branches.chunks(2).rev().try_fold(*default, |rest, branch| {
                    let matches = call(
                        Method::Coalesce,
                        vec![Argument::Scalar(Datum::Boolean(false))],
                        vec![branch[0]],
                    )?;
                    call(
                        Method::Choose,
                        vec![Argument::Input(1), Argument::Input(2)],
                        vec![matches, branch[1], rest],
                    )
                })
            }
            // The receiver moved. Select on the new one as a save would.
            Operation::Member(_) | Operation::PiecewiseMember(_) => {
                let selected = crate::context::with(|c| {
                    cell_evaluator()?.select_decision(&formula, c.store.names(), c.store.fetch())
                })?
                .formula;
                match Self::normalized_read(&selected)? {
                    Some(cell) => Ok(cell),
                    None => complete(selected),
                }
            }
            _ => match Self::normalized_read(&formula)? {
                Some(cell) => Ok(cell),
                None => complete(formula),
            },
        }
    }

    /// Replace the totals a construct reads on facts of another domain by their
    /// values at `tq.unit`. Totals combined with each other are replaced as
    /// well: each may aggregate a source of its own, and only their values
    /// have a common fact. Any other construct over `Unit` stays as written.
    pub(super) fn lift_totals(&self, mut formula: CellFormula) -> Result<CellFormula> {
        // `f:at(tq.unit)` written on a composite total is the same value.
        if let Operation::Call {
            method: Method::At, ..
        } = formula.operation
        {
            if let (Some(function), Some(argument)) = (cell_at(&formula, 0), cell_at(&formula, 1)) {
                let composite = recipe(&function)?;
                if argument == unit_value()? && own_reach(&composite).is_none() {
                    match self.reach(&function)? {
                        Reach::Total => return recipe(&self.at_unit(function)?),
                        Reach::Taken => return Ok(composite),
                        Reach::Constant | Reach::Facts => {}
                    }
                }
            }
            return Ok(formula);
        }
        let Operands { scope, values } = operands(&formula);
        if scope.is_none() && values.len() < 2 {
            return Ok(formula);
        }
        let mut reaches = Vec::with_capacity(values.len());
        for index in &values {
            let operand = cell_at(&formula, *index).expect("operands are cells");
            reaches.push((*index, operand, self.reach(&operand)?));
        }
        let scope = scope.and_then(|index| cell_at(&formula, index));
        let mut facts = reaches.iter().any(|(_, _, reach)| *reach == Reach::Facts);
        if let Some(scope) = &scope {
            facts |= self.reach(scope)? == Reach::Facts;
        }
        let totals = reaches
            .iter()
            .filter(|(_, _, reach)| *reach == Reach::Total);
        if !facts && (scope.is_some() || totals.count() < 2) {
            return Ok(formula);
        }
        let filter = matches!(
            formula.operation,
            Operation::Call {
                method: Method::Filter,
                ..
            }
        );
        for (index, operand, reach) in reaches {
            let mut value = match reach {
                Reach::Total => self.at_unit(operand)?,
                _ => operand,
            };
            // A filter keeps the facts on which its condition is defined.
            // State the constant condition on the filtered facts.
            if let Some(scope) =
                scope.filter(|_| filter && matches!(reach, Reach::Total | Reach::Taken))
            {
                value = complete(CellFormula {
                    operation: Operation::Formula { unique: false },
                    inputs: vec![CellInput::Cell(scope), CellInput::Cell(value)],
                })?;
            }
            formula.inputs[index] = CellInput::Cell(value);
        }
        Ok(formula)
    }
}
