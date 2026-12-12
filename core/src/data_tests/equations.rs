//! An equation is independent of every other slot that reads none of its
//! physical inputs. A second label for the same column is not evidence.
use super::{fingerprint, origin, untrusted_type, ReadAs, Result, TestRelation};
use crate::{
    lua_boundary::DeclarationLocation,
    semantic_plan::{values::StaticType, Type},
    statistics::{Check, CheckKind, Evidence, Unit},
    storage::{bindings, cell_operation::Operation, CellId, CellInput, Store},
};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) struct Equation {
    pub label: String,
    pub target: CellId,
    pub expression: Option<CellId>,
    pub columns: BTreeSet<String>,
    pub result: Type,
    pub scalar: bool,
}

impl Equation {
    pub fn check(
        &self,
        store: &Store,
        relation: &TestRelation<'_>,
        kind: CheckKind,
        description: &str,
    ) -> Result<Check> {
        let representation = relation.representation;
        let declarations = origin(store, relation.binding)?
            .map(|place| DeclarationLocation {
                path: place.path,
                line: place.line,
            })
            .into_iter()
            .collect();
        let id = fingerprint(&(
            kind,
            relation.binding,
            &representation.storage,
            representation.domain.cell(store)?,
            representation.optional,
            &relation.conditions,
            &relation.key,
            &self.columns,
            self.expression,
            self.target,
        ))?;
        let location = if self.expression.is_some() {
            format!(
                "[{}]",
                self.columns.iter().cloned().collect::<Vec<_>>().join(", ")
            )
        } else {
            self.label.clone()
        };
        Ok(Check {
            id,
            kind,
            declarations,
            prerequisites: vec![],
            unit: Unit::Rows,
            guarantee: format!("{}.{} — {description}", representation.name, location),
            evidence: Evidence::NoEvidence {
                reason: "Нет независимого значения на тех же строках таблицы.".into(),
            },
        })
    }
}

/// Follow the *left* expression only. Its domain or the declared type of
/// row.COL cannot introduce another physical input.
fn physical_inputs(store: &Store, expression: CellId) -> Result<BTreeSet<String>> {
    let mut seen = BTreeSet::new();
    let mut columns = BTreeSet::new();
    let mut pending = vec![expression];
    while let Some(cell) = pending.pop() {
        if !seen.insert(cell) {
            continue;
        }
        let formula = store.formula(&cell)?.ok_or("missing slot expression")?;
        match formula.operation {
            Operation::RowColumn(name) => {
                columns.insert(name);
            }
            Operation::Literal(_) | Operation::TypedLiteral { .. } | Operation::Set(_) => {}
            op => {
                let skip = usize::from(matches!(op, Operation::Case | Operation::LiftLiteral));
                pending.extend(formula.inputs.into_iter().skip(skip).filter_map(
                    |input| match input {
                        CellInput::Cell(cell) => Some(cell),
                        _ => None,
                    },
                ));
            }
        }
    }
    Ok(columns)
}

pub(crate) fn equations(
    store: &Store,
    relation: &TestRelation<'_>,
    slots: &BTreeMap<String, CellId>,
) -> Result<Vec<Equation>> {
    let mut result = Vec::new();
    let representation = relation.representation;
    for (label, target) in bindings::columns(store, &representation.selection.cell(store)?)? {
        let StaticType::Metric(dtype) = store.require_result(&target)?.r#type else {
            continue;
        };
        let expression = slots.get(&label).copied();
        let columns = match expression {
            Some(id) => physical_inputs(store, id)?,
            None => BTreeSet::from([label.clone()]),
        };
        let mut scalar = untrusted_type(&dtype.result)?.1 == ReadAs::Carrier;
        for column in &columns {
            let Some(declared) = relation.columns.get(column) else {
                scalar = false;
                break;
            };
            scalar &= untrusted_type(declared)?.1 == ReadAs::Carrier;
        }
        result.push(Equation {
            label,
            target,
            expression,
            columns,
            result: dtype.result,
            scalar,
        });
    }
    Ok(result)
}

#[test]
fn shared_expression_inputs_do_not_provide_independent_evidence() {
    use crate::storage::{
        cell_operation::{Argument, Method},
        CellFormula,
    };
    let store = Store::memory().unwrap();
    let put = |operation, inputs: Vec<CellId>| {
        store
            .cell_put(&CellFormula {
                operation,
                inputs: inputs.into_iter().map(CellInput::Cell).collect(),
            })
            .unwrap()
    };
    let column = |name: &str| put(Operation::RowColumn(name.into()), vec![]);
    let status = column("STATUS");
    let other = column("BACKUP_STATUS");
    let first = put(
        Operation::Call {
            method: Method::Coalesce,
            arguments: vec![Argument::Input(1)],
        },
        vec![status, other],
    );
    let normalized = put(
        Operation::Call {
            method: Method::Lower,
            arguments: vec![],
        },
        vec![first],
    );
    let inputs = physical_inputs(&store, normalized).unwrap();
    assert_eq!(
        inputs,
        BTreeSet::from(["BACKUP_STATUS".into(), "STATUS".into()])
    );
    assert!(!inputs.is_disjoint(&physical_inputs(&store, status).unwrap()));
    assert!(inputs.is_disjoint(&physical_inputs(&store, column("HAS_RECEIPT")).unwrap()));
}
