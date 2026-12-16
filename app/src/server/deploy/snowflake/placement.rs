//! A slot is provisioned and attested by the owner. The PR supplies neither
//! schema privileges nor SQL to redirect an existing logical publication.
use super::{Candidate, Opened, Plan, Proposal, Result, Spec, View};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use typeql_protocol::refresh::{fingerprint, Address, SchemaProfile, BATCHES_SUFFIX};

const SF: SchemaProfile = SchemaProfile::Snowflake;

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    pub database: String,
    pub control: String,
    pub source: String,
    pub writer: String,
    pub reader: String,
    /// None selects CONTROL._TQ_RUNS for the first generation only.
    pub runs_schema: Option<String>,
}

fn name(s: &str) -> bool {
    !s.is_empty() && s.trim() == s && !s.contains(['.', '"']) && !s.chars().any(char::is_control)
}

impl Layout {
    pub fn contains(&self, schema: &str, address: &Address) -> bool {
        name(&address.table)
            && SF.resolved_key(address, &self.database)
                == format!("{}.{}.{}", self.database, schema, address.table)
    }

    /// A target may not claim another target's journal or batch registry.
    /// Check the full set before preparing either bootstrap or a PR.
    pub(in crate::server) fn check_targets<'a>(
        &self,
        targets: impl Iterator<Item = &'a Address>,
    ) -> Result<()> {
        let mut paths = BTreeSet::new();
        for address in targets {
            if !self.contains(&self.writer, address)
                || address.table.to_ascii_uppercase().starts_with("_TQ_")
            {
                return Err("deploy: unmanaged or reserved generation address".into());
            }
            let key = SF.resolved_key(address, &self.database);
            for path in [
                format!("{key}_CHANGES"),
                format!("{key}{BATCHES_SUFFIX}"),
                key,
            ] {
                if !paths.insert(path) {
                    return Err("deploy: conflicting generation companion".into());
                }
            }
        }
        Ok(())
    }

    pub(super) fn schemas(&self) -> BTreeSet<String> {
        [self.writer.clone(), self.reader.clone()]
            .into_iter()
            .chain(self.runs_schema.clone())
            .collect()
    }

    pub fn validate(&self) -> Result<()> {
        if self.writer == self.reader
            || self.control == self.source
            || self.runs_schema.as_ref() == Some(&self.reader)
            || [&self.database, &self.control, &self.source]
                .iter()
                .any(|s| !name(s))
            || self
                .schemas()
                .iter()
                .any(|s| !name(s) || s == &self.control || s == &self.source)
        {
            return Err("deploy: invalid or overlapping Snowflake schemas".into());
        }
        Ok(())
    }

    pub fn validate_all(layouts: &[Self]) -> Result<()> {
        let first = layouts
            .first()
            .ok_or("deploy: missing Snowflake generation")?;
        let mut seen = BTreeSet::new();
        for (index, layout) in layouts.iter().enumerate() {
            layout.validate()?;
            if layout.database != first.database
                || layout.control != first.control
                || layout.source != first.source
                || index > 0 && layout.runs_schema.is_none()
                || !seen.is_disjoint(&layout.schemas())
            {
                return Err(
                    "deploy: each private generation needs its own writer, reader and archive"
                        .into(),
                );
            }
            seen.extend(layout.schemas());
        }
        Ok(())
    }
}

impl Spec {
    fn validate(&self, view: &View, proposal: &Proposal, release: &str) -> Result<()> {
        let (m, request, layout) = (&self.manifest, &self.request, &self.layout);
        let old = &view.active;
        layout.validate()?;
        request.validate()?;
        m.validate(
            &old.manifest.scope,
            SF,
            typeql_core::ENGINE_HASH,
            &layout.database,
        )?;
        if m.release != release
            || m.commit != proposal.merge.commit
            || m.release == old.manifest.release
            || request.build != proposal.merge.build_id
            || request.dialect != SF.as_str()
            || request.scope != old.snapshot.scope
            || request.compiler != typeql_core::ENGINE_HASH
            || request.scope.role == m.scope.role
            || !request.targets.keys().eq(self.definitions.keys())
            || !request
                .ordinary
                .iter()
                .all(|a| layout.contains(&layout.source, a))
        {
            return Err("deploy: candidate build, request or reader scope mismatch".into());
        }
        layout.check_targets(request.targets.values())?;
        let mut missing = request.targets.clone();
        for b in &m.bindings {
            if b.managed {
                if missing.remove(&b.name).as_ref() != Some(&b.address)
                    || !layout.contains(&layout.reader, &b.physical)
                    || b.physical.table != b.address.table
                {
                    return Err("deploy: unmanaged or misdirected generation address".into());
                }
            } else if !layout.contains(&layout.source, &b.address)
                || !request.ordinary.contains(&b.address)
            {
                return Err("deploy: ordinary binding outside the source schema".into());
            }
        }
        if !missing.is_empty() {
            return Err("deploy: missing managed read binding".into());
        }

        // Rebuild private inputs from the complete immutable prefix. Moving
        // a writer is allowed. Changing the supplier or its contract needs a
        // coordinated transition beyond this profile.
        let mut inputs = BTreeSet::new();
        for (target, def) in &self.definitions {
            if target != &def.target || request.targets.get(target) != Some(&def.address) {
                return Err("deploy: mismatched static definition".into());
            }
            if let Some(input) = &def.input {
                if !layout.contains(&layout.source, input) || !inputs.insert(input.scan()) {
                    return Err("deploy: unexpected input schema or duplicate supplier".into());
                }
            }
        }
        for head in &old.snapshot.heads {
            let previous = &head.definition;
            if let Some(input) = &previous.input {
                let mut expected = previous.clone();
                let next = self
                    .definitions
                    .get(&previous.target)
                    .ok_or("deploy: retiring a supplier requires a supplier pause")?;
                expected.address = next.address.clone();
                if next != &expected || !inputs.remove(&input.scan()) {
                    return Err("deploy: incompatible transition requires a supplier pause".into());
                }
            }
        }
        if !inputs.is_empty() {
            return Err("deploy: new inputs require a coordinated supplier pause".into());
        }
        Ok(())
    }

    pub(super) fn assign(
        self,
        view: &View,
        proposal: &Proposal,
        release: &str,
    ) -> Result<(Candidate, Plan)> {
        self.validate(view, proposal, release)?;
        let old = &view.active;
        let mut plan = Plan {
            bindings_changed: old.manifest.bindings != self.manifest.bindings,
            ..Plan::default()
        };
        let same = !plan.bindings_changed
            && self.definitions.len() == old.snapshot.heads.len()
            && old
                .snapshot
                .heads
                .iter()
                .all(|h| self.definitions.get(&h.definition.target) == Some(&h.definition));
        let generation = if same {
            if self.layout != view.layout {
                return Err("deploy: shared generation must use the active archive".into());
            }
            plan.reused.extend(self.definitions.keys().cloned());
            old.generation.clone()
        } else {
            Layout::validate_all(&[view.layout.clone(), self.layout.clone()])?;
            if !self.layout.schemas().is_disjoint(&view.queue.reserved) {
                return Err("deploy: retired or abandoned generation cannot be reused".into());
            }
            // Every address moves for an isolated release, including the
            // complete dependency closure. Keep all earlier readers pinned.
            plan.affected.extend(self.definitions.keys().cloned());
            plan.isolated.clone_from(&plan.affected);
            plan.retired.extend(
                old.snapshot
                    .heads
                    .iter()
                    .map(|h| &h.definition.target)
                    .filter(|t| !self.definitions.contains_key(*t))
                    .cloned(),
            );
            release.to_owned()
        };
        Ok((
            Candidate {
                proposal: proposal.clone(),
                predecessor: old.manifest.release.clone(),
                generation,
                reused: same,
                spec: self,
            },
            plan,
        ))
    }
}

impl Candidate {
    pub(super) fn check(&self, view: &View, proposal: &Proposal) -> Result<()> {
        let slot = &self.spec.layout;
        self.spec
            .validate(view, proposal, &self.spec.manifest.release)?;
        if self.proposal != *proposal
            || self.predecessor != view.active.manifest.release
            || !slot.schemas().is_subset(&view.queue.reserved)
        {
            return Err("deploy: pending proposal or generation changed".into());
        }
        if self.reused {
            if slot != &view.layout
                || self.generation != view.active.generation
                || self.spec.manifest.bindings != view.active.manifest.bindings
                || self.spec.definitions.len() != view.active.snapshot.heads.len()
                || view
                    .active
                    .snapshot
                    .heads
                    .iter()
                    .any(|h| self.spec.definitions.get(&h.definition.target) != Some(&h.definition))
            {
                return Err("deploy: incompatible shared generation".into());
            }
        } else {
            Layout::validate_all(&[view.layout.clone(), slot.clone()])?;
            if self.generation != self.spec.manifest.release
                || self.generation == view.active.generation
            {
                return Err("deploy: private generation mismatch".into());
            }
        }
        Ok(())
    }

    pub(super) fn confirm(&self, inputs: &BTreeMap<String, u64>, opened: &Opened) -> Result<()> {
        let snapshot = &opened.snapshot;
        self.spec.request.accept(snapshot)?;
        if opened.generation != self.generation
            || opened.manifest != self.spec.manifest
            || opened.build != self.proposal.merge
            || opened.run_id.trim().is_empty()
            || opened.slice_id != fingerprint(snapshot)
        {
            return Err("deploy: incomplete or mismatched release checks".into());
        }
        let heads = snapshot
            .heads
            .iter()
            .map(|h| (&h.publication.address, &h.publication))
            .collect::<BTreeMap<_, _>>();
        for head in &snapshot.heads {
            if self.spec.definitions.get(&head.definition.target) != Some(&head.definition) {
                return Err("deploy: checked definition differs from the planned one".into());
            }
            if let Some(input) = &head.definition.input {
                let [position] = head.positions.as_slice() else {
                    return Err("deploy: missing applied source position".into());
                };
                if &position.address != input
                    || position.generation != fingerprint(input)
                    || inputs.get(&input.scan()) != Some(&position.version)
                {
                    return Err("stale: candidate has not applied the complete input prefix".into());
                }
            }
            if head
                .positions
                .iter()
                .chain(&head.ancestors)
                .any(|p| heads.get(&p.address).is_some_and(|latest| *latest != p))
            {
                return Err("stale: dependent result has not caught up".into());
            }
        }
        Ok(())
    }
}
