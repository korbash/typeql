//! A resolved view of the forward equations of a publication. Nothing is
//! persisted here: the selected cells, role paths and row expressions always
//! belong to the same snapshot.
use super::{
    columns, row_key::RowKey, row_slots, Operation, Representation, Result, StaticType, Store, Type,
};
use crate::semantic_plan::subject::{term, Term};
use crate::storage::{CellId, CellInput};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) struct Equation {
    /// Technical slot label, including full expression slots.
    pub label: String,
    pub target: CellId,
    pub term: Term,
    pub expression: Option<CellId>,
    pub columns: BTreeSet<String>,
    pub result: Type,
    /// Present only when the left side is a single physical column.
    pub column: Option<String>,
}

impl Equation {
    pub(crate) fn display_name(&self) -> &str {
        self.column.as_deref().unwrap_or(&self.label)
    }

    /// The metric under a reference is fixed by the logical application.
    /// A similarly named metric on another receiver is not interchangeable.
    pub(crate) fn reference_key(&self, store: &Store) -> Result<Option<Reference<'_>>> {
        let Term::Apply {
            selected,
            domain: Some(domain),
            receiver,
            ..
        } = &self.term
        else {
            return Ok(None);
        };
        Ok(store.invertibility(selected)?.map(|_| Reference {
            key: *selected,
            domain: *domain,
            receiver,
        }))
    }
}

pub(crate) struct Reference<'a> {
    pub key: CellId,
    pub domain: CellId,
    receiver: &'a Term,
}

impl Reference<'_> {
    /// The value a lookup by this exact key can supply.
    pub(crate) fn projected(&self, wanted: &Term) -> Option<(CellId, CellId)> {
        let Term::Apply {
            selected,
            domain: Some(domain),
            receiver,
            ..
        } = wanted
        else {
            return None;
        };
        (*domain == self.domain && receiver.as_ref() == self.receiver)
            .then_some((self.key, *selected))
    }
}

impl Representation {
    pub(crate) fn equations(&self, store: &Store) -> Result<Vec<Equation>> {
        let slots = row_slots(store, self)?
            .into_iter()
            .collect::<BTreeMap<_, _>>();
        let mut result = Vec::new();
        let mut fetch = store.fetch();
        for (label, target) in columns(store, &self.selection.cell(store)?)? {
            let StaticType::Metric(dtype) = store.require_result(&target)?.r#type else {
                return Err("a physical equation requires a metric".into());
            };
            let expression = slots.get(&label).copied();
            let column = match expression {
                Some(id) => match store.require_cell(&id)?.formula.operation.clone() {
                    Operation::RowColumn(name) => Some(name),
                    _ => None,
                },
                None => Some(label.clone()),
            };
            let columns = match expression {
                Some(id) => physical_inputs(store, id)?,
                None => BTreeSet::from([label.clone()]),
            };
            result.push(Equation {
                label,
                target,
                term: term(&target, &mut fetch)?,
                expression,
                columns,
                result: dtype.result,
                column,
            });
        }
        Ok(result)
    }
}

/// A row key may be explicit and refer to raw, unbound columns. Such a key
/// distinguishes local rows but carries no proof of shared fact identity.
#[derive(PartialEq)]
pub(crate) struct KeySubjects(Vec<(Vec<String>, Term)>);

impl RowKey {
    pub(crate) fn subjects(
        &self,
        store: &Store,
        slots: &[Equation],
    ) -> Result<Option<KeySubjects>> {
        let mut parts = Vec::new();
        for part in &self.parts {
            let key = term(&part.metric, &mut store.fetch())?;
            if !slots
                .iter()
                .any(|slot| slot.column.as_ref() == Some(&part.column) && slot.term == key)
            {
                return Ok(None);
            }
            parts.push((part.role.clone(), key));
        }
        Ok(Some(KeySubjects(parts)))
    }
}

impl KeySubjects {
    pub(crate) fn contains(&self, term: &Term) -> bool {
        self.0.iter().any(|(_, subject)| subject == term)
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

#[test]
fn projected_value_requires_the_same_receiver_and_declaration_domain() {
    use std::sync::Arc;
    let receiver = Term::Leaf(CellId::fixture("buyer"));
    let key = CellId::fixture("id");
    let domain = CellId::fixture("User");
    let reference = Reference {
        receiver: &receiver,
        key,
        domain,
    };
    let projection = |receiver, domain| Term::Apply {
        function: Arc::new(Term::Leaf(CellId::fixture("country"))),
        selected: CellId::fixture("country"),
        domain: Some(domain),
        receiver: Arc::new(receiver),
    };
    assert_eq!(
        reference.projected(&projection(receiver.clone(), domain)),
        Some((key, CellId::fixture("country")))
    );
    assert!(reference
        .projected(&projection(Term::Leaf(CellId::fixture("seller")), domain))
        .is_none());
    assert!(reference
        .projected(&projection(receiver.clone(), CellId::fixture("Provider")))
        .is_none());
}
