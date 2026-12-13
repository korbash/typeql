//! Physical choices belong to this request. A static proposal checks that
//! selected intermediates can be built independently. The actual published
//! lineage and input definitions are checked again at the pinned boundary.
use super::{address, Fill, Planner, Result, Target};
use crate::{
    sql::{
        planner::refresh_reads::{self, RefreshReads},
        refresh_write,
    },
    storage::LocalCells,
    CoreError,
};
use std::collections::{BTreeMap, BTreeSet};
use typeql_protocol::refresh::{
    Action, Address, Definition, Discovery, Interval, ReadEquation, RefreshPlan,
};

fn reads_for(target: &Target) -> RefreshReads {
    RefreshReads::new(address(&target.definition.address))
}

fn exclude(reads: &mut RefreshReads, scan: String) {
    reads.dependencies.insert(scan, vec![reads.target.clone()]);
}

impl Planner<'_> {
    fn scans(&self, target: &Target, reads: &RefreshReads) -> Result<Vec<String>> {
        refresh_reads::sources(
            self.store,
            &LocalCells::new(),
            &target.root,
            &target.expressions,
            reads,
        )
    }

    pub(super) fn sources(&self) -> Result<(Vec<Address>, Vec<ReadEquation>)> {
        let mut reads = reads_for(&self.target);
        if self.base_only {
            for table in self.tables.derived() {
                exclude(&mut reads, address(&table.address));
            }
        }
        let mut excluded = Vec::new();
        loop {
            crate::interrupt::check()?;
            let scans = match refresh_reads::source_columns(
                self.store,
                &LocalCells::new(),
                &self.target.root,
                &self.target.expressions,
                &reads,
            ) {
                Ok(scans) => scans,
                Err(e) if e.invalidates_data_test() => return Err(e),
                Err(e) => {
                    if let Some(limit) = self.target.definition.max_lag {
                        excluded.push(format!(
                            "max_lag={limit}s excludes unknown or excessive lag"
                        ));
                    }
                    excluded.push(e.to_string());
                    return Err(CoreError::UnavailableReference(format!(
                        "independent calculation unavailable: {}",
                        excluded.join(", ")
                    )));
                }
            };
            let mut selected = Vec::new();
            for scan in scans.keys() {
                let table = self.tables.writer(scan)?;
                if matches!(table.representation.fill, Fill::Refresh(_)) {
                    match self.independent(scan) {
                        Ok(()) => {}
                        Err(e) if e.invalidates_data_test() => return Err(e),
                        Err(e) => {
                            // Retry M1–M3 without the dependent address or
                            // any alias. Never let a failed proof authorize it.
                            if reads.dependencies.contains_key(scan) {
                                return Err(e);
                            }
                            exclude(&mut reads, scan.clone());
                            excluded.push(format!("excluded {scan} ({e})"));
                            break;
                        }
                    }
                }
                selected.push(table.address.clone());
            }
            if selected.len() == scans.len() {
                let mut equations = Vec::new();
                for (scan, demand) in scans {
                    equations.extend(self.tables.read_equations(
                        self.store,
                        &scan,
                        demand.as_ref(),
                    )?);
                }
                return Ok((selected, equations));
            }
        }
    }

    /// Walk only selected physical inputs. Each child is planned with all
    /// ancestors denied, so two copies cannot witness each other's validity.
    fn independent(&self, start: &str) -> Result<()> {
        let mut pending = vec![(start.to_owned(), vec![address(&self.table.address)])];
        let mut seen = BTreeSet::new();
        while let Some((scan, mut path)) = pending.pop() {
            crate::interrupt::check()?;
            let table = self.tables.writer(&scan)?;
            if !matches!(table.representation.fill, Fill::Refresh(_)) || !seen.insert(scan.clone())
            {
                continue;
            }
            let target = table.resolve(self.store)?;
            let mut reads = reads_for(&target);
            for ancestor in &path {
                exclude(&mut reads, ancestor.clone());
            }
            path.push(scan);
            for input in self.scans(&target, &reads)? {
                pending.push((input, path.clone()));
            }
        }
        Ok(())
    }

    fn upstream(&self, interval: &Interval) -> Result<Option<Definition>> {
        let scan = address(&interval.to.address);
        let table = self.tables.writer(&scan)?;
        Ok(match table.representation.fill {
            Fill::Unmanaged => None,
            _ => Some(table.resolve(self.store)?.definition),
        })
    }

    pub(super) fn derived(&self, plan: &mut RefreshPlan, state: &Discovery) -> Result<()> {
        use refresh_write::Dialect;
        use typeql_protocol::refresh::Stage;

        let dialect = Dialect::try_from(plan.request.dialect.as_str())?;
        let mut new = reads_for(&self.target);
        let mut old = reads_for(&self.target);
        let mut changed_keys = BTreeMap::new();
        let mut aliases = BTreeSet::new();
        let mut breaking = BTreeSet::new();
        for interval in &state.intervals {
            let expected = self.upstream(interval)?;
            let read = &interval.to.address;
            let scan = address(read);
            if let Some(reason) = unavailable(expected.as_ref(), interval, plan.definition.max_lag)
            {
                plan.action = Action::Unavailable;
                plan.diagnostics
                    .push(format!("refresh: upstream unavailable {scan}: {reason}"));
                return Ok(());
            }
            let dependencies = interval
                .ancestors
                .iter()
                .map(|p| address(&p.address))
                .collect::<Vec<_>>();
            new.dependencies.insert(scan.clone(), dependencies.clone());
            old.dependencies.insert(scan.clone(), dependencies);
            new.pin(&scan, &scan)?;
            if interval.breaking {
                breaking.insert(scan.clone());
            }
            if plan.action == Action::Incremental {
                // A proof that the two cuts are equal is sufficient for
                // ordinary inputs with no journal. Otherwise history must
                // cover both sides of the interval, including old absences.
                if let Some(definition) = expected.filter(|_| interval.history) {
                    let name = dialect.stage(Stage::Before(read));
                    if dialect == Dialect::Sqlite && !aliases.insert(name.to_ascii_uppercase()) {
                        return Err("ambiguous temporary input relation names".into());
                    }
                    old.pin(&scan, &name)?;
                    changed_keys.insert(scan, (read, definition.key));
                } else if interval.from.as_ref() == Some(&interval.to) {
                    old.pin(&scan, &scan)?;
                    old.unchanged.insert(scan);
                } else {
                    plan.action = Action::FullRequired;
                    plan.diagnostics
                        .push(format!("no old snapshot for {scan}, use --full"));
                    return Ok(());
                }
            }
        }
        if plan.action == Action::Verify {
            return Ok(());
        }
        let reset = plan.action == Action::Reset;
        let previous = state
            .previous
            .as_ref()
            .filter(|_| !reset)
            .map(|p| &p.definition);
        let backfill = plan.migration.backfill.iter().cloned().collect();
        let context = |action| refresh_write::Context {
            action,
            old: (action == Action::Incremental).then_some(&old),
            new: &new,
            breaking: &breaking,
            changed_keys: &changed_keys,
            dialect,
            previous,
            backfill: &backfill,
            reevaluate_domain: plan.migration.membership,
        };
        let build = |action| {
            refresh_write::build(
                self.store,
                &LocalCells::new(),
                &self.target.root,
                &self.target.expressions,
                &plan.definition.key,
                context(action),
            )
        };
        match build(if reset { Action::Initial } else { plan.action }) {
            Ok(result) => {
                plan.jobs = result.jobs;
                plan.diagnostics.extend(result.diagnostics);
            }
            Err(error) if plan.action == Action::Incremental && !error.invalidates_data_test() => {
                // Never recommend a full refresh that cannot be computed
                // independently on this same cut.
                build(Action::Full)?;
                plan.action = Action::FullRequired;
                plan.diagnostics.push(format!(
                    "partial calculation unavailable: {error}, use --full"
                ));
            }
            Err(error) => return Err(error),
        }
        Ok(())
    }
}

/// Never read an uninitialized managed table as an ordinary source. The
/// applied formulas and transition assumptions must describe this exact cut.
fn unavailable(
    expected: Option<&Definition>,
    interval: &Interval,
    limit: Option<u64>,
) -> Option<String> {
    if let Some(limit) = limit {
        match interval.lag {
            Some(lag) if lag <= limit => {}
            Some(lag) => return Some(format!("observed lag {lag}s exceeds max_lag {limit}s")),
            None => return Some(format!("unknown observed lag with max_lag {limit}s")),
        }
    }
    if expected != interval.definition.as_ref() {
        return Some("applied input definition does not match the saved publication".into());
    }
    if let Some(definition) = expected {
        if interval.to.version == 0 {
            return Some("no published version".into());
        }
        if let Some(raw) = &definition.input {
            if !interval
                .ancestors
                .iter()
                .any(|p| &p.address == raw && p.version > 0)
            {
                return Some("missing source generation and accepted delivery position".into());
            }
        }
    }
    None
}

#[test]
fn lag_requires_a_known_bound_only_when_limited() {
    let mut input = Interval {
        volume: None,
        from: None,
        to: typeql_protocol::refresh::Position {
            address: Address {
                database: "store".into(),
                table: "rates".into(),
            },
            generation: "snapshot".into(),
            version: 1,
        },
        ancestors: vec![],
        definition: None,
        history: false,
        breaking: false,
        lag: None,
        batches: vec![],
    };
    assert!(unavailable(None, &input, None).is_none());
    assert!(unavailable(None, &input, Some(60)).is_some());
    input.lag = Some(60);
    assert!(unavailable(None, &input, Some(60)).is_none());
    assert!(unavailable(None, &input, Some(59)).is_some());
}
