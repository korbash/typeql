//! Physical implementations on one exact recovery record. Publication
//! supplies the proofs, freshness and reference constraints restrict the
//! usable record, and a caller decides which of its options to combine.
use super::{BindingCell, CellId, Recovery, RecoveryRead};

#[derive(Clone, Copy, Debug)]
pub(crate) enum RecoveryGoal<'a> {
    Facts,
    Field(&'a str),
    Formula(&'a CellId),
}

/// `index` belongs to this particular record (after any filtering).
/// `cell` is the implementation, or the population for enumeration.
/// Inverse key dependencies are those of this cell (`inverse_functions`).
#[derive(Clone, Copy, Debug)]
pub(crate) struct RecoveryOption<'a> {
    pub index: usize,
    pub read: &'a RecoveryRead,
    pub cell: &'a BindingCell,
}

impl Recovery {
    /// At most one executable recipe per read, in record order. Metadata
    /// about a stored equation alone cannot supply its value.
    pub(crate) fn options<'a>(
        &'a self,
        goal: RecoveryGoal<'a>,
    ) -> impl Iterator<Item = RecoveryOption<'a>> {
        let facts = matches!(goal, RecoveryGoal::Facts).then(|| self.enumerators());
        let fields = match goal {
            RecoveryGoal::Field(name) => Some(self.recipes(name)),
            _ => None,
        };
        let formulas = match goal {
            RecoveryGoal::Formula(key) => Some(self.stored_recipes(key)),
            _ => None,
        };
        facts
            .into_iter()
            .flatten()
            .map(|(index, read)| (index, &read.population))
            .chain(
                fields
                    .into_iter()
                    .flatten()
                    .filter_map(|(index, field)| Some((index, field.cell.as_ref()?))),
            )
            .chain(
                formulas
                    .into_iter()
                    .flatten()
                    .filter_map(|(index, formula)| Some((index, formula.cell.as_ref()?))),
            )
            .map(move |(index, cell)| RecoveryOption {
                index,
                read: &self.reads[index],
                cell,
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::bindings::{FieldDerivation, ReadKind, RecoveryRole, StoredFormula};

    #[test]
    fn only_executable_options_in_read_order() {
        let cell = |slot: &str| BindingCell::named("record", slot);
        let mut record = Recovery {
            role: RecoveryRole::Automatic,
            target: cell("target"),
            target_selection: cell("selection"),
            target_view: Default::default(),
            identity: "id".into(),
            fact_value: vec![],
            reads: vec![],
            parts: vec![],
            discriminator: None,
            sources: Default::default(),
            tables: vec![],
            lookups: vec![],
            stored: vec![],
        };
        let key = CellId::fixture("buyer.country");
        for (name, kind) in [
            ("a", ReadKind::Optional),
            ("b", ReadKind::Part),
            ("c", ReadKind::Whole),
        ] {
            let index = record.reads.len();
            record.reads.push(RecoveryRead {
                source: name.into(),
                binding: name.into(),
                kind,
                population: cell(name),
                fields: vec![FieldDerivation {
                    field: "buyer".into(),
                    subject: "Deal.buyer".into(),
                    rule: "reference".into(),
                    source: Some(name.into()),
                    columns: vec!["BUYER_ID".into()],
                    premises: vec![],
                    keys: vec!["User.id".into()],
                    cell: (kind != ReadKind::Optional).then(|| cell("buyer")),
                }],
            });
            for slot in ["COUNTRY", "DUPLICATE"] {
                record.stored.push(StoredFormula {
                    formula: key,
                    table: name.into(),
                    slot: slot.into(),
                    kind,
                    subject: "buyer.country".into(),
                    read: Some(index),
                    cell: (kind != ReadKind::Part).then(|| cell(slot)),
                    rule: "direct".into(),
                    field: None,
                });
            }
        }
        let describe = |goal| {
            record
                .options(goal)
                .map(|option| (option.index, option.read.kind, option.cell.clone()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            describe(RecoveryGoal::Facts),
            [(2, ReadKind::Whole, cell("c"))]
        );
        assert_eq!(
            describe(RecoveryGoal::Field("buyer")),
            [
                (1, ReadKind::Part, cell("buyer")),
                (2, ReadKind::Whole, cell("buyer"))
            ]
        );
        assert_eq!(
            describe(RecoveryGoal::Formula(&key)),
            [
                (0, ReadKind::Optional, cell("COUNTRY")),
                (2, ReadKind::Whole, cell("COUNTRY"))
            ]
        );
        assert!(describe(RecoveryGoal::Field("country")).is_empty());
        assert!(describe(RecoveryGoal::Formula(&CellId::fixture("seller.country"))).is_empty());
    }
}
