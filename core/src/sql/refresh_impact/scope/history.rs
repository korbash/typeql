//! Journal keys only restrict candidates. The ordinary planner chooses
//! maxima and evaluates predicates on both complete input cuts.
use super::*;
use crate::{
    history::{self, Domain, Kind},
    refresh::states,
};

fn roles(state: &Domain) -> &'static [&'static str] {
    match state.kind {
        Kind::History | Kind::Branch(_) => &["id", "revision"],
        Kind::Identity | Kind::Current => &["id"],
        _ => &[],
    }
}

impl Request<'_> {
    /// Distinct revisions must contribute separately, even in a group
    /// keyed by H.key. Pair observations by the complete state.
    pub(in crate::sql::refresh_impact) fn state_identity(
        &mut self,
        root: CellId,
        state: &Domain,
    ) -> Result<Option<Key>> {
        let mut columns = Vec::new();
        for &name in roles(state) {
            let Some(&projection) = state.fields.get(name) else {
                return Ok(None);
            };
            let Some(kind) = self.scalar(projection)? else {
                return Ok(None);
            };
            let Some(field) = self.apply(root, projection)? else {
                return Ok(None);
            };
            columns.push((format!("__observation_{name}"), field, kind));
        }
        Ok((!columns.is_empty()).then_some(Key(columns)))
    }

    /// The scalar rule never identifies a fact by a subset of its tuple ID.
    /// A more complex layout requires full comparison using the stored key.
    pub(super) fn state_roles(
        &self,
        state: &Domain,
        identity: &Key,
    ) -> Result<Option<Vec<String>>> {
        let mut expected = roles(state).iter().copied().collect::<BTreeSet<_>>();
        if expected.is_empty() || expected.len() != identity.0.len() {
            return Ok(None);
        }
        let mut names = Vec::new();
        for (_, metric, kind) in &identity.0 {
            let Some(path) = states::key_path(*metric, state, &mut self.fetch())? else {
                return Ok(None);
            };
            let [name] = path.as_slice() else {
                return Ok(None);
            };
            let Some(&projection) = state.fields.get(name) else {
                return Ok(None);
            };
            if !expected.remove(name.as_str()) || self.scalar(projection)? != Some(*kind) {
                return Ok(None);
            }
            names.push(name.clone());
        }
        Ok(Some(names))
    }

    fn full_input(&self, state: &Domain) -> Result<bool> {
        match state.kind {
            Kind::Current => {
                let cell = self.fetch().cell(&state.cell)?;
                let Some(&input) = subject::cells(&cell.formula).first() else {
                    return Ok(false);
                };
                Ok(history::domain(input, &mut self.fetch())?
                    .is_some_and(|d| matches!(d.kind, Kind::History)))
            }
            Kind::Identity => Ok(source::for_cell(&state.cell, &mut self.fetch())?
                .observed_key()
                .is_some_and(|(source, _)| source.filter().is_none())),
            Kind::History => Ok(true),
            _ => Ok(false),
        }
    }

    /// Match the writer's bound equations by logical roles. The projection
    /// from a state journal to primary IDs can introduce duplicates. The
    /// caller groups only these keys, preserving observation multiplicity.
    fn state_journal(
        &self,
        state: &Domain,
        identity: &Key,
        transfer: &mut Transfer,
    ) -> Result<Option<Vec<Query>>> {
        let Some(names) = self.state_roles(state, identity)? else {
            return Ok(None);
        };
        let mut parts = Vec::new();
        let exact = source::for_cell(&state.cell, &mut self.fetch())?;
        for (address, aliases) in &self.tables {
            let [table] = aliases.as_slice() else {
                return Ok(None);
            };
            let Some(changes) = self.changed.get(address) else {
                if self.sides[0].unchanged.contains(address) {
                    continue;
                }
                return Ok(None);
            };
            let root = table.domain.cell(self.store)?;
            let Some(input) = history::domain(root, &mut self.fetch())? else {
                continue;
            };
            if input.family != state.family || table.optional {
                continue;
            }
            let complete = matches!(table.fill, crate::refresh::Fill::Changes(_))
                && matches!(input.kind, Kind::History);
            if !complete && source::for_cell(&root, &mut self.fetch())?.id() != exact.id() {
                continue;
            }
            let equations = bindings::columns(self.store, &table.selection.cell(self.store)?)?;
            let mut columns = BTreeMap::new();
            for name in &changes.keys {
                let Some((_, metric)) = equations.iter().find(|(column, _)| column == name) else {
                    return Ok(None);
                };
                let Some(path) = states::key_path(*metric, &input, &mut self.fetch())? else {
                    return Ok(None);
                };
                let [role] = path.as_slice() else {
                    return Ok(None);
                };
                if columns.insert(role.clone(), name.clone()).is_some() {
                    return Ok(None);
                }
            }
            let Some(keys) = names
                .iter()
                .map(|name| columns.get(name).cloned())
                .collect::<Option<Vec<_>>>()
            else {
                return Ok(None);
            };
            transfer.reasons.insert(format!(
                "{address}: project changed {} keys and compare both pinned populations",
                names.join(", ")
            ));
            parts.push(identity.rename(&Candidates {
                relation: changes.relation.clone(),
                keys,
            }));
        }
        Ok((!parts.is_empty()).then_some(parts))
    }

    pub(super) fn state_scope(
        &mut self,
        root: CellId,
        state: &Domain,
        identity: &Key,
        inputs: &[CellId],
        transfer: &mut Transfer,
    ) -> Result<Option<Candidates>> {
        if !self.full_input(state)? {
            return Ok(
                self.wider("re-evaluate filtered history on each side before choosing maxima")
            );
        }
        let Some(mut parts) = self.state_journal(state, identity, transfer)? else {
            return Ok(self.wider("no complete journal of typed state or primary keys"));
        };
        let source = source::for_cell(&state.cell, &mut self.fetch())?;
        let mut fields = state
            .fields
            .values()
            .map(|id| subject::term(id, &mut self.fetch()))
            .collect::<Result<Vec<_>>>()?;
        // A stored computation over current facts includes the effect of
        // its dependencies in that publication's own change journal.
        for (address, aliases) in &self.tables {
            let [table] = aliases.as_slice() else {
                return Ok(None);
            };
            if self.changed.contains_key(address)
                && !table.optional
                && source::for_cell(&table.domain.cell(self.store)?, &mut self.fetch())?.id()
                    == source.id()
            {
                for (_, metric) in
                    bindings::columns(self.store, &table.selection.cell(self.store)?)?
                {
                    fields.push(subject::term(&metric, &mut self.fetch())?);
                }
            }
        }
        if matches!(state.kind, Kind::Identity)
            && source::for_cell(&root, &mut self.fetch())?.id() == source.id()
            && inputs
                .iter()
                .all(|id| identity.0.iter().any(|key| key.1 == *id))
        {
            transfer.reasons.insert(
                "include first observations even when Deleted, compare known IDs on both cuts"
                    .into(),
            );
            return Ok(Some(identity.union(self.ctes, parts)));
        }
        let paths = Paths::collect(root, source.id(), inputs, &fields, &mut self.fetch())?;
        if let Some(reason) = paths.widen {
            return Ok(self.wider(reason));
        }
        for (receiver, function) in paths.references {
            let Some((owner, path)) = history::projection(receiver, &mut self.fetch())? else {
                return Ok(self.wider("reference is not a direct state field"));
            };
            if owner.cell != state.cell || path.len() != 1 {
                return Ok(self.wider("reference depends on another population"));
            }
            let Some((related, property)) = history::projection(function, &mut self.fetch())?
            else {
                return Ok(self.wider("related formula is not a direct state field"));
            };
            if !matches!(related.kind, Kind::Current | Kind::Identity)
                || !self.full_input(&related)?
                || property.len() != 1
            {
                return Ok(self.wider("reference needs its complete target projection"));
            }
            let Some(&id) = related.fields.get("id") else {
                return Ok(self.wider("reference target has no ID projection"));
            };
            let Some(kind) = self.scalar(id)? else {
                return Ok(self.wider("composite reference needs a complete comparison"));
            };
            // A stored reference to a known key already determines its
            // ID. Membership in the current set is a separate condition.
            if matches!(related.kind, Kind::Identity)
                && property[0] == "id"
                && !kind.has_numeric_classes()
            {
                continue;
            }
            let key = Key(vec![("__related".into(), id, kind)]);
            let Some(targets) = self.state_journal(&related, &key, transfer)? else {
                return Ok(self.wider("reference target has no complete state journal"));
            };
            let changes = key.union(self.ctes, targets);
            let Some(applied) = self.apply(receiver, id)? else {
                return Ok(self.wider("cannot project reference on both sides"));
            };
            let reference = Key(vec![("__reference".into(), applied, kind)]);
            let mut projection = identity.0.clone();
            projection.extend_from_slice(&reference.0);
            for side in self.project_both(root, &projection, None)? {
                parts.push(identity.preimage(&side, &reference, &changes));
            }
            transfer.reasons.insert("include old and new preimages of related state changes, including disappearance and return".into());
        }
        Ok(Some(identity.union(self.ctes, parts)))
    }
}
