//! Request-local lowering of canonical physical contracts.
use super::*;
use crate::formula::ExpressionKind;
use crate::storage::bindings::{columns, BindingKind, Contract, InverseBinding, Recovery, Storage};

fn set_source(value: Value) -> Option<Source> {
    match value {
        Value::Set {
            source: Some(source),
            ..
        } => Some(source),
        Value::Set {
            plan: super::super::values::SetPlan::Static(domain),
            ..
        } => Some(Source::Nominal { domain }),
        _ => None,
    }
}

pub(super) struct RecoverySource {
    key: String,
    pub(super) domain: Option<crate::semantic_plan::domains::Domain>,
    pub(super) recovery: Recovery,
}

impl View<'_> {
    pub(super) fn discriminated_probe(
        &mut self,
        function: &CellId,
        parent: usize,
        guard: usize,
    ) -> Result<usize> {
        use crate::model::{PhysicalType, StoredKey};
        let Some(ExpressionKind::Field { plan, name }) =
            self.expressions.get(parent).map(|node| node.kind.clone())
        else {
            return Ok(parent);
        };
        let StaticType::Metric(metric) = self.load(function)?.1.r#type else {
            return Ok(parent);
        };
        let carrier = PhysicalType::logical(&metric.result)?;
        if !matches!(
            carrier,
            PhysicalType::Int | PhysicalType::Decimal | PhysicalType::Text
        ) {
            return Ok(parent);
        }
        let relation = &mut self.plans[plan - 1];
        if !matches!(
            relation.plan,
            model::Plan::Table { .. } | model::Plan::Values { .. }
        ) {
            return Ok(parent);
        }
        let Some(column) = relation.schema.iter().find(|column| column.name == name) else {
            return Ok(parent);
        };
        if !matches!(column.stored_key, Some(StoredKey::ScalarUnion { .. })) {
            return Ok(parent);
        }
        let key = (plan, name);
        let raw = if let Some(&raw) = self.discriminated_columns.get(&key) {
            raw
        } else {
            let mut raw = column.clone();
            raw.physical = Some(
                column
                    .physical
                    .clone()
                    .unwrap_or_else(|| column.name.clone()),
            );
            raw.stored_key = None;
            let mut next = relation.schema.len();
            let name = loop {
                let name = format!("__typeql_stored_key_{next}");
                if !relation.schema.iter().any(|column| column.name == name) {
                    break name;
                }
                next += 1;
            };
            raw.name = name.clone();
            relation.schema.push(raw);
            let raw = self.allocate(Expression {
                meta: Default::default(),
                kind: ExpressionKind::Field { plan, name },
            })?;
            self.discriminated_columns.insert(key, raw);
            raw
        };
        self.allocate(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Call {
                name: format!("selected_key_{}", carrier.projection()),
                arguments: vec![guard, raw],
            },
        })
    }

    pub(super) fn physical_reference(
        &mut self,
        domain: &Type,
        plan: usize,
        name: String,
        #[cfg(test)] fixture_identity: bool,
    ) -> Result<usize> {
        let key = Source::Nominal {
            domain: domain.clone(),
        }
        .comparison_key()?;
        if let Some((parent, row, source)) = self
            .pullbacks
            .iter()
            .rev()
            .find(|pullback| pullback.from == key)
            .map(|pullback| (pullback.parent, pullback.row, pullback.source.clone()))
        {
            #[cfg(test)]
            if fixture_identity
                && !row
                && self.plans[plan - 1].identity.as_deref() == Some(name.as_str())
            {
                return Ok(parent);
            }
            if !row || source.plan() != Some(plan) {
                return self.allocate(crate::formula::Expression {
                    meta: crate::formula::Metadata {
                        target_plan: Some(plan),
                        ..Default::default()
                    },
                    kind: ExpressionKind::Property { parent, name },
                });
            }
        }
        // A table joined by identity is read by the identity of the fact of
        // the population (reverse-sources.md «Несколько таблиц одного
        // множества»).
        if let Some(&population) = self.nominal_plans.get(&format!("joined:{plan}")) {
            let identity = self.plans[population - 1]
                .identity
                .clone()
                .ok_or("joined population has no identity")?;
            let parent = self.allocate(crate::formula::Expression {
                meta: Default::default(),
                kind: ExpressionKind::Field {
                    plan: population,
                    name: identity,
                },
            })?;
            return self.allocate(crate::formula::Expression {
                meta: crate::formula::Metadata {
                    target_plan: Some(plan),
                    inner_join: self.complete_vertical_joins.contains(&plan),
                    ..Default::default()
                },
                kind: ExpressionKind::Property { parent, name },
            });
        }
        self.allocate(crate::formula::Expression {
            meta: Default::default(),
            kind: ExpressionKind::Field { plan, name },
        })
    }
    fn physical_column(
        &mut self,
        name: String,
        cell: &CellId,
        expression: Option<usize>,
        physical: Option<String>,
    ) -> Result<model::Column> {
        let (_, value) = self.load(cell)?;
        let (Value::Metric(plan), crate::semantic_plan::values::StaticType::Metric(dtype)) =
            (value.value, value.r#type)
        else {
            return Err("physical column must be a metric".into());
        };
        let kind = dtype.result.storage_kind()?;
        Ok(model::Column {
            name: name.clone(),
            kind,
            nullable: plan.properties.nullable,
            unique: plan.unique,
            stored_key: if expression.is_none()
                && crate::sql::scalar::PhysicalType::logical(&dtype.result)?
                    == crate::model::PhysicalType::Variant
            {
                stored_key(&dtype.result)?
            } else {
                None
            },
            physical,
            expression,
            physical_type: Some(crate::sql::scalar::PhysicalType::logical(&dtype.result)?),
            type_key: nominal_domain(&dtype.result)?,
            fact_key_column: None,
        })
    }

    fn decoded_columns(
        &mut self,
        name: String,
        declared: &CellId,
        decoded: &CellId,
        expression: usize,
        schema: &mut Vec<model::Column>,
    ) -> Result<()> {
        let mut column = self.physical_column(name.clone(), declared, Some(expression), None)?;
        // A lookup by a stored key gives null for a null or dangling key even
        // where the promised property is nonnull: SQL guards on the value.
        if let Value::Metric(plan) = self.load(decoded)?.1.value {
            column.nullable |= plan.properties.nullable;
        }
        let (_, value) = self.load(declared)?;
        let StaticType::Metric(dtype) = value.r#type else {
            return Err("decoded column must be a metric".into());
        };
        if column.type_key.is_none() && dtype.result.needs_fact_key() {
            let key = format!("{name}_fact_key");
            column.fact_key_column = Some(key.clone());
            schema.push(model::Column {
                name: key,
                kind: model::StorageKind::Any,
                nullable: column.nullable,
                expression: Some(self.exact_key(expression)?),
                ..Default::default()
            });
        }
        schema.push(column);
        Ok(())
    }
    pub(super) fn physical_read(&mut self, key: &str) -> Result<model::Source> {
        let cache = format!("read:{key}");
        if let Some(id) = self.nominal_plans.get(&cache) {
            return Ok(model::Source::relation(*id));
        }
        let store = self.physical;
        let binding = store
            .checked_physical_binding(key)?
            .ok_or("selected physical source no longer exists")?;
        let Contract::Representation(source) = binding.contract else {
            return Err("implementation read is not a representation".into());
        };
        let members = columns(store, &source.selection.cell(store)?)?;
        let table = source
            .storage
            .table()
            .map(|(database, table)| format!("{database}.{table}"));
        // A column keeps its physical name; a catalog has no physical names.
        let names = members
            .iter()
            .map(|(name, _)| table.as_ref().map(|_| name.clone()))
            .collect::<Vec<_>>();
        let mut schema = members
            .iter()
            .zip(names)
            .map(|((name, cell), physical)| {
                self.physical_column(name.clone(), cell, None, physical)
            })
            .collect::<Result<Vec<_>>>()?;
        // A table row is identified only by its row key (semantics §5.4);
        // no row number over the stored columns is synthesized.
        let row_key = match table {
            Some(_) => Some(
                store
                    .row_key(key)?
                    .ok_or("implementation read is not a representation")?
                    .parts
                    .into_iter()
                    .map(|part| part.name)
                    .collect::<Vec<_>>(),
            ),
            None => None,
        };
        let identity = Some(crate::model::READ_IDENTITY.into());
        schema.push(model::Column {
            name: crate::model::READ_IDENTITY.into(),
            kind: model::StorageKind::Any,
            nullable: false,
            unique: true,
            physical: None,
            expression: None,
            physical_type: None,
            type_key: None,
            stored_key: None,
            fact_key_column: None,
        });
        let rows = match source.storage {
            Storage::Finite { rows } => rows,
            _ => vec![],
        };
        let id = self.plans.len() + 1;
        self.plans.push(model::Relation {
            id,
            plan: match table {
                Some(table) => model::Plan::Table { table },
                None => model::Plan::Values { rows },
            },
            name: format!("read_{}", &key[..12.min(key.len())]),
            schema,
            identity,
            fact_domain: Some(model::FactDomain::PhysicalRead(key.into())),
            row_key,
        });
        self.nominal_plans.insert(cache, id);
        Ok(model::Source::relation(id))
    }

    fn with_decoder<T>(
        &mut self,
        binding: &str,
        recovery: &Recovery,
        lower: impl FnOnce(&mut Self) -> Result<T>,
    ) -> Result<T> {
        let outer = self
            .decoder_scope
            .replace((binding.into(), recovery.clone()));
        let result = lower(self);
        self.decoder_scope = outer;
        result
    }

    fn decoded_source(&mut self, recovery: &Recovery) -> Result<model::Source> {
        let id = recovery.population.cell(self.physical)?;
        let (formula, decoded) = self.load(&id)?;
        let Value::Set {
            source: Some(source),
            ..
        } = decoded.value
        else {
            return Err("recovery does not read a dimension population".into());
        };
        self.source(&id, &formula, &source)
    }

    fn recovered_fact_domain(
        &mut self,
        source: &Source,
        formula: &CellFormula,
        cache: String,
    ) -> Result<model::FactDomain> {
        let resolved = self.resolve_source(source, formula)?;
        let mut base = &resolved;
        while let Source::Filter { input, .. } = base {
            base = input;
        }
        if let Source::Nominal { domain } = base {
            if let Some(base) = nominal_domain(domain)? {
                return Ok(model::FactDomain::Nominal(base));
            }
        }
        Ok(model::FactDomain::Population(cache))
    }

    pub(super) fn inverse_binding(
        &mut self,
        selected: InverseBinding,
    ) -> Result<(model::Source, usize, usize)> {
        const KEY: &str = "inverse_key";
        const IDENTITY: &str = "inverse_identity";
        let cache = format!("inverse:{}:{}", selected.binding, selected.metric.declared);
        let plan = if let Some(&id) = self.nominal_plans.get(&cache) {
            id
        } else {
            if !self.active_bindings.insert(cache.clone()) {
                return Err("cycle in physical implementation without a terminal read".into());
            }
            let (formula, target) = self.load(&selected.recovery.target.cell(self.physical)?)?;
            let source =
                set_source(target.value).ok_or("inverse binding target is not a dimension")?;
            let target_key = self.source_key(&source, &formula)?;
            let fact_domain = self.recovered_fact_domain(&source, &formula, target_key)?;
            // The logical key and identity may be recoverable even if an
            // unrelated column of the same dimension uses this very lookup.
            let (result_source, schema) =
                self.with_decoder(&selected.binding, &selected.recovery, |view| {
                    let result_source = view.decoded_source(&selected.recovery)?;
                    let key = view.cell(&selected.metric.decoded)?;
                    let identity = view.cell(&selected.identity.decoded)?;
                    let mut schema = Vec::new();
                    view.decoded_columns(
                        KEY.into(),
                        &selected.metric.declared,
                        &selected.metric.decoded,
                        key,
                        &mut schema,
                    )?;
                    view.decoded_columns(
                        IDENTITY.into(),
                        &selected.identity.declared,
                        &selected.identity.decoded,
                        identity,
                        &mut schema,
                    )?;
                    Ok((result_source, schema))
                })?;
            let id = self.plans.len() + 1;
            self.plans.push(model::Relation {
                id,
                plan: model::Plan::Result { result_source },
                name: "inverse_binding".into(),
                schema,
                identity: Some(IDENTITY.into()),
                fact_domain: Some(fact_domain),
                row_key: None,
            });
            self.active_bindings.remove(&cache);
            self.nominal_plans.insert(cache, id);
            id
        };
        let mut field = |name: &str| {
            self.allocate(Expression {
                meta: Default::default(),
                kind: ExpressionKind::Field {
                    plan,
                    name: name.into(),
                },
            })
        };
        Ok((
            model::Source::relation(plan),
            field(KEY)?,
            field(model::FACT_IDENTITY)?,
        ))
    }

    pub(super) fn recoveries(&mut self) -> Result<&[RecoverySource]> {
        if self.recoveries.is_none() {
            let mut recoveries = Vec::new();
            for (key, binding) in self.physical.published_bindings(BindingKind::Recovery)? {
                let Contract::Recovery(recovery) = binding.contract else {
                    continue;
                };
                let (formula, target) = self.load(&recovery.target.cell(self.physical)?)?;
                let population = set_source(target.value)
                    .map(|source| self.source_key(&source, &formula))
                    .transpose()?;
                if let Some(population) = population {
                    self.recovery_by_population
                        .entry(population)
                        .or_default()
                        .push(recoveries.len());
                }
                recoveries.push(RecoverySource {
                    key,
                    domain: self
                        .physical
                        .cell_dimension_domain(&recovery.target.cell(self.physical)?)?,
                    recovery,
                });
            }
            self.recoveries = Some(recoveries);
        }
        Ok(self.recoveries.as_deref().unwrap())
    }

    fn failed_recovery_sources(&mut self) -> Result<&BTreeMap<String, String>> {
        if self.failed_recovery_sources.is_none() {
            let mut failures = BTreeMap::new();
            for (target, cause) in self.physical.failed_recoveries()? {
                let (formula, target) = self.load(&target)?;
                if let Some(source) = set_source(target.value) {
                    failures
                        .entry(self.source_key(&source, &formula)?)
                        .or_insert(cause);
                }
            }
            self.failed_recovery_sources = Some(failures);
        }
        Ok(self.failed_recovery_sources.as_ref().unwrap())
    }

    pub(super) fn physical_population(
        &mut self,
        population: &Source,
        formula: &CellFormula,
    ) -> Result<Option<model::Source>> {
        let cache = self.source_key(population, formula)?;
        let wanted = self.wanted_metric.take();
        if self.missing_physical_populations.contains(&cache) {
            return Ok(None);
        }
        let cached = self.nominal_plans.get(&cache).copied();
        if let Some(id) = cached {
            if wanted.as_ref().is_none_or(|metric| {
                self.physical_columns
                    .contains_key(&(cache.clone(), metric.clone()))
            }) {
                return Ok(Some(model::Source::relation(id)));
            }
        }
        let store = self.physical;
        let mut candidates = Vec::new();
        // A table of the set joined by identity implements only the
        // properties it stores (reverse-sources.md «Несколько таблиц
        // одного множества»); the population is never read from it.
        let mut joins = BTreeSet::new();
        self.recoveries()?;
        for &index in self
            .recovery_by_population
            .get(&cache)
            .into_iter()
            .flatten()
        {
            let RecoverySource { key, recovery, .. } = &self.recoveries.as_ref().unwrap()[index];
            for (index, join) in recovery.joins.iter().enumerate() {
                let join_key = format!("{key}:join:{index}");
                joins.insert(join_key.clone());
                candidates.push((join_key, join.clone()));
            }
            candidates.push((key.clone(), recovery.clone()));
        }
        let has_candidates = !candidates.is_empty();
        // A decoder reads a property only through an implementation over its
        // own selected sources; validation proved exactly one of them.
        if let (true, Some((_, scope))) = (candidates.len() > 1, &self.decoder_scope) {
            candidates.retain(|(_, recovery): &(String, Recovery)| {
                recovery
                    .sources
                    .values()
                    .all(|read| scope.sources.values().any(|selected| selected == read))
            });
        }
        // A read of one declared metric selects the implementation of that
        // metric, as model validation does (reverse-sources.md, «Свойство
        // найденного факта»).
        if let (true, Some(metric)) = (candidates.len() > 1, &wanted) {
            let metric = store.physical_declared_metric(metric)?;
            let mut implementing = Vec::new();
            for (key, recovery) in candidates {
                if columns(store, &recovery.target_selection.cell(store)?)?
                    .iter()
                    .any(|(_, cell)| *cell == metric)
                {
                    implementing.push((key, recovery));
                }
            }
            candidates = implementing;
        }
        if candidates.len() > 1 {
            candidates.retain(|(key, _)| !joins.contains(key));
        }
        if let (Some(id), true) = (cached, candidates.is_empty()) {
            return Ok(Some(model::Source::relation(id)));
        }
        if candidates.is_empty() {
            // A recovery over a failed source is the target's implementation;
            // readers get the source's cause.
            if let Some(cause) = self.failed_recovery_sources()?.get(&cache) {
                return Err(cause.clone().into());
            }
            // Filtering by a specific reader may reject candidates that a
            // later reader of the same population can still use.
            if !has_candidates {
                self.missing_physical_populations.insert(cache);
            }
            return Ok(None);
        }
        if candidates.len() != 1 {
            return Err(
                "ambiguous physical implementations; select a single explicit from contract".into(),
            );
        }
        let (key, recovery) = candidates.pop().unwrap();
        let implementation = format!("implementation:{key}:{cache}");
        if let Some(id) = self.nominal_plans.get(&implementation) {
            return Ok(Some(model::Source::relation(*id)));
        }
        // The population is read before a table joined to it.
        let population_plan = match joins.contains(&key) {
            true => self
                .physical_population(population, formula)?
                .and_then(|source| source.plan()),
            false => None,
        };
        let mut complete_vertical_join = false;
        if population_plan.is_some() {
            if let Some(binding) = recovery.sources.values().next() {
                if let Some(binding) = store.checked_physical_binding(binding)? {
                    if let Contract::Representation(table) = binding.contract {
                        let (formula, domain) = self.load(&table.domain.cell(store)?)?;
                        if let Some(domain) = set_source(domain.value) {
                            complete_vertical_join = self.source_key(&domain, &formula)? == cache;
                        }
                    }
                }
            }
        }
        // A fact-valued target is identified by the value of its key, as the
        // computed population is: no separate fact domain tags its keys.
        // The fact of a union of bases is its recovered reference: it keeps
        // the fact key of its base, as a fact value does.
        let target_cell = recovery.target.cell(store)?;
        let union_fact = columns(store, &recovery.target_selection.cell(store)?)?
            .iter()
            .any(|(name, cell)| *name == recovery.identity && *cell == target_cell);
        let fact_domain = if recovery.is_fact_value() || union_fact {
            None
        } else {
            Some(self.recovered_fact_domain(population, formula, cache.clone())?)
        };
        let fact_type = match self.load(&recovery.target.cell(store)?)?.1.r#type {
            StaticType::Set(dtype) => dtype,
            _ => return Err("recovered target is not a dimension".into()),
        };
        if !self.active_bindings.insert(key.clone()) {
            return Err("cycle in physical implementation without a terminal read".into());
        }
        let target = columns(store, &recovery.target_selection.cell(store)?)?;
        let decoded = store.recovery_fields(&recovery)?;
        let (source, schema, projections, identity) =
            self.with_decoder(&key, &recovery, |view| {
                let source = view.decoded_source(&recovery)?;
                let mut schema = Vec::new();
                let mut projections = Vec::new();
                let mut identity = None;
                let mut values = BTreeMap::new();
                for (index, (name, cell)) in target.into_iter().enumerate() {
                    let source = decoded
                        .get(&name)
                        .ok_or("recovery is missing a promised property")?;
                    let result = view.cell(source)?;
                    // The fact of a union of bases is its own identity: the
                    // reference recovered through the branch keys.
                    let declared = match view.load(&cell)?.1.value {
                        Value::Set { .. } => *source,
                        _ => cell,
                    };
                    let result = view.within_promised(&declared, source, result)?;
                    let column = match declared == cell {
                        true => format!("metric_{name}_{}", index + 1),
                        false => FACT_VALUE.to_owned(),
                    };
                    if name == recovery.identity {
                        identity = Some(column.clone());
                    }
                    values.insert(name, result);
                    view.decoded_columns(column.clone(), &declared, source, result, &mut schema)?;
                    projections.push((cell, column));
                }
                if recovery.is_fact_value() {
                    let value = view.fact_value(&fact_type, &recovery.fact_value, &values)?;
                    let key = format!("{FACT_VALUE}_fact_key");
                    schema.push(model::Column {
                        name: key.clone(),
                        kind: model::StorageKind::Any,
                        nullable: false,
                        expression: Some(view.exact_key(value)?),
                        ..Default::default()
                    });
                    schema.push(model::Column {
                        name: FACT_VALUE.into(),
                        kind: model::StorageKind::Any,
                        nullable: false,
                        unique: true,
                        expression: Some(value),
                        fact_key_column: Some(key),
                        ..Default::default()
                    });
                    identity = Some(FACT_VALUE.into());
                }
                Ok((source, schema, projections, identity))
            })?;
        let id = self.plans.len() + 1;
        if complete_vertical_join {
            self.complete_vertical_joins.insert(id);
        }
        self.plans.push(model::Relation {
            id,
            plan: model::Plan::Result {
                result_source: source,
            },
            name: "bound_dimension".into(),
            schema,
            identity,
            fact_domain,
            row_key: None,
        });
        for (cell, column) in projections {
            self.physical_columns
                .entry((cache.clone(), cell))
                .or_insert((id, column));
        }
        self.nominal_plans.insert(implementation, id);
        match population_plan {
            Some(population) => {
                self.nominal_plans
                    .insert(format!("joined:{id}"), population);
            }
            None => {
                self.nominal_plans.entry(cache).or_insert(id);
            }
        }
        self.active_bindings.remove(&key);
        Ok(Some(model::Source::relation(id)))
    }
}

const FACT_VALUE: &str = crate::model::FACT_VALUE_IDENTITY;

impl View<'_> {
    /// A reference into a filtered subset is recovered through the lookup of
    /// its wider base; the lookup carries the subset's condition and a fact
    /// outside the subset gives null (semantics §5.4.1, rule 4).
    fn within_promised(
        &mut self,
        declared: &CellId,
        decoded: &CellId,
        value: usize,
    ) -> Result<usize> {
        let null = Type::builtin(super::super::identity::BuiltinKind::Null);
        // Only a reference recovered by a key lookup: the lookup reads the
        // whole base of the subset.
        let (decoded_formula, _) = self.load(decoded)?;
        if !matches!(
            decoded_formula.operation,
            Operation::Call {
                method: crate::storage::cell_operation::Method::Inverse,
                ..
            }
        ) {
            return Ok(value);
        }
        let (formula, _) = self.load(declared)?;
        // The declared result type: the subset itself or its union with Null.
        let Operation::SourceField { .. } = formula.operation else {
            return Ok(value);
        };
        let Some(CellInput::Cell(mut set)) = formula.inputs.get(1).cloned() else {
            return Ok(value);
        };
        let mut depth = 0;
        let source = loop {
            depth += 1;
            let (set_formula, completed) = self.load(&set)?;
            if let Value::Set {
                source: Some(source @ Source::Filter { .. }),
                ..
            } = completed.value
            {
                break Some((set_formula, source));
            }
            let parts = set_formula
                .inputs
                .iter()
                .filter_map(|input| match input {
                    CellInput::Cell(cell) => Some(*cell),
                    CellInput::Name(_) => None,
                })
                .collect::<Vec<_>>();
            let mut next = None;
            for part in parts {
                if let StaticType::Set(dtype) = self.load(&part)?.1.r#type {
                    if !dtype.subtype(&null)? {
                        next = Some(part);
                    }
                }
            }
            match next {
                Some(part) if depth < 8 => set = part,
                _ => break None,
            }
        };
        let Some((set_formula, source)) = source else {
            return Ok(value);
        };
        // The subset is lowered through the recovery of its base, outside the
        // referring set's own tables.
        let scope = self.decoder_scope.take();
        let lowered = self.source(&set, &set_formula, &source);
        self.decoder_scope = scope;
        let lowered = lowered?;
        let plan = lowered
            .plan()
            .ok_or("a referenced subset has no population")?;
        let candidate = self.allocate(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Field {
                plan,
                name: model::FACT_IDENTITY.into(),
            },
        })?;
        let member = self.allocate(Expression {
            meta: Default::default(),
            kind: ExpressionKind::InQuery {
                value,
                candidate,
                candidate_source: Box::new(lowered),
            },
        })?;
        let otherwise = self.allocate(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Literal {
                value: false.into(),
            },
        })?;
        let when = self.allocate(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Coalesce {
                arguments: vec![member, otherwise],
            },
        })?;
        let none = self.allocate(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Null {},
        })?;
        self.allocate(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Case {
                branches: vec![crate::formula::Branch {
                    when,
                    then_value: value,
                }],
                default: none,
            },
        })
    }
}

impl View<'_> {
    /// The value of a recovered fact of an image or a by-key result: its key,
    /// rebuilt from the decoded projections with the roles and nesting of the
    /// key type, so its fact key equals that of the computed population.
    fn fact_value(
        &mut self,
        dtype: &Type,
        projections: &[crate::storage::bindings::FactProjection],
        values: &BTreeMap<String, usize>,
    ) -> Result<usize> {
        let null = Type::builtin(super::super::identity::BuiltinKind::Null);
        let mut leaves = BTreeMap::new();
        let fields = match dtype.set_node() {
            Some(crate::sets::Node::Product { fields, .. }) => fields.clone(),
            _ => Vec::new(),
        };
        if fields.is_empty() || projections.iter().any(|p| p.path.is_empty()) {
            return self.fact_value_at(
                dtype,
                &mut Vec::new(),
                projections,
                values,
                &null,
                &mut leaves,
            );
        }
        // A named key carries its roles on the outer tuple, as `tq.tuple` does.
        let mut parts = Vec::new();
        for side in ["left", "right"] {
            let component = dtype
                .component(side, true, &null)?
                .ok_or("fact value role is not stored")?;
            let mut path = vec![side.to_owned()];
            parts.push(self.fact_value_at(
                &component,
                &mut path,
                projections,
                values,
                &null,
                &mut leaves,
            )?);
        }
        let mut named = Vec::new();
        for field in &fields {
            let value = *leaves
                .get(&field.path)
                .ok_or("fact value role is not a decoded projection")?;
            named.push(crate::formula::NamedField {
                name: field.name.clone(),
                value,
            });
        }
        let mut meta = crate::formula::Metadata::default();
        meta.named_fields = Some(named);
        self.allocate(crate::formula::Expression {
            meta,
            kind: ExpressionKind::Call {
                name: "tuple".into(),
                arguments: parts,
            },
        })
    }

    fn fact_value_at(
        &mut self,
        dtype: &Type,
        path: &mut Vec<String>,
        projections: &[crate::storage::bindings::FactProjection],
        values: &BTreeMap<String, usize>,
        null: &Type,
        leaves: &mut BTreeMap<Vec<String>, usize>,
    ) -> Result<usize> {
        if let Some(projection) = projections.iter().find(|p| p.path == *path) {
            let value = *values
                .get(&projection.field)
                .ok_or("recovery is missing a fact value projection")?;
            leaves.insert(path.clone(), value);
            return Ok(value);
        }
        let mut parts = Vec::new();
        for side in ["left", "right"] {
            let component = dtype
                .component(side, true, null)?
                .ok_or("fact value role is not stored")?;
            path.push(side.into());
            parts.push(self.fact_value_at(&component, path, projections, values, null, leaves)?);
            path.pop();
        }
        let value = self.allocate(crate::formula::Expression {
            meta: Default::default(),
            kind: ExpressionKind::Call {
                name: "tuple".into(),
                arguments: parts,
            },
        })?;
        leaves.insert(path.clone(), value);
        Ok(value)
    }
}

fn stored_key(dtype: &Type) -> Result<Option<model::StoredKey>> {
    use crate::sets::Node;
    use model::StoredKey;
    let null = Type::builtin(super::super::identity::BuiltinKind::Null);
    let dtype = dtype.without_null(&null)?;
    let carrier = dtype.carrier();
    if let Some(base) = nominal_domain(carrier)? {
        return Ok(Some(StoredKey::Nominal(base)));
    }
    let alternatives = match carrier.set_node() {
        Some(Node::Union { parts }) => parts.iter().collect::<Vec<_>>(),
        _ => vec![&dtype],
    };
    if !alternatives
        .iter()
        .any(|alternative| alternative.has_product_type())
    {
        use super::super::identity::BuiltinKind;
        use crate::sql::scalar::PhysicalType;
        let unit_type = Type::builtin(BuiltinKind::Unit);
        let unit = alternatives.contains(&&unit_type);
        let kinds = alternatives
            .iter()
            .filter(|alternative| ***alternative != unit_type)
            .map(|alternative| PhysicalType::logical(alternative))
            .collect::<Result<BTreeSet<_>>>()?;
        if (unit || kinds.len() > 1) && !kinds.contains(&PhysicalType::Variant) {
            return Ok(Some(StoredKey::ScalarUnion {
                kinds: kinds.into_iter().collect(),
                unit,
            }));
        }
        return Ok(Some(StoredKey::Scalar(PhysicalType::logical(&dtype)?)));
    }
    let mut roles = None;
    for alternative in alternatives {
        let Some(Node::Product { fields, .. }) = alternative.set_node() else {
            return Ok(None);
        };
        let names = fields
            .iter()
            .map(|field| field.name.clone())
            .collect::<Vec<_>>();
        if roles.as_ref().is_some_and(|roles| *roles != names) {
            return Ok(None);
        }
        roles = Some(names);
    }
    let [Some(left), Some(right)] = [
        carrier.component("left", true, &null)?,
        carrier.component("right", true, &null)?,
    ] else {
        return Ok(None);
    };
    let [Some(left), Some(right)] = [stored_key(&left)?, stored_key(&right)?] else {
        return Ok(None);
    };
    Ok(Some(StoredKey::Product {
        roles: roles.unwrap_or_default(),
        left: Box::new(left),
        right: Box::new(right),
    }))
}

pub(super) fn nominal_domain(dtype: &Type) -> Result<Option<super::super::identity::BaseIdentity>> {
    use super::super::identity::{BaseIdentity, BuiltinKind};
    use crate::sets::Node;
    Ok(match dtype.carrier() {
        Type::Base(base @ BaseIdentity::Declared(_)) => Some(base.clone()),
        Type::Set(node) => match node.as_ref() {
            Node::Literal { primitive, .. } => nominal_domain(primitive)?,
            Node::Union { parts } => {
                let mut domain = None;
                for part in parts {
                    if *part == Type::builtin(BuiltinKind::Null) {
                        continue;
                    }
                    let Some(key) = nominal_domain(part)? else {
                        return Ok(None);
                    };
                    if domain.as_ref().is_some_and(|domain| *domain != key) {
                        return Ok(None);
                    }
                    domain = Some(key);
                }
                domain
            }
            _ => None,
        },
        _ => None,
    })
}
