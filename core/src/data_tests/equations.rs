//! An equation is independent of every other slot that reads none of its
//! physical inputs. A second label for the same column is not evidence.
use super::{fingerprint, origin, untrusted_type, BuiltinKind, ReadAs, Result, TestRelation, Type};
use crate::{
    lua_boundary::DeclarationLocation,
    statistics::{Check, CheckKind, Evidence, Unit},
    storage::{bindings::equations::Equation, Store},
};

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

impl TestRelation<'_> {
    /// The physical inputs must remain comparable even when their logical
    /// promises fail. Reject display encodings of facts, tuples and variants.
    pub(crate) fn scalar(&self, slot: &Equation) -> Result<bool> {
        // A direct column can have a scalar carrier even when the current
        // population proves that its only legal value is NULL.
        let null_column = slot.column.is_some() && slot.result == Type::builtin(BuiltinKind::Null);
        if !null_column && untrusted_type(&slot.result)?.1 != ReadAs::Carrier {
            return Ok(false);
        }
        for column in &slot.columns {
            let Some(declared) = self.columns.get(column) else {
                return Ok(false);
            };
            if untrusted_type(declared)?.1 != ReadAs::Carrier {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// The forward and inverse comparisons share the same exclusion. Drop the
/// tested slot even when it reads no columns (e.g. a constant expression).
#[derive(Clone, Copy)]
pub(crate) enum AllowedInputs<'a> {
    IndependentTable,
    Except(&'a Equation),
}

impl AllowedInputs<'_> {
    pub(crate) fn allows(self, slot: &Equation) -> bool {
        match self {
            Self::IndependentTable => true,
            Self::Except(tested) => tested.label != slot.label && self.disjoint(&slot.columns),
        }
    }

    pub(crate) fn disjoint(self, columns: &std::collections::BTreeSet<String>) -> bool {
        match self {
            Self::IndependentTable => true,
            Self::Except(tested) => tested.columns.iter().all(|denied| {
                columns
                    .iter()
                    .all(|input| !input.eq_ignore_ascii_case(denied))
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        semantic_plan::{identity::BuiltinKind, subject::Term, Type},
        storage::CellId,
    };

    #[test]
    fn excluded_input_cannot_be_reintroduced_by_a_renamed_slot_or_nested_recipe() {
        let make = |label: &str, columns: &[&str]| {
            let target = CellId::fixture(label);
            Equation {
                label: label.to_owned(),
                target,
                term: Term::Leaf(target),
                expression: None,
                columns: columns.iter().map(|name| (*name).to_owned()).collect(),
                result: Type::builtin(BuiltinKind::String),
                column: None,
            }
        };
        let observed = make("receipt", &["HAS_RECEIPT"]);
        let allowed = AllowedInputs::Except(&observed);
        assert!(!allowed.allows(&make("same_input", &["HAS_RECEIPT"])));
        assert!(!allowed.allows(&make("expression", &["STATUS", "HAS_RECEIPT"])));
        assert!(!allowed.allows(&make("receipt", &[])));
        assert!(allowed.allows(&make("independent", &["STATUS"])));
        // A late dependency of the recovered recipe must also be rejected.
        assert!(!allowed.disjoint(&["has_receipt".to_owned()].into()));
    }
}
