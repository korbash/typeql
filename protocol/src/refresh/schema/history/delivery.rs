//! A server transition belongs to the published source sequence. The
//! history consumer can reach that boundary in any number of refreshes.
use super::*;

impl Definition {
    /// Check one server draft against the authenticated predecessors of
    /// every branch. The adapter verifies the journal, pins the offered
    /// timestamp and supplies only owner approvals for this delivery.
    /// Any blocking decision prevents publication of the whole manifest.
    pub fn delivery_changes(
        &self,
        registry: &HistoryRegistry,
        scope: &AccessScope,
        position: &Position,
        profile: SchemaProfile,
    ) -> Result<Vec<SchemaChange>, String> {
        require(
            self.input.as_ref() == Some(&position.address)
                && position.address.valid()
                && !position.generation.trim().is_empty()
                && position.version > 0
                && matches!(registry.batches.as_slice(), [b] if b.batch_id == position.version),
            "expected one pinned history delivery",
        )?;
        let after = position.version - 1;
        let summaries = registry.summaries(&position.address)?;
        validate_batches(after, &summaries)?;
        let boundary = Boundary::delivery(self, registry, scope, profile, after)?;
        let changes = self.transitions(
            registry,
            position,
            &summaries,
            profile,
            Validation::Current,
            boundary,
        )?;
        check_confirmations(&changes, &registry.confirmations)?;
        Ok(changes)
    }
}

pub(super) enum Boundary {
    Refresh(String),
    Delivery {
        contract: String,
        /// Branch -> digest of the complete manifest at its last use.
        latest: BTreeMap<u64, String>,
    },
}

impl Boundary {
    pub(super) fn delivery(
        def: &Definition,
        registry: &HistoryRegistry,
        scope: &AccessScope,
        profile: SchemaProfile,
        after: u64,
    ) -> Result<Self, String> {
        let history = def.history.as_ref().ok_or("missing history contract")?;
        let manifests = registry
            .delivery_predecessors
            .as_ref()
            .ok_or("missing authenticated delivery predecessors")?;
        require(
            !scope.connection.trim().is_empty()
                && !scope.role.trim().is_empty()
                && !scope.policy.trim().is_empty()
                && manifests.last().map_or(0, |b| b.batch_id) == after
                && manifests.windows(2).all(|p| p[0].batch_id < p[1].batch_id)
                && (after == 0
                    || (registry.previous.len() >= 2 && registry.previous.contains_key(&0))),
            "invalid delivery scope or preceding position",
        )?;
        // A multipart manifest can still be the last use of one branch
        // after another part has been superseded. Only its last uses must
        // resolve to the original format references at this boundary.
        let mut latest = BTreeMap::new();
        let mut owners: BTreeMap<_, _> = registry
            .formats
            .iter()
            .map(|(&number, schema)| (number, schema.version))
            .collect();
        for batch in manifests.iter().rev() {
            batch.manifest_rows()?;
            require(
                batch.batch_id > 0
                    && (batch.batch_id > 1 || batch.kind == BatchKind::Snapshot)
                    && (batch.kind != BatchKind::Snapshot
                        || (batch.parts.len() >= 2 && batch.parts[0].version == 0))
                    && batch.published_at_nanos < 1_000_000_000,
                "invalid predecessor manifest",
            )?;
            let stamp = fingerprint(batch);
            let count = latest.len();
            for part in &batch.parts {
                require(
                    owners
                        .insert(part.schema_version, part.version)
                        .is_none_or(|v| v == part.version),
                    "predecessor schema changed branch",
                )?;
                if let std::collections::btree_map::Entry::Vacant(slot) = latest.entry(part.version)
                {
                    require(
                        history.branches.contains_key(&part.version)
                            && registry
                                .previous
                                .get(&part.version)
                                .is_some_and(|r| r.schema_version == part.schema_version),
                        "predecessor does not match the previous branch format",
                    )?;
                    slot.insert(stamp.clone());
                }
            }
            require(latest.len() > count, "redundant predecessor manifest")?;
        }
        require(
            latest.keys().eq(registry.previous.keys()),
            "missing branch predecessor manifest",
        )?;
        Ok(Self::Delivery {
            contract: fingerprint(&("history delivery", HISTORY_VERSION, profile, scope, def)),
            latest,
        })
    }

    pub(super) fn advance(
        &mut self,
        previous: &BTreeMap<u64, SchemaRef>,
        batch: &HistoryBatch,
        summary: &Batch,
    ) -> String {
        match self {
            Self::Refresh(prefix) => {
                *prefix = fingerprint(&(&*prefix, summary));
                prefix.clone()
            }
            Self::Delivery { contract, latest } => {
                // Every part sees the same preceding formats and manifests.
                // The summary binds the new manifest and all selected layouts.
                let id = fingerprint(&(contract, &*latest, previous, summary));
                let stamp = fingerprint(batch);
                for part in &batch.parts {
                    latest.insert(part.version, stamp.clone());
                }
                id
            }
        }
    }
}
