//! Compile one raw publication. No fictitious execution, prior receipt,
//! refresh interval or decision to advance the materialized history.
use super::*;
use crate::refresh::HistoryDelivery;
use typeql_protocol::refresh::{fingerprint, validate_batches, HistoryRegistry, SchemaProfile};

impl PublishedModel {
    /// The adapter pins the published predecessor, validates its chain,
    /// formats and schema approvals, and provides the same protected cut to
    /// every job. The patch is only the new pairs for the publication index.
    pub fn history_delivery(
        &self,
        preview: &RefreshPlan,
        generation: &str,
        registry: &HistoryRegistry,
    ) -> Result<HistoryDelivery> {
        preview.validate()?;
        let request = &preview.request;
        if request.discovery.is_some()
            || request.scope.is_none()
            || preview.action != Action::Ingest
            || preview.definition.history.is_none()
        {
            return Err("delivery requires a scoped static history proposal".into());
        }
        self.with_reader(|store| {
            let tables = Tables::load_for(store, &request.target, &request.dialect)?;
            let table = tables.target(&request.target)?;
            let mut planner = Planner {
                store,
                tables: &tables,
                table,
                target: table.resolve_for(store, &request.dialect)?,
                base_only: false,
            };
            // Recompute the sealed proposal on this very reader. Its
            // check definitions, aliases and catalog contents must match.
            if planner.build(request)? != *preview {
                return Err("changed history delivery proposal".into());
            }
            planner.delivery_jobs(preview, generation, registry)
        })
    }
}

impl Planner<'_> {
    fn delivery_jobs(
        &self,
        plan: &RefreshPlan,
        generation: &str,
        registry: &HistoryRegistry,
    ) -> Result<HistoryDelivery> {
        let d = &plan.definition;
        let history = d.history.as_ref().ok_or("missing history contract")?;
        let source = d.input.as_ref().ok_or("missing history input")?;
        let [draft] = registry.batches.as_slice() else {
            return Err("expected exactly one history delivery".into());
        };
        if generation != fingerprint(source)
            || draft.kind == BatchKind::Snapshot
                && !draft
                    .parts
                    .iter()
                    .map(|p| &p.version)
                    .eq(history.branches.keys())
        {
            return Err("wrong delivery generation or incomplete history snapshot".into());
        }
        let batches = registry.summaries(source)?;
        validate_batches(draft.batch_id.saturating_sub(1), &batches)?;
        let dialect = &plan.request.dialect;
        let profile = SchemaProfile::try_from(dialect.as_str())?;
        for part in &draft.parts {
            // summaries() bound every part to this exact schema version.
            d.validate_history_schema(&registry.formats[&part.schema_version], profile)?;
        }
        let schema = refresh_input::Schema::for_source(
            self.store,
            &self.table.binding,
            &self.table.representation,
            d,
            &self.target.columns,
            dialect,
        )?;
        let mut jobs = refresh_input::history_ingest(&schema, &batches[0], generation)?;
        let mut lookups = BTreeSet::new();
        let mut probes = BTreeSet::new();
        let (reads, checks, catalogs) = self.tables.source_integrity(
            self.store,
            self.table,
            dialect,
            refresh_integrity::HistoryScope::Delivery {
                batch: draft.batch_id,
                lookups: &mut lookups,
                probes: &mut probes,
            },
        )?;
        if !reads
            .iter()
            .eq(plan.check_reads.iter().map(|(address, _)| address))
            || Tables::catalogs(self.store, &catalogs)? != d.catalogs
        {
            return Err("changed delivery integrity inputs".into());
        }
        for mut check in checks {
            check.id = format!("batch_{}_{}", draft.batch_id, check.id);
            jobs.push(check);
        }
        let mut budget = typeql_protocol::protocol::MAX_MESSAGE_BYTES - 4096;
        charge_batch(&mut budget, &jobs, &batches, 0)?;
        Ok(HistoryDelivery {
            jobs,
            lookups,
            probes,
        })
    }
}
