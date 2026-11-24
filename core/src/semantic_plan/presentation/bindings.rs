//! Request-local lowering of canonical physical contracts.
use super::*;
use crate::formula::ExpressionKind;
use crate::storage::bindings::{
    columns, table_column_names, BindingKind, Contract, InverseBinding, Recovery, Storage,
};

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

impl View<'_> {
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
            physical,
            expression,
            type_key: nominal_domain(&dtype.result)?,
            fact_key_column: None,
        })
    }

    fn decoded_columns(
        &mut self,
        name: String,
        declared: &CellId,
        expression: usize,
        schema: &mut Vec<model::Column>,
    ) -> Result<()> {
        let mut column = self.physical_column(name.clone(), declared, Some(expression), None)?;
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
        let names = if table.is_some() {
            table_column_names(&members)?
                .into_iter()
                .map(Some)
                .collect()
        } else {
            vec![None; members.len()]
        };
        let mut schema = members
            .iter()
            .zip(names)
            .map(|((name, cell), physical)| {
                self.physical_column(name.clone(), cell, None, physical)
            })
            .collect::<Result<Vec<_>>>()?;
        // A declared invertible column (unique, never null) is a trusted data
        // constraint: rows with equal keys cannot exist, so the key identifies
        // the read row without numbering copies over every column.
        let read_key = table
            .as_ref()
            .and_then(|_| {
                schema
                    .iter()
                    .find(|c| c.unique && !c.nullable && c.physical.is_some())
            })
            .map(|c| c.name.clone());
        let identity = Some(crate::model::READ_IDENTITY.into());
        schema.push(model::Column {
            name: crate::model::READ_IDENTITY.into(),
            kind: model::StorageKind::Any,
            nullable: false,
            unique: true,
            physical: None,
            expression: None,
            type_key: None,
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
            read_key,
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
        let id = recovery.decoded.cell(self.physical)?;
        let (formula, decoded) = self.load(&id)?;
        let Value::Set {
            source: Some(source),
            ..
        } = decoded.value
        else {
            return Err("decoder does not return a dimension population".into());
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
                    view.decoded_columns(KEY.into(), &selected.metric.declared, key, &mut schema)?;
                    view.decoded_columns(
                        IDENTITY.into(),
                        &selected.identity.declared,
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
                read_key: None,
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

    pub(super) fn physical_population(
        &mut self,
        population: &Source,
        formula: &CellFormula,
    ) -> Result<Option<model::Source>> {
        let cache = self.source_key(population, formula)?;
        if let Some(id) = self.nominal_plans.get(&cache) {
            return Ok(Some(model::Source::relation(*id)));
        }
        let store = self.physical;
        let mut candidates = Vec::new();
        for (key, binding) in store.published_bindings(BindingKind::Recovery)? {
            if let Contract::Recovery(recovery) = binding.contract {
                let (target_formula, target) = self.load(&recovery.target.cell(store)?)?;
                if let Some(source) = set_source(target.value) {
                    if self.source_key(&source, &target_formula)? == cache {
                        candidates.push((key, recovery));
                    }
                }
            }
        }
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
        if candidates.is_empty() {
            // A recovery over a failed source is the target's implementation;
            // readers get the source's cause.
            for (target, cause) in store.failed_recoveries()? {
                let (target_formula, target) = self.load(&target)?;
                if let Some(source) = set_source(target.value) {
                    if self.source_key(&source, &target_formula)? == cache {
                        return Err(cause.into());
                    }
                }
            }
            return Ok(None);
        }
        if candidates.len() != 1 {
            return Err(
                "ambiguous physical implementations; select a single explicit from contract".into(),
            );
        }
        let (key, recovery) = candidates.pop().unwrap();
        let fact_domain = self.recovered_fact_domain(population, formula, cache.clone())?;
        if !self.active_bindings.insert(key.clone()) {
            return Err("cycle in physical implementation without a terminal read".into());
        }
        let target = columns(store, &recovery.target_selection.cell(store)?)?;
        let decoded = columns(store, &recovery.decoded_selection.cell(store)?)?
            .into_iter()
            .collect::<BTreeMap<_, _>>();
        let (source, schema, projections, identity) =
            self.with_decoder(&key, &recovery, |view| {
                let source = view.decoded_source(&recovery)?;
                let mut schema = Vec::new();
                let mut projections = Vec::new();
                let mut identity = None;
                for (name, cell) in target {
                    let result = view.cell(
                        decoded
                            .get(&name)
                            .ok_or("decoder is missing a selected target metric")?,
                    )?;
                    let column = format!("metric_{cell}");
                    if name == recovery.identity {
                        identity = Some(column.clone());
                    }
                    view.decoded_columns(column.clone(), &cell, result, &mut schema)?;
                    projections.push((cell, column));
                }
                Ok((source, schema, projections, identity))
            })?;
        let id = self.plans.len() + 1;
        self.plans.push(model::Relation {
            id,
            plan: model::Plan::Result {
                result_source: source,
            },
            name: "bound_dimension".into(),
            schema,
            identity,
            fact_domain: Some(fact_domain),
            read_key: None,
        });
        for (cell, column) in projections {
            self.physical_columns
                .insert((cache.clone(), cell), (id, column));
        }
        self.nominal_plans.insert(cache, id);
        self.active_bindings.remove(&key);
        Ok(Some(model::Source::relation(id)))
    }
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
