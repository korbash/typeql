//! Check shared SQLite inputs within one proposed or already published cut.
use super::*;

/// A SQLite cut needs one position per physical address. An ordinary
/// position pins a typed bag of rows and leaves scan order unspecified.
/// Within one cut, every order-sensitive observation of that position
/// must come from the same publication. A diamond reuses that observation.
/// A new direct scan has no prior publication to share with another reader.
#[derive(Default)]
pub struct SqliteLineage {
    positions: BTreeMap<(String, String), Position>,
    observations: BTreeMap<Position, Option<Position>>,
}

impl SqliteLineage {
    fn pin(&mut self, input: &Position) -> bool {
        self.positions
            .entry(input.address.sqlite_key())
            .or_insert_with(|| input.clone())
            == input
    }

    pub(super) fn inputs<'a>(
        &mut self,
        target: &Address,
        inputs: impl Iterator<Item = &'a Position>,
    ) -> bool {
        let excluded = target.sqlite_key();
        for input in inputs {
            if input.address.sqlite_key() == excluded || !self.pin(input) {
                return false;
            }
        }
        true
    }

    fn observe(&mut self, input: &Position, reader: Option<&Position>) -> bool {
        self.observations
            .entry(input.clone())
            .or_insert_with(|| reader.cloned())
            .as_ref()
            == reader
    }

    pub(super) fn publications<'a>(&mut self, cut: impl Iterator<Item = &'a AppliedInput>) -> bool {
        let managed = cut.map(|p| (&p.publication, p)).collect::<BTreeMap<_, _>>();
        managed
            .values()
            .filter(|p| p.definition.input.is_none() && !p.order_independent)
            .all(|p| {
                p.positions.iter().all(|input| {
                    managed.contains_key(input) || self.observe(input, Some(&p.publication))
                })
            })
    }

    /// Check physical names across the whole cut, including hidden ancestors.
    /// Two spellings must never identify two snapshots of one SQLite table.
    pub fn compatible(
        &mut self,
        target: &Address,
        inputs: &[Interval],
        stored: Option<&RefreshReceipt>,
    ) -> bool {
        if !self.inputs(
            target,
            inputs
                .iter()
                .flat_map(|i| std::iter::once(&i.to).chain(&i.ancestors)),
        ) {
            return false;
        }
        if let Some(receipt) = stored {
            if !self.pin(&receipt.publication) {
                return false;
            }
            if receipt.definition.input.is_some() {
                return true;
            }
        }
        let mut direct = inputs.iter().filter(|i| i.definition.is_none());
        (stored.is_some_and(|r| r.order_independent)
            || direct.all(|i| self.observe(&i.to, stored.map(|r| &r.publication))))
            && self.publications(inputs.iter().flat_map(|i| &i.publications))
    }
}

impl Address {
    /// SQLite folds only ASCII in identifiers. Preserve the logical names
    /// and component boundaries in all stored and reported addresses.
    pub fn sqlite_key(&self) -> (String, String) {
        (
            self.database.to_ascii_lowercase(),
            self.table.to_ascii_lowercase(),
        )
    }
}
