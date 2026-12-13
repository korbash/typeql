//! A stored result implements its formulas only under the bindings used to
//! produce it. Validate the actual recipe of each publication in the cut,
//! even when the planner would choose a different implementation today.
use super::{address, migration, Fill, Planner, Result, Tables};
use std::collections::{BTreeMap, BTreeSet};
use typeql_protocol::refresh::{AppliedInput, Discovery, Position};

impl Planner<'_> {
    /// The protocol checks that publications describe exactly the supplied
    /// cut, including shared ancestors. Only the owner can check the saved
    /// declarations against those applied definitions and read equations.
    pub(super) fn check_inputs(&self, state: &Discovery, dialect: &str) -> Result<()> {
        for input in &state.intervals {
            let scan = address(&input.to.address);
            if let Some(reason) = lag_error(self.target.definition.max_lag, input.lag) {
                return Err(format!("{scan}: {reason}").into());
            }
            let table = self.tables.writer(&scan)?;
            if matches!(table.representation.fill, Fill::Unmanaged) {
                if input.definition.is_some() {
                    return Err(format!("{scan}: managed input has no matching writer").into());
                }
                continue;
            }
            let publications = input
                .publications
                .iter()
                .map(|applied| (&applied.publication, applied))
                .collect::<BTreeMap<_, _>>();
            let Some(root) = publications.get(&input.to) else {
                return Err(format!("{scan}: missing publication at selected position").into());
            };
            if input.definition.as_ref() != Some(&root.definition) {
                return Err(format!("{scan}: missing or mismatched input definition").into());
            }
            for applied in publications.values() {
                crate::interrupt::check()?;
                self.check_publication(applied, &publications, dialect)?;
            }
        }
        Ok(())
    }

    fn check_publication(
        &self,
        applied: &AppliedInput,
        publications: &BTreeMap<&Position, &AppliedInput>,
        dialect: &str,
    ) -> Result<()> {
        let scan = address(&applied.publication.address);
        if applied.publication.version == 0 {
            return Err(format!("{scan}: no published version").into());
        }
        let table = self.tables.writer(&scan)?;
        let expected = match table.representation.fill {
            Fill::Changes(_) => table.source_definition(self.store, dialect)?,
            Fill::Refresh(_) => {
                let mut expected = table.resolve(self.store)?.definition;
                expected.catalogs =
                    Tables::catalogs(self.store, applied.definition.catalogs.keys())?;
                expected
            }
            Fill::Unmanaged => {
                return Err(format!("{scan}: managed input has no matching writer").into())
            }
        };
        if expected != applied.definition {
            return Err(format!(
                "{scan}: applied input definition does not match the saved publication"
            )
            .into());
        }
        if let Some(raw) = &expected.input {
            if !matches!(applied.positions.as_slice(), [p] if &p.address == raw && p.version > 0) {
                return Err(format!("{scan}: missing accepted delivery position").into());
            }
            return Ok(());
        }

        // Never reconstruct provenance by planning an unconstrained new
        // read. Use the actual positions and physical column demand recorded
        // on this publication, including ordinary tables behind other copies.
        let mut demand = BTreeMap::<_, BTreeSet<_>>::new();
        for eq in applied.read_equations.iter().filter(|eq| eq.used) {
            demand
                .entry(&eq.address)
                .or_default()
                .extend(eq.columns.iter().cloned());
        }
        let mut equations = Vec::new();
        for position in &applied.positions {
            crate::interrupt::check()?;
            let source = address(&position.address);
            let writer = self.tables.writer(&source)?;
            let managed = !matches!(writer.representation.fill, Fill::Unmanaged);
            if managed != publications.contains_key(position) {
                return Err(
                    format!("{scan}: missing or unexpected publication for {source}").into(),
                );
            }
            let Some(columns) = demand.get(&position.address) else {
                return Err(format!("{scan}: missing read equations for {source}").into());
            };
            equations.extend(self.tables.read_equations(
                self.store,
                &source,
                Some(columns),
                dialect,
            )?);
        }
        if !migration::compatible_reads(&applied.read_equations, &equations) {
            return Err(
                format!("{scan}: applied read equations or recovered identity changed").into(),
            );
        }
        Ok(())
    }
}

fn lag_error(limit: Option<u64>, lag: Option<u64>) -> Option<String> {
    let limit = limit?;
    match lag {
        Some(lag) if lag <= limit => None,
        Some(lag) => Some(format!("observed lag {lag}s exceeds max_lag {limit}s")),
        None => Some(format!("unknown observed lag with max_lag {limit}s")),
    }
}

#[test]
fn lag_requires_a_known_bound_only_when_limited() {
    assert!(lag_error(None, None).is_none());
    assert!(lag_error(Some(60), None).is_some());
    assert!(lag_error(Some(60), Some(60)).is_none());
    assert!(lag_error(Some(59), Some(60)).is_some());
}
