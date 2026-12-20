//! Compile batch-local integrity checks against accepted history.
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
                target: table.resolve_for(store, &request.dialect, &tables)?,
                base_only: false,
            };
            // Recompute the sealed proposal on this very reader. Its
            // aliases, contract and lookup projection must match.
            if planner.build(request)? != *preview {
                return Err("changed history delivery proposal".into());
            }
            planner.delivery_jobs(preview, generation, registry)
        })
    }
}

impl Planner<'_> {
    pub(super) fn delivery_jobs(
        &self,
        plan: &RefreshPlan,
        generation: &str,
        registry: &HistoryRegistry,
    ) -> Result<HistoryDelivery> {
        let d = &plan.definition;
        let source = d.input.as_ref().ok_or("missing history input")?;
        let [draft] = registry.batches.as_slice() else {
            return Err("expected exactly one history delivery".into());
        };
        if generation != fingerprint(source) {
            return Err("wrong delivery generation".into());
        }
        let batches = registry.summaries(source)?;
        validate_batches(draft.batch_id.saturating_sub(1), &batches)?;
        let dialect = &plan.request.dialect;
        let profile = SchemaProfile::try_from(dialect.as_str())?;
        if registry.trusted && profile != SchemaProfile::Snowflake {
            return Err("trusted batches require Snowflake".into());
        }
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
        let checks = refresh_integrity::source_integrity(
            self.store,
            &self.table.binding,
            &self.table.representation,
            dialect,
            refresh_integrity::HistoryScope::Delivery(
                &d.history
                    .as_ref()
                    .ok_or("missing delivery contract")?
                    .branches,
            ),
        )?;
        for mut check in checks
            .into_iter()
            .chain(self.target.reader_check.iter().cloned())
        {
            check.id = format!("batch_{}_{}", draft.batch_id, check.id);
            jobs.push(check);
        }
        let mut budget = typeql_protocol::protocol::MAX_MESSAGE_BYTES - 4096;
        charge_batch(&mut budget, &jobs, &batches, 0)?;
        Ok(HistoryDelivery { jobs })
    }
}
