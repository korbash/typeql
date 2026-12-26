//! A family field guard is evaluated against candidate labels, before any
//! document is decoded. Only the version projection of this family's full
//! history is a variable. In particular, do not inspect observed rows.
use super::{domain, input, structural_input, unwrapped, Kind, Result};
use crate::{
    datum::Datum,
    operations::Method,
    semantic_plan::values::{StaticType, Value},
    storage::{
        cell_operation::{Argument, Operation, TableKey},
        CellFormula, CellId, CellInput, ReadCells,
    },
};
use std::{cmp::Ordering, collections::BTreeMap};

const GUARD: &str = "family field when requires comparisons of this history's version with integer constants, finite membership or Boolean connectives";
const LABEL: &str = "family field when expects integer version constants";

pub(crate) fn applies(
    predicate: CellId,
    candidate: i64,
    family: CellId,
    fetch: &mut dyn ReadCells,
) -> Result<bool> {
    Guard {
        candidate: Datum::Integer(candidate),
        family,
        fetch,
        answers: BTreeMap::new(),
    }
    .evaluate(predicate)
}

struct Guard<'a> {
    candidate: Datum,
    family: CellId,
    fetch: &'a mut dyn ReadCells,
    // Shared Boolean operands form a DAG. Keep each result only for the
    // duration of a single substitution.
    answers: BTreeMap<CellId, bool>,
}

fn operand(formula: &CellFormula, slot: usize) -> Result<CellId> {
    match formula.inputs.get(slot) {
        Some(CellInput::Cell(cell)) => Ok(*cell),
        _ => Err(GUARD.into()),
    }
}

impl Guard<'_> {
    fn evaluate(&mut self, cell: CellId) -> Result<bool> {
        if let Some(value) = self.answers.get(&cell) {
            return Ok(*value);
        }
        crate::interrupt::charge(1)?;
        let node = self.fetch.cell(&cell)?;
        if let Value::Error(error) = &node.result.value {
            return Err(error.clone().into());
        }
        let answer = match &node.formula.operation {
            Operation::Literal(Datum::Boolean(value)) => *value,
            Operation::Call { method, arguments } => {
                self.call(&node.formula, *method, arguments)?
            }
            _ => return Err(GUARD.into()),
        };
        self.answers.insert(cell, answer);
        Ok(answer)
    }

    fn call(&mut self, formula: &CellFormula, method: Method, args: &[Argument]) -> Result<bool> {
        use Method::*;
        let receiver = input(formula)?;
        match (method, args) {
            (Not, []) => return Ok(!self.evaluate(receiver)?),
            (And | Or, [arg]) => {
                // Validate both operands even if one of them determines the result.
                let left = self.evaluate(receiver)?;
                let right = match arg {
                    Argument::Input(slot) => self.evaluate(operand(formula, *slot)?)?,
                    Argument::Scalar(Datum::Boolean(value)) => *value,
                    _ => return Err(GUARD.into()),
                };
                return Ok(if method == And {
                    left && right
                } else {
                    left || right
                });
            }
            _ => {}
        }
        let Some((states, owner, role)) = structural_input(receiver, self.fetch)? else {
            return Err(GUARD.into());
        };
        // A subset can select the same projection, but its filter could
        // depend on a field of the document we have yet to decode.
        if role != "version"
            || unwrapped(states, self.fetch)? != unwrapped(owner, self.fetch)?
            || !domain(owner, self.fetch)?
                .is_some_and(|d| d.kind == Kind::History && d.declaration == self.family)
        {
            return Err(GUARD.into());
        }
        match (method, args) {
            (Is | IsNot, _) => {
                let mut found = false;
                for arg in args {
                    if let Argument::Table(entries) = arg {
                        for index in 1..=entries.len() {
                            let value = entries.get(&TableKey::Index(index)).ok_or(LABEL)?;
                            found |= self.matches(formula, value)?;
                        }
                    } else {
                        found |= self.matches(formula, arg)?;
                    }
                }
                Ok(found == (method == Is))
            }
            (Eq | Ne | Gt | Gte | Lt | Lte, [arg]) => {
                let order = self.compare(formula, arg)?;
                Ok(match method {
                    Eq => order.is_eq(),
                    Ne => order.is_ne(),
                    Gt => order.is_gt(),
                    Gte => order.is_ge(),
                    Lt => order.is_lt(),
                    Lte => order.is_le(),
                    _ => unreachable!(),
                })
            }
            _ => Err(GUARD.into()),
        }
    }

    fn matches(&mut self, formula: &CellFormula, arg: &Argument) -> Result<bool> {
        if let Argument::Dimension(slot) | Argument::Input(slot) = arg {
            let node = self.fetch.cell(&operand(formula, *slot)?)?;
            // A finite upper bound of a computed set is insufficient:
            // accept only an actual, source-free set of literals.
            if let (Value::Set { source: None, .. }, StaticType::Set(dtype)) =
                (&node.result.value, &node.result.r#type)
            {
                let mut found = false;
                for (_, value) in dtype.finite_literals().ok_or(LABEL)? {
                    found |= self.order(&value)?.is_eq();
                }
                return Ok(found);
            }
        }
        Ok(self.compare(formula, arg)?.is_eq())
    }

    fn compare(&mut self, formula: &CellFormula, arg: &Argument) -> Result<Ordering> {
        match arg {
            Argument::Scalar(value) => self.order(value),
            Argument::Input(slot) => {
                let node = self.fetch.cell(&operand(formula, *slot)?)?;
                match &node.formula.operation {
                    Operation::Literal(value)
                    | Operation::TypedLiteral {
                        value,
                        duration: false,
                        ..
                    } => self.order(value),
                    _ => Err(LABEL.into()),
                }
            }
            _ => Err(LABEL.into()),
        }
    }

    fn order(&self, value: &Datum) -> Result<Ordering> {
        if matches!(value, Datum::Number(n) if n.fract() != 0.0) {
            return Err(LABEL.into());
        }
        self.candidate
            .numeric_order(value)
            .ok_or_else(|| LABEL.into())
    }
}
