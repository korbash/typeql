//! A history enumerates (key, revision) states. Its key image groups the
//! original states. A current row instead binds a key to its last live state.
use super::layout::{Access, Value};
use super::scope::{Binding, RecoveredBinding, RowsId, Scope};
use super::{defect, unsupported, Planner, Result, RowChange};
use crate::semantic_plan::{
    identity::{BaseIdentity, BuiltinKind},
    values::Source,
    Type,
};
use crate::sql::relation::{JoinKey, Lookup, RelationRef};
use crate::sql::{scalar::PhysicalType, Sql};
use crate::storage::{bindings::Contract, CellFormula, CellId};
use std::collections::BTreeMap;
use std::sync::Arc;

mod graph;
#[cfg(test)]
mod tests;
pub(super) use graph::{can_compute, current, declares_rows, derived, evidence, inputs, carries_key};

/// A projection has no new physical columns. Its values are evaluated on
/// the selected state, so unused fields do not introduce reads or joins.
#[derive(PartialEq)]
pub(super) struct Projection {
    pub fact: CellId,
    fields: BTreeMap<String, CellId>,
    branch: Option<Option<i64>>,
}

/// A branch on the rows of its stored history (`Planner::held_branch`).
pub(super) struct HeldBranch {
    pub projection: Arc<Projection>,
    declared: BTreeMap<String, CellId>,
    pub holds: Sql,
}

#[derive(Clone, Copy)]
pub(super) struct Current {
    pub input: CellId,
    pub key: CellId,
    pub revision: CellId,
    pub version: CellId,
    pub id: CellId,
}

impl Planner<'_> {
    /// States and keys have a declared identity even when a branch, a
    /// filtered history or its key image has no recovery record of its own.
    /// The state keeps the logical {id, revision} structure. A key image
    /// and current() use precisely its id, including Unit and tuple roles.
    pub(super) fn history_identity(&self, dtype: &Type) -> Result<Option<Type>> {
        let Some(BaseIdentity::Declared(root)) = super::stored::nominal_domain(dtype)? else {
            return Ok(None);
        };
        // The batch belongs to a family, and a batch number is unique
        // only within its generation. Match the payload in history_field.
        if crate::history::batch_family(&root).is_some() {
            return Ok(Some(Type::named_product(&[
                ("generation".into(), Type::builtin(BuiltinKind::String)),
                (
                    "id".into(),
                    self.store.sdk_types().require("Integer")?.clone(),
                ),
            ])?));
        }
        let family = crate::history::key_family(&root);
        let owner = family.as_ref().unwrap_or(&root);
        let name = crate::history::family_name(owner);
        let Some(owner) = self.store.cell_get_name(&name)? else {
            return Ok(None);
        };
        let Some(state) = crate::history::state_key_type(owner.cell, &mut self.store.fetch())?
        else {
            return Ok(None);
        };
        if family.is_none() {
            return Ok(Some(state));
        }
        let Some(id) = state.role_projection("id", &Type::builtin(BuiltinKind::Null))? else {
            return defect("history state without an id role");
        };
        Ok(Some(id.dtype))
    }

    pub(super) fn history_rows(
        &mut self,
        formula: &CellFormula,
        population: &str,
        domain: &Type,
    ) -> Result<Vec<Scope>> {
        let base = super::stored::nominal_domain(domain)?;
        if let Some(inputs) = evidence(formula, self.store, &mut self.fetch)? {
            return self.known_rows(formula, population, base, inputs);
        }
        if let Some(current) = current(formula) {
            let fields = graph::fields(current.input, self.fetch())?;
            let projection = Arc::new(Projection {
                fact: current.key,
                fields,
                branch: None,
            });
            let mut scopes = self.current_states(formula, current)?;
            for scope in &mut scopes {
                let rows = self.bind(
                    scope.rows,
                    population,
                    Binding::Projection(projection.clone()),
                );
                scope.rows = self.derive(rows, RowChange::Domain(base.clone()));
            }
            return Ok(scopes);
        }
        // A whole history was not selected. Its declared branches cover
        // it disjointly, including the branch with no live payload.
        let mut scopes = Vec::new();
        for (version, branch, fields) in graph::variants(formula, self.fetch())? {
            let projection = Arc::new(Projection {
                fact: branch,
                fields,
                branch: Some(version),
            });
            for mut scope in self.populations(&branch)? {
                let rows = self.bind(
                    scope.rows,
                    population,
                    Binding::Projection(projection.clone()),
                );
                scope.rows = self.derive(rows, RowChange::Domain(base.clone()));
                scopes.push(scope);
            }
        }
        if scopes.is_empty() {
            return defect("history without declared variants");
        }
        Ok(scopes)
    }

    /// The published history of a branch and the label of the branch in it.
    fn branch_history(&mut self, branch: CellId) -> Result<Option<(crate::history::Domain, Option<i64>)>> {
        let Some(domain) = crate::history::domain(branch, self.fetch())? else {
            return Ok(None);
        };
        let crate::history::Kind::Branch(label) = domain.kind else {
            return Ok(None);
        };
        let family = domain.family;
        let name = crate::history::family_name(&family);
        let Some(object) = self.store.cell_get_name(&name)? else {
            return Ok(None);
        };
        let Some(history) = crate::history::domain(object.cell, self.fetch())? else {
            return Ok(None);
        };
        if history.variants.get(&label) != Some(&domain.cell) {
            return Ok(None);
        }
        Ok(Some((history, label)))
    }

    /// Whether `rows` hold a state with the label of a branch. A deleted
    /// state has no label, and neither has a row that found no state.
    fn has_label(&mut self, history: &crate::history::Domain, label: Option<i64>, rows: RowsId) -> Result<Sql> {
        let version = self.cell(&history.fields["version"], rows)?.sql;
        Ok(match label {
            Some(label) => Sql::compare(crate::sql::relation::Binary::NullSafe, version, Sql::int(label), true),
            None => {
                let present = self.cell(&history.fields["revision"], rows)?.sql.is_null(true);
                Sql::predicates(true, true, [present, version.is_null(false)])
            }
        })
    }

    /// Whether a state known by its identity (the latest state of a key, a
    /// reference to a state) has the label of a live or error branch of its
    /// stored history: the label is the `version` of the state, read as any
    /// other property of it, so the test and the properties of one state
    /// find one row. None for the branch of deleted states, whose missing
    /// label does not tell a deleted state from an identity that names no
    /// state, and when no table holds the whole history.
    pub(super) fn labelled_state(&mut self, branch: CellId, state: &Value, rows: RowsId) -> Result<Option<Sql>> {
        let Some((history, Some(label))) = self.branch_history(branch)? else {
            return Ok(None);
        };
        let whole = crate::semantic_plan::source::for_cell(&history.cell, self.fetch())?;
        if self.attempt.recovery(whole.address())?.is_none() {
            return Ok(None);
        }
        let version = self.apply_on_fact(&history.fields["version"], state, rows)?.sql;
        Ok(Some(Sql::compare(crate::sql::relation::Binary::NullSafe, version, Sql::int(label), true)))
    }

    /// A declared property of a branch on a state known by its identity
    /// alone (the latest state of a key that a filter narrows to the
    /// branch): the property of the stored history on that state where it
    /// has the label of the branch, found as any other property of the
    /// state. None under the conditions of `labelled_state`.
    pub(super) fn state_field(&mut self, formula: &CellFormula, name: &str, state: &Value, rows: RowsId) -> Result<Option<Value>> {
        let (crate::storage::cell_operation::Operation::SourceField { .. }, Some(crate::storage::CellInput::Cell(owner))) =
            (&formula.operation, formula.inputs.first())
        else {
            return Ok(None);
        };
        let Some((history, Some(label))) = self.branch_history(*owner)? else {
            return Ok(None);
        };
        // The projection of this very declaration, as in `branch_field`.
        if history.branches.get(&label).and_then(|declared| declared.get(name)) != Some(&formula.id()?) {
            return Ok(None);
        }
        let Some(field) = history.fields.get(name).copied() else {
            return Ok(None);
        };
        let Some(holds) = self.labelled_state(*owner, state, rows)? else {
            return Ok(None);
        };
        let value = super::guard::guarded(self.apply_on_fact(&field, state, rows)?, &holds);
        Ok(Some(self.choice(vec![(holds, value)], Value::null())))
    }

    /// One branch of a history whose states are stored together: the states
    /// with its label. None when no table holds the whole history.
    pub(super) fn branch_rows(&mut self, formula: &CellFormula, population: &str) -> Result<Option<Vec<Scope>>> {
        if !matches!(formula.operation, crate::storage::cell_operation::Operation::HistoryBranch(_)) {
            return Ok(None);
        }
        let Some((history, label)) = self.branch_history(formula.id()?)? else {
            return Ok(None);
        };
        let whole = crate::semantic_plan::source::for_cell(&history.cell, self.fetch())?;
        if self.attempt.recovery(whole.address())?.is_none() {
            return Ok(None);
        }
        let projection = Arc::new(Projection {
            fact: history.cell,
            fields: history.fields.clone(),
            branch: Some(label),
        });
        let mut scopes = self.populations(&history.cell)?;
        for scope in &mut scopes {
            let holds = self.has_label(&history, label, scope.rows)?;
            scope.conditions.push(holds);
            scope.rows = self.bind(scope.rows, population, Binding::Projection(projection.clone()));
        }
        Ok(Some(scopes))
    }

    /// A branch of the stored history whose states `rows` hold: the state
    /// read as a state of the branch, the properties the branch declares,
    /// and whether the state has the label of the branch. The states of the
    /// other branches are outside it. Rows that hold the history were already
    /// chosen with its storage, so this asks for no recovery.
    pub(super) fn held_branch(&mut self, branch: CellId, rows: RowsId) -> Result<Option<HeldBranch>> {
        let Some((history, label)) = self.branch_history(branch)? else {
            return Ok(None);
        };
        let whole = crate::semantic_plan::source::for_cell(&history.cell, self.fetch())?;
        if !matches!(self.rows(rows).binding(whole.address()), Some(Binding::Recovered(_))) {
            return Ok(None);
        }
        let holds = self.has_label(&history, label, rows)?;
        let declared = label
            .and_then(|label| history.branches.get(&label).cloned())
            .unwrap_or_default();
        let projection = Arc::new(Projection {
            fact: history.cell,
            fields: history.fields,
            branch: Some(label),
        });
        Ok(Some(HeldBranch { projection, declared, holds }))
    }

    /// A declared property of a branch read on rows that hold the stored
    /// history of the branch: the projection of the history on the states of
    /// the branch, null on the others.
    pub(super) fn branch_field(&mut self, formula: &CellFormula, name: &str, rows: RowsId) -> Result<Option<Value>> {
        let (crate::storage::cell_operation::Operation::SourceField { .. }, Some(crate::storage::CellInput::Cell(owner))) =
            (&formula.operation, formula.inputs.first())
        else {
            return Ok(None);
        };
        let Some(HeldBranch { projection, declared, holds }) = self.held_branch(*owner, rows)? else {
            return Ok(None);
        };
        // The projection of this very declaration: another namespace may
        // declare a different property of the branch under the same name.
        if declared.get(name) != Some(&formula.id()?) {
            return Ok(None);
        }
        let Some(field) = projection.fields.get(name) else {
            return Ok(None);
        };
        let value = super::guard::guarded(self.cell(field, rows)?, &holds);
        Ok(Some(self.choice(vec![(holds, value)], Value::null())))
    }

    fn known_rows(
        &mut self,
        formula: &CellFormula,
        population: &str,
        base: Option<BaseIdentity>,
        inputs: BTreeMap<CellId, Vec<CellId>>,
    ) -> Result<Vec<Scope>> {
        use super::scope::Rows;
        use crate::sql::relation::{Clause, From, Query, Select};
        let base = base.ok_or("missing key carrier")?;
        let own = crate::history::source_history(formula.id()?, self.fetch())?
            .ok_or("missing primary history")?;
        let mut queries = Vec::new();
        let mut template = None;
        let mut physical: Option<PhysicalType> = None;
        for (input, fields) in inputs {
            for scope in self.populations(&input)? {
                for field in &fields {
                    let mut read = scope.clone();
                    let value = self.cell(field, read.rows)?;
                    let key = self.carried_key(&value, &base, &own.id)?;
                    read.conditions.push(key.sql.clone().is_null(true));
                    let select = Select::new(vec![key.sql.clone().aliased("value")]);
                    queries.push(self.select_from(select, read, Vec::new())?);
                    let kind = key.sql.physical();
                    physical = Some(physical.map_or(kind, |other| other.common(kind)));
                    template = Some(key.as_fact(Some(base.clone()), None));
                }
            }
        }
        let (Some(group), Some(physical)) = (template, physical) else {
            return defect("known without a source");
        };
        // Every witness reads its keys, repeated across revisions and
        // sources. Grouping above UNION ALL keeps one row per key.
        let witnesses = self.cte(&Query::union(queries), "known_witnesses")?;
        let key = Sql::column("w", "value", physical, true);
        let mut unique = Select::new(vec![key.clone().aliased("value")]);
        unique.from = Some(From::aliased(witnesses, "w"));
        unique.clauses.push(Clause::Group(vec![key]));
        let relation = self.cte(&unique.query(), "known")?;
        let alias = self.alias("known");
        let mut rows = Rows::new(relation, &alias, vec![(
            population.to_owned(),
            Binding::Value { physical, group: Some(Arc::new(group)) },
        )]);
        rows.domain = Some(base);
        rows.whole = Some(population.to_owned());
        Ok(vec![Scope::new(self.add_rows(rows))])
    }

    /// A physical key can also supply a reference. The column remains
    /// present in tombstones; only the declared payload is a witness.
    pub(super) fn applicable_reference(
        &mut self, field: CellId, rows: RowsId, value: Value,
    ) -> Result<Value> {
        use crate::history::Kind;
        use crate::semantic_plan::source;
        if !matches!(self.fetch().cell(&field)?.formula.operation,
            crate::storage::cell_operation::Operation::HistoryProjection(_)) {
            return Ok(value);
        }
        let Some((domain, path)) = crate::history::projection(field, self.fetch())? else {
            return Ok(value);
        };
        let [role] = path.as_slice() else { return Ok(value) };
        if domain.kind != Kind::History || crate::history::structural_role(role)
            || !crate::history::reference_targets(field, self.fetch())?
                .is_some_and(|targets| targets.values().any(|d| matches!(d.kind, Kind::Known | Kind::Identity)))
        {
            return Ok(value);
        }
        let version = self.cell(&domain.fields["version"], rows)?.sql;
        let mut alternatives = Vec::new();
        for (tag, fields) in &domain.branches {
            let Some(declaration) = fields.get(role) else { continue };
            let mut active = Sql::compare(crate::sql::relation::Binary::NullSafe,
                version.clone(), Sql::int(*tag), true);
            if let Some(predicate) = self.fetch().cell(declaration)?.formula.source_when() {
                let key = source::for_cell(&domain.variants[&Some(*tag)], self.fetch())?;
                let branch = self.bind(rows, key.address(), Binding::Projection(Arc::new(Projection {
                    fact: domain.cell, fields: domain.fields.clone(), branch: Some(Some(*tag)),
                })));
                let condition = self.cell(&predicate, branch)?;
                active = Sql::predicates(true, true, [active, condition.sql]);
            }
            alternatives.push(active);
        }
        let enabled = Sql::predicates(false, true, alternatives);
        Ok(self.choice(vec![(enabled, value)], Value::null()))
    }

    /// Keep a state exactly when its full typed key and its revision
    /// identify a maximum. The grouped input includes Deleted. Neither
    /// the live test nor predicates above current() are part of that input.
    fn current_states(&mut self, formula: &CellFormula, current: Current) -> Result<Vec<Scope>> {
        let Current {
            input,
            key,
            revision,
            version,
            ..
        } = current;
        let (last, group) = self.last_revisions(formula, input, key, revision)?;
        let signed_version = crate::history::domain(input, self.fetch())?.is_some_and(|history| {
            history.contract.is_some() || history.branches.contains_key(&crate::history::ERROR)
        });
        let mut scopes = self.populations(&input)?;
        for scope in &mut scopes {
            let rows = self.before_window(scope.rows);
            let fact = self.cell(&key, rows)?;
            let probe = self.lookup_key(&fact, &group)?;
            let revision = self.cell(&revision, rows)?.sql;
            let physical = revision.physical();
            let lookup = Lookup::keys(
                last.clone(),
                vec![
                    JoinKey {
                        probe,
                        column: "value".into(),
                        null_safe: false,
                    },
                    JoinKey {
                        probe: revision,
                        column: "__value_1".into(),
                        null_safe: false,
                    },
                ],
                "last_",
            );
            scope
                .conditions
                .push(Sql::found(&lookup, "__value_1", physical).is_null(true));
            let version = self.cell(&version, rows)?;
            scope.conditions.push(if signed_version {
                // Neither Deleted nor an error is a live last state.
                Sql::binary(crate::formula::Operator::Greater, version.sql, Sql::int(0), true)
            } else {
                version.sql.is_null(true)
            });
        }
        Ok(scopes)
    }

    pub(super) fn project_state(
        &mut self,
        projection: &Projection,
        name: &str,
        rows: RowsId,
    ) -> Result<Value> {
        if let ("version", Some(tag)) = (name, projection.branch) {
            return Ok(tag.map_or_else(Value::null, |v| Value::plain(Sql::int(v))));
        }
        match projection.fields.get(name) {
            Some(id) => self.cell(id, rows),
            None if projection.branch.is_some() => Ok(Value::null()),
            None => defect(format!("current projection {name} has no history input")),
        }
    }

    /// A derived nominal set still needs enumeration on the target side
    /// of an application. In particular known keys include deleted facts,
    /// so their rows cannot by themselves implement current projections.
    pub(super) fn derived_history(&mut self, source: &Source) -> Result<bool> {
        match source {
            Source::Input(input) => Ok(can_compute(*input, self.fetch())?),
            _ => Ok(false),
        }
    }

    pub(super) fn history_field(
        &mut self,
        formula: &CellFormula,
        population: &str,
        name: &str,
        rows: RowsId,
    ) -> Result<Option<Value>> {
        let Some(owner) = graph::projection(formula) else {
            return Ok(None);
        };
        let binding = self.rows(rows).binding(population).cloned();
        match &binding {
            Some(Binding::Projection(_)) => return Ok(None),
            Some(Binding::Product { fact }) => {
                if let Some(value) = self.batch_field(formula, fact)? {
                    return Ok(Some(value));
                }
            }
            _ => {}
        }
        match name {
            "latest" if matches!(self.fetch().source_cell(&owner)?.formula.operation, crate::storage::cell_operation::Operation::KnownKeys) => {
                let input = crate::history::source_history(owner, self.fetch())?
                    .ok_or("missing history behind known keys")?;
                let fact = self.fact_of(population, rows)?;
                let grouping = crate::history::current(input.cell, self.fetch())?;
                let (last, group) = self.last_revisions(&grouping, input.cell, input.fields["key"], input.fields["revision"])?;
                let lookup = Lookup::equal(last, self.lookup_key(&fact, &group)?, "value", false, "last_");
                let revision = Sql::found(&lookup, "__value_1", PhysicalType::logical(&input.revision)?);
                let present = revision.clone().is_null(true);
                let id = self.carried_key(&fact, &BaseIdentity::Declared(crate::history::role(&input.family,"key")), &input.id)?;
                let layout = self.shape(crate::formula::ValueShape::Roles(vec!["id".into(), "revision".into()]));
                let state = self.construct_product(layout, vec![id, Value::plain(revision)])
                    .as_fact(Some(BaseIdentity::Declared(input.family)), None);
                Ok(Some(self.choice(vec![(present, state)], Value::null())))
            }
            // A zero-width key is defined on a bound row only. Leave
            // enumeration to the history, including on an empty input.
            "id" if matches!(binding, Some(Binding::Recovered(_)))
                && self
                    .declared_value_type(&formula.id()?)?
                    .is_some_and(|dtype| dtype.is_unit_carrier()) =>
            {
                Ok(Some(Value::unit()))
            }
            "key" => {
                let id = graph::fields(owner, self.fetch())?
                    .get("id")
                    .copied()
                    .ok_or_else(|| crate::CoreError::Internal("history without id".into()))?;
                let id = self.cell(&id, rows)?;
                let domain = self.projection_base(formula)?;
                Ok(Some(id.as_fact(domain, None)))
            }
            "id" if matches!(
                binding,
                Some(Binding::Value { .. } | Binding::Product { .. })
            ) && graph::identity(owner, self.fetch())? =>
            {
                let fact = self.fact_of(population, rows)?;
                Ok(Some(Value::plain(fact.sql)))
            }
            "version" if matches!(self.fetch().source_cell(&owner)?.formula.operation, crate::storage::cell_operation::Operation::KnownKeys) => {
                let known = crate::history::domain(owner, self.fetch())?.ok_or("missing known keys")?;
                let Some(contract) = &known.contract else { return Ok(None) };
                let history = crate::history::source_history(owner, self.fetch())?.ok_or("missing own history")?;
                // Look up the state by its full key and maximum revision
                // before observing its version. Only a genuinely absent
                // state represents a waiting object.
                let latest = self.cell(&known.fields["latest"], rows)?;
                let version = self.apply_on_fact(&history.fields["version"], &latest, rows)?;
                if !contract.allows_waiting() {
                    return Ok(Some(version));
                }
                let waiting = super::layout::missing(&latest, false);
                Ok(Some(self.choice(vec![(waiting, Value::plain(Sql::int(0)))], version)))
            }
            "version" => {
                let cell = self.fetch().source_cell(&owner)?;
                if let crate::storage::cell_operation::Operation::HistoryBranch(tag) =
                    cell.formula.operation
                {
                    return Ok(Some(
                        tag.map_or_else(Value::null, |v| Value::plain(Sql::int(v))),
                    ));
                }
                Ok(None)
            }
            "batch" if matches!(binding, Some(Binding::Recovered(_))) => {
                let Some(Binding::Recovered(bound)) = binding else {
                    unreachable!()
                };
                let generation =
                    self.batch_component(&bound, "(history:batch.generation)", rows)?;
                let id = self.batch_component(&bound, "(history:batch.id)", rows)?;
                let layout = self.shape(crate::formula::ValueShape::Roles(vec![
                    "generation".into(),
                    "id".into(),
                ]));
                let batch = self.construct_product(layout, vec![generation, id]);
                let base = self.projection_base(formula)?;
                Ok(Some(batch.as_fact(base, Some(rows))))
            }
            _ => Ok(None),
        }
    }

    fn projection_base(&mut self, formula: &CellFormula) -> Result<Option<BaseIdentity>> {
        let Some(dtype) = self.declared_value_type(&formula.id()?)? else {
            return defect("history projection without a declared type");
        };
        Ok(super::stored::nominal_domain(&dtype)?)
    }

    pub(super) fn batch_field(
        &mut self,
        formula: &CellFormula,
        fact: &Value,
    ) -> Result<Option<Value>> {
        let Some(name) = graph::batch_field(formula, self.fetch())? else {
            return Ok(None);
        };
        let generation = self.role_value(fact, "generation", PhysicalType::Text);
        let id = self.role_value(fact, "id", PhysicalType::Int);
        let (column, physical) = match name.as_str() {
            "id" => return Ok(Some(id)),
            "generation" => return Ok(Some(generation)),
            "published_at" => ("PUBLISHED_AT", PhysicalType::Timestamp),
            "breaking" => ("BREAKING", PhysicalType::Bool),
            _ => return defect("unknown batch projection"),
        };
        let Access::Fact {
            rows: Some(origin), ..
        } = fact.shape
        else {
            return unsupported("a batch without its managed history");
        };
        let Some(registry) = self.batch_registry(origin)? else {
            return unsupported("a batch without a published managed history registry");
        };
        let lookup = Lookup::keys(
            registry,
            vec![
                JoinKey {
                    probe: generation.sql,
                    column: "GENERATION".into(),
                    null_safe: false,
                },
                JoinKey {
                    probe: id.sql,
                    column: "BATCH_ID".into(),
                    null_safe: false,
                },
            ],
            "batch_",
        );
        Ok(Some(Value::plain(Sql::found(&lookup, column, physical))))
    }

    fn batch_registry(&self, rows: RowsId) -> Result<Option<RelationRef>> {
        for RecoveredBinding { record, read } in self.rows(rows).bindings.recovered().iter() {
            let binding = &record.recovery.reads[read.index()].binding;
            let Some(physical) = self.store.checked_physical_binding(binding)? else {
                continue;
            };
            let Contract::Representation(source) = physical.contract else {
                continue;
            };
            if !matches!(source.fill, crate::refresh::Fill::Changes(_)) {
                continue;
            }
            if let Some((db, table)) = source.storage.table() {
                let scan = self.attempt.scan(&source.name, db, table)?;
                return Ok(Some(RelationRef::Batches(scan)));
            }
        }
        Ok(None)
    }
}
