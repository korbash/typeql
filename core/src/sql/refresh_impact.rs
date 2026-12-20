//! Candidate keys for one refresh request (materialization-refresh §5).
//! Pinning, physical selection, scalar evaluation and guard placement belong
//! to the ordinary SQL planner. This pass only transports sets of typed keys.

mod keys;
mod scope;

use super::planner::refresh_reads::{self, observation_root, Candidates, RefreshReads};
use super::relation::{Query, RelationRef};
use super::{PhysicalType, Result};
use crate::formula::ExpressionKind;
use crate::refresh::transitions::Analysis;
use crate::semantic_plan::{
    evaluation::when_fields,
    source, subject,
    values::{self, Source, StaticType, Value},
    Expr,
};
use crate::storage::{
    bindings::{BindingKind, Contract, Representation},
    cell_operation::Operation,
    CellFormula, CellId, CellInput, CellOverlay, LocalCells, ReadCells, Store,
};
use keys::{Key, Pair};
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct Impact {
    pub domain: Candidates,
    pub slots: BTreeMap<String, Candidates>,
    pub reasons: Vec<String>,
}

type Ctes = Vec<(String, Query)>;
type Column = (String, CellId, PhysicalType);
type Changes = BTreeMap<String, Candidates>;
type Tables = BTreeMap<String, Vec<Representation>>;

struct Request<'a> {
    store: &'a Store,
    local: LocalCells,
    sides: [&'a RefreshReads; 2],
    changed: &'a Changes,
    tables: Tables,
    when: BTreeMap<CellId, BTreeSet<CellId>>,
    reasons: BTreeSet<String>,
    ctes: &'a mut Ctes,
}

#[cfg(test)]
mod tests;

impl Request<'_> {
    fn fetch(&self) -> CellOverlay<'_> {
        CellOverlay {
            store: self.store,
            local: &self.local,
        }
    }

    fn scalar(&self, id: CellId) -> Result<Option<PhysicalType>> {
        let cell = self.fetch().cell(&id)?;
        let StaticType::Metric(metric) = &cell.result.r#type else {
            return Ok(None);
        };
        let (_, kind) = metric.result.scalar_storage()?;
        use crate::storage_kind::StorageKind;
        if matches!(
            kind,
            StorageKind::Any | StorageKind::Unknown | StorageKind::Record
        ) {
            return Ok(None);
        }
        PhysicalType::logical(&metric.result).map(Some)
    }

    fn apply(&mut self, receiver: CellId, function: CellId) -> Result<Option<CellId>> {
        let mut evaluator =
            crate::semantic_plan::evaluation::Evaluator::new(&self.store.sdk_types())?;
        let (id, cell) = self.store.temporary_cell(
            &mut evaluator,
            &mut self.local,
            CellFormula::application(receiver, function),
        )?;
        Ok(matches!(cell.result.value, Value::Metric(_)).then_some(id))
    }

    fn project_role(&mut self, parent: CellId, role: &str) -> Result<CellId> {
        let mut evaluator =
            crate::semantic_plan::evaluation::Evaluator::new(&self.store.sdk_types())?;
        let formula = CellFormula {
            operation: Operation::Member(crate::storage::cell_operation::Member {
                projection: true,
                name: Some(role.to_owned()),
                ..Default::default()
            }),
            inputs: vec![CellInput::Cell(parent)],
        };
        Ok(self
            .store
            .temporary_cell(&mut evaluator, &mut self.local, formula)?
            .0)
    }

    fn project_both(
        &mut self,
        root: CellId,
        columns: &[Column],
        candidates: Option<&Candidates>,
    ) -> Result<[RelationRef; 2]> {
        let mut side = |reads| {
            refresh_reads::project(
                self.store,
                &self.local,
                &root,
                columns,
                reads,
                candidates,
                self.ctes,
            )
        };
        Ok([side(self.sides[0])?, side(self.sides[1])?])
    }

    /// The projection of filtered inputs repeats the exact predicate, on
    /// either side, with the original TypeQL guards. Pairing is deliberately
    /// after filtering: an entrant with a null measure is still an entrant.
    fn pair(&mut self, root: CellId, identity: &Key, columns: &[Column]) -> Result<Pair> {
        let mut fields = identity.0.clone();
        fields.extend_from_slice(columns);
        let inputs = match self.when_columns(columns) {
            Ok(inputs) if inputs.is_empty() => {
                return self.aligned(root, identity, &fields, inputs)
            }
            other => other,
        };
        let start = self.ctes.len();
        let base = fields.len();
        let previous = std::mem::take(&mut self.reasons);
        let attempt = inputs.and_then(|conditions| {
            fields.extend_from_slice(&conditions);
            self.aligned(root, identity, &fields, conditions)
        });
        let reasons = std::mem::replace(&mut self.reasons, previous);
        match attempt {
            Ok(pair) => {
                self.reasons.extend(reasons);
                self.reasons
                    .insert("compare when inputs and values on both sides, including NULL".into());
                Ok(pair)
            }
            Err(crate::CoreError::UnavailableReference(reason)) => {
                // A stored intermediate may publish only the value. NULL -> NULL
                // can then change applicability without any entry in its journal.
                // §5 requires both complete populations for this slot alone.
                self.ctes.truncate(start);
                self.reasons.insert(format!(
                    "include all old and new keys of this expression because when inputs are unavailable: {reason}"
                ));
                Ok(Pair::Complete(self.project_both(
                    root,
                    &fields[..base],
                    None,
                )?))
            }
            Err(error) => Err(error),
        }
    }

    fn aligned(
        &mut self,
        root: CellId,
        identity: &Key,
        fields: &[Column],
        conditions: Vec<Column>,
    ) -> Result<Pair> {
        let scope = self.scope(root, identity, fields)?;
        let sides = self.project_both(root, fields, scope.as_ref())?;
        Ok(Pair::marked(self.ctes, sides, fields, conditions))
    }

    fn when_columns(&mut self, columns: &[Column]) -> Result<Vec<Column>> {
        let mut inputs = BTreeSet::new();
        for (_, id, _) in columns {
            inputs.extend(self.when_inputs(*id)?);
        }
        let mut conditions = Vec::new();
        for input in inputs {
            let kind = self.scalar(input)?.ok_or_else(|| {
                crate::CoreError::UnavailableReference("no scalar type for when input".into())
            })?;
            conditions.push((format!("__when_{}", conditions.len()), input, kind));
        }
        Ok(conditions)
    }

    /// Applicability is local to the fact declaring the property. Follow
    /// the selected member path to evaluate each argument on that fact.
    /// Beyond a scalar operation we can compare its actual result instead.
    fn when_inputs(&mut self, id: CellId) -> Result<BTreeSet<CellId>> {
        crate::interrupt::check()?;
        let id = self.body(id)?;
        if let Some(known) = self.when.get(&id) {
            return Ok(known.clone());
        }
        let cell = self.fetch().cell(&id)?;
        let mut inputs = crate::refresh::states::condition_inputs(id, &mut self.fetch())?;
        if let Some(predicate) = cell.formula.source_when() {
            inputs = when_fields(predicate, &mut self.fetch())?;
            if !inputs.is_empty() {
                inputs.insert(predicate);
            }
        } else if matches!(&cell.formula.operation,
            Operation::Member(member) | Operation::PiecewiseMember(member) if !member.projection)
        {
            let members = subject::member_cells(&cell.formula, &mut self.fetch())?;
            if let Some((&receiver, functions)) = members.split_first() {
                if matches!(self.fetch().cell(&receiver)?.result.value, Value::Metric(_)) {
                    inputs.extend(self.when_inputs(receiver)?);
                }
                for function in functions {
                    for input in self.when_inputs(*function)? {
                        let applied = self.apply(receiver, input)?.ok_or_else(|| {
                            crate::CoreError::UnavailableReference(
                                "cannot apply related when input".into(),
                            )
                        })?;
                        inputs.insert(applied);
                    }
                }
            }
        }
        self.when.insert(id, inputs.clone());
        Ok(inputs)
    }

    /// Follow only aliases and applications on the current set. A guarded
    /// use on a wider domain or a reference is a different computation.
    fn body(&self, mut id: CellId) -> Result<CellId> {
        let mut fetch = self.fetch();
        loop {
            let cell = fetch.cell(&id)?;
            let Value::Metric(plan) = &cell.result.value else {
                return Ok(id);
            };
            let next = match &plan.expression {
                Expr::Input(input)
                    if matches!(fetch.cell(input)?.result.value, Value::Metric(_)) =>
                {
                    Some(*input)
                }
                _ => crate::semantic_plan::application::direct_set_metric(
                    &cell.result.value,
                    &mut fetch,
                )?,
            };
            let Some(next) = next else { return Ok(id) };
            crate::interrupt::check()?;
            id = next;
        }
    }

    fn aggregate(&self, id: CellId) -> Result<Option<Group>> {
        let cell = self.fetch().cell(&self.body(id)?)?;
        let Value::Metric(plan) = &cell.result.value else {
            return Ok(None);
        };
        let Expr::Node(node) = &plan.expression else {
            return Ok(None);
        };
        let ExpressionKind::Aggregate {
            metric,
            group_key: Some(Expr::Input(by)),
            metric_source: Some(Source::Input(input)),
            ..
        } = &node.kind
        else {
            return Ok(None);
        };
        let measure = match metric {
            Expr::Input(id) => Some(*id),
            // Counting facts is represented by COUNT(1).
            Expr::Node(value) if matches!(value.kind, ExpressionKind::Literal { .. }) => None,
            _ => return Ok(None),
        };
        Ok(
            observation_root(&mut self.fetch(), *input)?.map(|(root, _)| Group {
                root,
                by: *by,
                measure,
            }),
        )
    }

    fn image(&self, id: CellId) -> Result<Option<Group>> {
        // A new revision contributes to aggregates over the history, but
        // does not change an already known ID. Test existence on both cuts
        // for the identity population itself.
        if crate::history::domain(id, &mut self.fetch())?
            .is_some_and(|state| matches!(state.kind, crate::history::Kind::Identity))
        {
            return Ok(None);
        }
        let image = source::for_cell(&id, &mut self.fetch())?;
        if image.is_image() {
            if let Some((_, Expr::Input(by))) = image.observed_key() {
                return Ok(
                    observation_root(&mut self.fetch(), *by)?.map(|(root, _)| Group {
                        root,
                        by: *by,
                        measure: None,
                    }),
                );
            }
        }
        Ok(None)
    }

    /// Re-express a target key on observations, using only the actual
    /// prepared roles, or the selected identity metric for a reference.
    /// No string formatting, display values or ordinal row identities.
    fn group_key(&mut self, by: CellId, target: &Key) -> Result<Option<(Key, bool)>> {
        let by_cell = self.fetch().cell(&by)?;
        let mut projection = Vec::new();
        let tuple = if let Operation::Product { fields, .. } = &by_cell.formula.operation {
            let mut roles = BTreeMap::new();
            for (index, field) in fields.iter().enumerate() {
                let role = field
                    .name
                    .clone()
                    .unwrap_or_else(|| (index + 1).to_string());
                let Some(CellInput::Cell(id)) = field
                    .value
                    .input()
                    .and_then(|i| by_cell.formula.inputs.get(i))
                else {
                    return Ok(None);
                };
                roles.insert(role, *id);
            }
            Some(roles)
        } else {
            None
        };
        for (i, (_, id, kind)) in target.0.iter().enumerate() {
            let origin = self.body(*id)?;
            let metric = self.fetch().cell(&origin)?;
            let field = match &metric.formula.operation {
                Operation::PreparedProjection(path) if path.is_empty() && tuple.is_none() => by,
                Operation::PreparedProjection(path) if path.len() == 1 => {
                    let Some(field) = tuple.as_ref().and_then(|roles| roles.get(&path[0])) else {
                        return Ok(None);
                    };
                    *field
                }
                Operation::SourceField { unique: true, .. }
                    if tuple.is_none() && target.0.len() == 1 =>
                {
                    let Some(applied) = self.apply(by, origin)? else {
                        return Ok(None);
                    };
                    applied
                }
                Operation::HistoryProjection(field)
                    if field == "id" && tuple.is_none() && target.0.len() == 1 =>
                {
                    // H.key carries the family identity. Project it through
                    // the target's actual selected ID, never a display field.
                    let Some(applied) = self.apply(by, origin)? else {
                        return Ok(None);
                    };
                    applied
                }
                _ => return Ok(None),
            };
            if self.scalar(field)? != Some(*kind) {
                return Ok(None);
            }
            projection.push((format!("__group_{i}"), field, *kind));
        }
        Ok(Some((Key(projection), tuple.is_none())))
    }

    fn grouped(&mut self, group: Group, target: &Key) -> Result<Option<Candidates>> {
        let start = self.ctes.len();
        match self.observations(group, target) {
            Err(crate::CoreError::UnavailableReference(reason)) => {
                // An independent stored result can be readable even when its
                // original observations are no longer available. Discard
                // this attempt and try the equation on both pinned sides.
                self.ctes.truncate(start);
                self.reasons.insert(format!(
                    "compare the stored equation directly because group inputs are unavailable: {reason}"
                ));
                Ok(None)
            }
            other => other,
        }
    }

    fn observations(&mut self, group: Group, target: &Key) -> Result<Option<Candidates>> {
        let Some((key, scalar)) = self.group_key(group.by, target)? else {
            return Ok(None);
        };
        let identity = if let Some(state) =
            crate::refresh::states::population(group.root, &mut self.fetch())?
        {
            let Some(key) = self.state_identity(group.root, &state)? else {
                return Ok(None);
            };
            key
        } else {
            let Some((id, kind)) =
                refresh_reads::identity(self.store, &mut self.local, &group.root, self.sides[1])?
            else {
                return Ok(None);
            };
            Key(vec![("__observation".to_owned(), id, kind)])
        };
        let mut columns = key.0.clone();
        let value = if let Some(measure) = group.measure {
            let Some(kind) = self.scalar(measure)? else {
                return Ok(None);
            };
            let field = ("__measure".to_owned(), measure, kind);
            columns.push(field.clone());
            Some(field)
        } else {
            None
        };
        let pair = self.pair(group.root, &identity, &columns)?;
        Ok(Some(pair.delta(
            self.ctes,
            &identity,
            target,
            Some((&key, scalar)),
            value.as_ref(),
        )))
    }
}

/// A request owns the two pins, transition evidence and target layout.
/// Caching across any of those boundaries would be unsound.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Group {
    root: CellId,
    by: CellId,
    measure: Option<CellId>,
}

/// Build the domain and every slot independently. A slot on an image may
/// need more groups than the domain, but never narrows another slot.
#[allow(clippy::too_many_arguments)]
pub(super) fn plan(
    store: &Store,
    temporary: &LocalCells,
    root: &CellId,
    columns: &[Column],
    key: &[String],
    old: &RefreshReads,
    new: &RefreshReads,
    breaking: &BTreeSet<String>,
    changed: &Changes,
    backfill: &BTreeSet<String>,
    ctes: &mut Ctes,
) -> Result<Impact> {
    if old.target != new.target
        || old
            .pins
            .keys()
            .any(|address| !new.pins.contains_key(address))
        || old.pins.is_empty() && !new.pins.is_empty()
    {
        return Err("incremental refresh needs matching old and new input pins".into());
    }
    // The writer can backfill a slot from an input available only at the
    // new cut. Impact must use the same set of implementations at each
    // boundary, including every intermediate projection of an aggregate.
    let mut comparable;
    let new = if old.pins.len() != new.pins.len() {
        comparable = new.clone();
        comparable
            .pins
            .retain(|scan, _| old.pins.contains_key(scan));
        &comparable
    } else {
        new
    };
    if key.is_empty() {
        return Err("an unkeyed singleton needs one complete calculation".into());
    }
    for (address, relation) in &old.pins {
        if Some(relation) == new.pins.get(address) && !old.unchanged.contains(address) {
            return Err(crate::CoreError::UnavailableReference(format!(
                "{address}: identical input relations require evidence of an unchanged interval"
            )));
        }
    }
    let target = Key(key
        .iter()
        .map(|name| {
            columns
                .iter()
                .find(|c| &c.0 == name)
                .cloned()
                .ok_or_else(|| {
                    crate::CoreError::from(format!("no equation for refresh key {name}"))
                })
        })
        .collect::<Result<_>>()?);
    // Keep user names out of the namespace of the technical presence and
    // measure columns. Translate back to physical names at the boundary.
    let identity = Key(target
        .0
        .iter()
        .enumerate()
        .map(|(i, (_, id, kind))| (format!("__target_key_{i}"), *id, *kind))
        .collect());
    let mut tables = Tables::new();
    for (_, binding) in store.published_bindings(BindingKind::Table)? {
        let Contract::Representation(table) = binding.contract else {
            continue;
        };
        let Some((db, name)) = table.storage.table() else {
            continue;
        };
        let address = crate::storage::bindings::constraints::scan(db, name);
        if address != new.target && new.pins.contains_key(&address) {
            tables.entry(address).or_default().push(table);
        }
    }

    let mut reasons = BTreeSet::new();
    let mut stable = BTreeSet::new();
    {
        let inputs = tables.iter().filter_map(|(address, aliases)| {
            let [table] = aliases.as_slice() else {
                return None;
            };
            Some((table, breaking.contains(address)))
        });
        let mut analysis = Analysis::for_profile(store, inputs, new.dialect)?.with_local(temporary);
        for (name, id) in std::iter::once(("domain", root)).chain(
            columns
                .iter()
                .filter(|(name, _, _)| !backfill.contains(name))
                .map(|(name, id, _)| (name.as_str(), id)),
        ) {
            let proof = analysis.prove(*id, *root)?;
            reasons.extend(
                proof
                    .reasons
                    .iter()
                    .map(|reason| format!("{name}: {reason}")),
            );
            if !proof.changed && id != root {
                stable.insert(*id);
            }
        }
    }

    let mut request = Request {
        store,
        local: temporary.clone(),
        sides: [old, new],
        changed,
        tables,
        when: BTreeMap::new(),
        reasons,
        ctes,
    };
    let mut groups: BTreeMap<Group, Candidates> = BTreeMap::new();
    let image = request.image(*root)?;
    let fixed = request.fixed_identity(*root, &identity)?;
    if !fixed {
        request.reasons.insert(
            "target key may change fact across snapshots: compare every common-key slot".into(),
        );
    }
    let domain = if let Some((shape, keys)) = match image.filter(|_| fixed) {
        Some(shape) => request.grouped(shape, &target)?.map(|keys| (shape, keys)),
        None => None,
    } {
        request.reasons.insert(
            "domain: project old and new groups of facts entering, leaving or changing key".into(),
        );
        groups.insert(shape, keys.clone());
        keys
    } else {
        if image.is_some() {
            request.reasons.insert("domain: compare image membership on both complete sides because the observation identity or role mapping was not proved".into());
        } else {
            request.reasons.insert(
                "domain: compare fact presence after evaluating membership on each side".into(),
            );
        }
        let pair = request.pair(*root, &identity, &[])?;
        pair.delta(request.ctes, &identity, &target, None, None)
    };
    let mut slots = BTreeMap::new();
    for (name, id, kind) in columns {
        crate::interrupt::check()?;
        if backfill.contains(name) {
            // The writer substitutes all current keys. In particular this
            // equation need not be readable on the previous definition.
            request
                .reasons
                .insert(format!("{name}: backfill on the current domain"));
            slots.insert(name.clone(), domain.clone());
            continue;
        }
        if key.contains(name) || fixed && stable.contains(id) {
            request.reasons.insert(format!(
                "{name}: identity or proven stable on common facts, use membership candidates"
            ));
            slots.insert(name.clone(), domain.clone());
            continue;
        }
        let group = if fixed { request.aggregate(*id)? } else { None };
        if let Some(shape) = group {
            let calculated = match groups.get(&shape) {
                Some(known) => Some(known.clone()),
                None => request.grouped(shape, &target)?,
            };
            if let Some(keys) = calculated {
                let why = if shape.measure.is_some() {
                    "membership, key and measure"
                } else {
                    "membership and key only"
                };
                request
                    .reasons
                    .insert(format!("{name}: old and new groups by {why}"));
                let keys = if groups.contains_key(&shape)
                    || image
                        == Some(Group {
                            measure: None,
                            ..shape
                        }) {
                    // Xmeasure already includes Xkeys on this exact input.
                    keys
                } else {
                    target.merge(request.ctes, &domain, &keys)
                };
                groups.insert(shape, keys.clone());
                slots.insert(name.clone(), keys);
                continue;
            }
            request.reasons.insert(format!("{name}: complete group comparison because the key or observation layout was not proved"));
        }
        let value = ("__metric".into(), *id, *kind);
        let pair = request.pair(*root, &identity, std::slice::from_ref(&value))?;
        let keys = pair.delta(request.ctes, &identity, &target, None, Some(&value));
        request.reasons.insert(format!("{name}: compare the guarded logical equation on both pinned sides, including NULL and presence"));
        slots.insert(name.clone(), keys);
    }
    Ok(Impact {
        domain,
        slots,
        reasons: request.reasons.into_iter().collect(),
    })
}
