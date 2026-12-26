//! Physical choices belong to this request. A static proposal checks that
//! selected intermediates can be built independently. The actual published
//! lineage and input definitions are checked again at the pinned boundary.
use super::{address, Fill, Inputs, Planner, Result, Target};
use crate::{
    sql::{
        planner::refresh_reads::{self, RefreshReads},
        refresh_write::{self, Dialect},
    },
    storage::LocalCells,
    CoreError,
};
use std::collections::{BTreeMap, BTreeSet};
use typeql_protocol::refresh::{Action, Address, Discovery, RefreshPlan};

fn exclude(reads: &mut RefreshReads, scan: String) {
    reads.dependencies.insert(scan, vec![reads.target.clone()]);
}

impl Planner<'_> {
    /// Apply the requested target's lag to every upstream leg, including
    /// independence proofs of intermediate targets and pinned replays.
    fn reads_for(&self, target: &Target, dialect: Dialect) -> RefreshReads {
        let mut reads = RefreshReads::new(address(&target.definition.address), dialect);
        reads.documents = target
            .columns
            .iter()
            .filter_map(|column| Some((column.name.clone(), column.document.clone()?)))
            .collect();
        if matches!(self.table.representation.fill, Fill::Refresh(_)) {
            reads.max_lag = self.table.representation.max_lag;
        }
        reads
    }

    pub(super) fn view_sql(&self, plan: &RefreshPlan) -> Result<String> {
        let dialect = Dialect::try_from(plan.request.dialect.as_str())?;
        let mut reads = self.reads_for(&self.target, dialect);
        reads.bound_catalogs = Some(plan.definition.catalogs.keys().cloned().collect());
        for a in &plan.reads {
            reads.pin(&address(a), &address(a))?;
        }
        refresh_reads::view_sql(
            self.store,
            &self.target.root,
            &self.target.expressions,
            &reads,
        )
    }

    fn scans(&self, target: &Target, reads: &RefreshReads) -> Result<Vec<String>> {
        refresh_reads::sources(
            self.store,
            &LocalCells::new(),
            &target.root,
            &target.expressions,
            reads,
        )
    }

    pub(super) fn sources(&self, dialect: &str) -> Result<Inputs> {
        let sql_dialect = Dialect::try_from(dialect)?;
        let mut reads = self.reads_for(&self.target, sql_dialect);
        if self.base_only {
            for table in self.tables.derived() {
                exclude(&mut reads, address(&table.address));
            }
        }
        let mut excluded = Vec::new();
        loop {
            crate::interrupt::check()?;
            let refresh_reads::SourceDemand {
                scans,
                catalogs,
                numeric_choices,
            } = match refresh_reads::source_columns(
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
                    match self.independent(scan, sql_dialect) {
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
                for (scan, mut demand) in scans {
                    if let Some(columns) = &mut demand {
                        refresh_reads::include_when_arguments(
                            self.store,
                            &self.tables.writer(&scan)?.representation,
                            columns,
                        )?;
                    }
                    equations.extend(self.tables.read_equations(
                        self.store,
                        &scan,
                        demand.as_ref(),
                        dialect,
                    )?);
                }
                return Ok(Inputs {
                    reads: selected,
                    equations,
                    catalogs,
                    numeric_choices,
                    ..Default::default()
                });
            }
        }
    }

    /// Walk only selected physical inputs. Each child is planned with all
    /// ancestors denied, so two copies cannot witness each other's validity.
    fn independent(&self, start: &str, dialect: Dialect) -> Result<()> {
        let mut pending = vec![(start.to_owned(), vec![address(&self.table.address)])];
        let mut seen = BTreeSet::new();
        while let Some((scan, mut path)) = pending.pop() {
            crate::interrupt::check()?;
            let table = self.tables.writer(&scan)?;
            if !matches!(table.representation.fill, Fill::Refresh(_))
                || !seen.insert(dialect.scan_key(&scan))
            {
                continue;
            }
            let target = table.resolve(self.store)?;
            let mut reads = self.reads_for(&target, dialect);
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

    pub(super) fn derived(
        &self,
        plan: &mut RefreshPlan,
        state: &Discovery,
        inputs: &Inputs,
    ) -> Result<()> {
        use typeql_protocol::refresh::Stage;

        let dialect = Dialect::try_from(plan.request.dialect.as_str())?;
        let mut new = self.reads_for(&self.target, dialect);
        new.bound_catalogs = Some(plan.definition.catalogs.keys().cloned().collect());
        let mut old = new.clone();
        let mut changed_keys = BTreeMap::new();
        let mut aliases = BTreeSet::new();
        let mut breaking = BTreeSet::new();
        let mut missing = BTreeMap::new();
        for interval in &state.intervals {
            let expected = interval.definition.clone();
            let read = &interval.to.address;
            let scan = address(read);
            let dependencies = interval
                .ancestors
                .iter()
                .map(|p| address(&p.address))
                .collect::<Vec<_>>();
            new.dependencies.insert(scan.clone(), dependencies.clone());
            old.dependencies.insert(scan.clone(), dependencies);
            // Acceptance can advance between discovery and execution. Bind all
            // history scans to the accepted prefix of this plan, including
            // full recomputations and the upper side of incremental jobs.
            let at = if expected.as_ref().is_some_and(|d| d.history.is_some()) {
                dialect.stage(Stage::At(read))
            } else {
                scan.clone()
            };
            new.pin(&scan, &at)?;
            if interval.breaking {
                breaking.insert(scan.clone());
            }
            if plan.action == Action::Incremental {
                // A proof that the two cuts are equal is sufficient for
                // ordinary inputs with no journal. Otherwise history must
                // cover both sides of the interval, including old absences.
                if let Some(definition) = expected.filter(|_| interval.history) {
                    let name = dialect.stage(Stage::Before(read));
                    if !aliases.insert(dialect.scan_key(&name)) {
                        return Err("ambiguous temporary input relation names".into());
                    }
                    old.pin(&scan, &name)?;
                    changed_keys.insert(scan, (read, definition.key));
                } else if interval.from.as_ref() == Some(&interval.to) {
                    old.pin(&scan, &at)?;
                    old.unchanged.insert(scan);
                } else {
                    // This address remains available for current values only.
                    missing.insert(scan, (read, Vec::new()));
                }
            }
        }
        // An ordinary snapshot pins the bag of rows, not their scan order.
        // Equal positions alone cannot verify a result that observes which
        // numeric representative SQLite chose from that bag.
        let ordinary =
            dialect == Dialect::Sqlite && state.intervals.iter().any(|i| i.definition.is_none());
        let prior_proof = state.previous.as_ref().is_some_and(|p| p.order_independent);
        if plan.action == Action::Verify {
            // Verification reuses the publication, including its original
            // proof. Today's projection cannot certify yesterday's plan.
            plan.order_independent = ordinary && prior_proof;
            if !ordinary || inputs.numeric_choices.is_empty() {
                return Ok(());
            }
        }
        let missing_history = if missing.is_empty() {
            Vec::new()
        } else {
            self.scope_missing(plan, &new, &old, missing)?
        };
        if plan.action == Action::FullRequired {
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
            numeric_choices: &inputs.numeric_choices,
            prove_order: ordinary
                && inputs.numeric_choices.is_empty()
                && (matches!(action, Action::Initial | Action::Full)
                    || (action == Action::Incremental && prior_proof)),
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
                if plan.action != Action::Verify {
                    plan.order_independent = result.order_independent;
                }
                plan.jobs = result.jobs;
                plan.diagnostics.extend(result.diagnostics);
                plan.migration.missing_history = missing_history;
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

    /// Ask the ordinary planner which physical scans each requested
    /// projection actually uses. A slot may join a dimension which neither
    /// enumerates the target nor contributes to any of its other slots.
    fn scope_missing(
        &self,
        plan: &mut RefreshPlan,
        new: &RefreshReads,
        old: &RefreshReads,
        mut missing: BTreeMap<String, (&Address, Vec<String>)>,
    ) -> Result<Vec<(Address, Vec<String>)>> {
        let local = LocalCells::new();
        let key = &self.target.definition.key;
        let mut columns = self
            .target
            .expressions
            .iter()
            .filter(|(name, _, _)| key.contains(name))
            .cloned()
            .collect::<Vec<_>>();
        let sources = |columns: &[_], reads| {
            refresh_reads::sources(self.store, &local, &self.target.root, columns, reads)
        };
        // Even membership needs a physical implementation on the old side.
        // A second independent enumerator may still be available there.
        let covered = if key.is_empty() || missing.len() == plan.reads.len() {
            false
        } else {
            match sources(&columns, old) {
                Ok(_) => true,
                Err(CoreError::UnavailableReference(_)) => false,
                Err(error) => return Err(error),
            }
        };
        if !covered {
            let lost = missing.keys().cloned().collect::<Vec<_>>().join(", ");
            plan.action = Action::FullRequired;
            plan.diagnostics.push(format!(
                "missing history for {lost} prevents independent membership and key comparison, use --full"
            ));
            return Ok(Vec::new());
        }
        for column in &self.target.expressions {
            let name = &column.0;
            if key.contains(name) {
                continue;
            }
            crate::interrupt::check()?;
            columns.push(column.clone());
            let scans = sources(&columns, new)?;
            columns.pop();
            for scan in scans {
                if let Some((_, slots)) = missing.get_mut(&scan) {
                    slots.push(name.clone());
                    if !plan.migration.backfill.contains(name) {
                        plan.migration.backfill.push(name.clone());
                    }
                }
            }
        }
        let mut history = Vec::new();
        for (scan, (read, slots)) in missing {
            if slots.is_empty() {
                plan.action = Action::FullRequired;
                plan.diagnostics.push(format!(
                    "could not isolate impact of missing history for {scan}, use --full"
                ));
                return Ok(Vec::new());
            }
            plan.diagnostics.push(format!(
                "no old snapshot for {scan}, compare {} on the entire current domain",
                slots.join(", ")
            ));
            history.push((read.clone(), slots));
        }
        Ok(history)
    }
}
