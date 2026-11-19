//! Request-local lowering of canonical physical contracts.
use super::*;
use crate::storage::bindings::{columns, Contract, Storage};
impl<R, B> View<'_, R, B>
where
    R: FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    B: FnMut(&CellId, &Type) -> Result<model::Plan>,
{
    pub(super) fn physical_reference(
        &mut self,
        domain: &Type,
        plan: usize,
        name: String,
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
            if !row || source.plan() != Some(plan) {
                return self.allocate(crate::formula::Expression::Property {
                    meta: crate::formula::Metadata {
                        target_plan: Some(plan),
                        ..Default::default()
                    },
                    parent,
                    name,
                });
            }
        }
        self.allocate(crate::formula::Expression::Field {
            meta: Default::default(),
            plan,
            name,
        })
    }
    fn physical_column(
        &mut self,
        name: String,
        cell: &CellId,
        expression: Option<usize>,
        table: Option<&str>,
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
            physical: table.map(|table| model::Physical {
                table: table.into(),
                column: name.to_uppercase(),
                source_name: None,
                unique: Some(plan.unique),
                nullable: Some(plan.properties.nullable),
                grain: None,
            }),
            expression,
            formula: expression,
            unused: false,
            value_type: None,
            type_key: nominal_domain(&dtype.result)?,
            description: None,
        })
    }
    pub(super) fn physical_read(&mut self, key: &str) -> Result<model::Source> {
        let cache = format!("read:{key}");
        if let Some(id) = self.nominal_plans.get(&cache) {
            return Ok(model::Source {
                tag: "plan".into(),
                id: Some(*id),
                ..Default::default()
            });
        }
        let store = self
            .physical
            .ok_or("implementation reads require request-time physical bindings")?;
        let binding = store
            .physical_binding(key)?
            .ok_or("selected physical source no longer exists")?;
        let Contract::Representation(source) = binding.contract else {
            return Err("implementation read is not a representation".into());
        };
        let members = columns(store, &source.selection.cell(store)?)?;
        let table = match &source.storage {
            Storage::Table { database, table } => Some(format!("{database}.{table}")),
            Storage::Finite { .. } => None,
        };
        let mut schema = members
            .iter()
            .map(|(name, cell)| self.physical_column(name.clone(), cell, None, table.as_deref()))
            .collect::<Result<Vec<_>>>()?;
        let identity = Some("__typeql_read_identity".into());
        schema.push(model::Column {
            name: "__typeql_read_identity".into(),
            kind: "any".into(),
            nullable: false,
            unique: true,
            physical: None,
            expression: None,
            formula: None,
            unused: true,
            value_type: None,
            type_key: None,
            description: None,
        });
        let rows = match source.storage {
            Storage::Finite { rows } => rows.into_iter().map(|row|row.into_iter().map(|(name,value)|(name,value.json())).collect()).collect(),
            _ => vec![],
        };
        let id = self.plans.len() + 1;
        self.plans.push(model::Plan {
            id,
            tag: if table.is_some() { "table" } else { "values" }.into(),
            name: format!("read_{}", &key[..12.min(key.len())]),
            schema,
            identity,
            fact_domain: Some(format!("read:{key}")),
            table,
            rows,
            input: None,
            left: None,
            right: None,
            branches: vec![],
            conditions: vec![],
            result_source: None,
            projections: BTreeMap::new(),
        });
        self.nominal_plans.insert(cache, id);
        Ok(model::Source {
            tag: "plan".into(),
            id: Some(id),
            ..Default::default()
        })
    }
    pub(super) fn physical_population(&mut self, population: &Source, formula: &CellFormula) -> Result<Option<model::Source>> {
        let cache = self.source_key(population, formula)?;
        if let Some(id) = self.nominal_plans.get(&cache) {
            return Ok(Some(model::Source {
                tag: "plan".into(),
                id: Some(*id),
                ..Default::default()
            }));
        }
        let store = self
            .physical
            .ok_or("SQL source requires explicit bindings")?;
        let mut candidates = Vec::new();
        for (key, binding) in store.physical_bindings()? {
            if let Contract::Recovery(recovery) = binding.contract {
                let (target_formula, target) = self.load(&recovery.target.cell(store)?)?;
                if let Value::Set {plan, source} = target.value {
                    let source = match (source, plan) {
                        (Some(source), _) => source,
                        (None, super::super::values::SetPlan::Static(domain)) => Source::Nominal { domain },
                        _ => continue,
                    };
                    if self.source_key(&source, &target_formula)? == cache {
                        candidates.push((key, recovery));
                    }
                }
            }
        }
        if candidates.is_empty() { return Ok(None); }
        if candidates.len() != 1 {
            return Err("ambiguous physical implementations; select a single explicit from contract".into());
        }
        let (key, recovery) = candidates.pop().unwrap();
        let resolved = super::super::values::resolve_source(population, formula, |id| {
            let (formula, value) = self.load(id)?;
            Ok((formula, value.value))
        })?;
        let mut base = &resolved;
        while let Source::Filter { input, .. } = base {
            base = input;
        }
        let fact_domain = if let Source::Nominal { domain } = base {
            nominal_domain(domain)?.unwrap_or_else(|| cache.clone())
        } else {
            cache.clone()
        };
        if !self.active_bindings.insert(key.clone()) {
            return Err("cycle in physical implementation without a terminal read".into());
        }
        store.physical_validate(&recovery)?;
        let (formula, decoded) = self.load(&recovery.decoded.cell(store)?)?;
        let Value::Set {
            source: Some(source),
            ..
        } = decoded.value
        else {
            return Err("decoder does not return a dimension population".into());
        };
        let source = self.source(&recovery.decoded.cell(store)?, &formula, &source)?;
        let target = columns(store, &recovery.target_selection.cell(store)?)?;
        let decoded = columns(store, &recovery.decoded_selection.cell(store)?)?
            .into_iter()
            .collect::<BTreeMap<_, _>>();
        let mut schema = Vec::new();
        let mut projections = Vec::new();
        let mut identity = None;
        for (name, cell) in target {
            let result = self.cell(
                decoded
                    .get(&name)
                    .ok_or("decoder is missing a selected target metric")?,
            )?;
            let column = format!("metric_{}", cell.0);
            if name == recovery.identity {
                identity = Some(column.clone());
            }
            schema.push(self.physical_column(column.clone(), &cell, Some(result), None)?);
            projections.push((cell, column));
        }
        let id = self.plans.len() + 1;
        self.plans.push(model::Plan {
            id,
            tag: "result".into(),
            name: "bound_dimension".into(),
            schema,
            identity,
            fact_domain: Some(fact_domain),
            table: None,
            rows: vec![],
            input: None,
            left: None,
            right: None,
            branches: vec![],
            conditions: vec![],
            result_source: Some(source),
            projections: BTreeMap::new(),
        });
        for (cell, column) in projections {
            self.physical_columns
                .insert((cache.clone(), cell), (id, column));
        }
        self.nominal_plans.insert(cache, id);
        self.active_bindings.remove(&key);
        Ok(Some(model::Source {
            tag: "plan".into(),
            id: Some(id),
            ..Default::default()
        }))
    }
}

pub(super) fn nominal_domain(dtype: &Type) -> Result<Option<String>> {
    use super::super::identity::{BaseIdentity, BuiltinKind};
    Ok(match dtype.carrier() {
        Type::Base(base @ BaseIdentity::Declared(_)) => Some(base.key()?),
        Type::Set(node) if node.tag == "literal" => nominal_domain(&node.primitive)?,
        Type::Set(node) if node.tag == "union" => {
            let mut domain = None;
            for part in &node.parts {
                if *part == Type::builtin(BuiltinKind::Null) {
                    continue;
                }
                let Some(key) = nominal_domain(part)? else { return Ok(None); };
                if domain.as_ref().is_some_and(|domain| *domain != key) {
                    return Ok(None);
                }
                domain = Some(key);
            }
            domain
        }
        _ => None,
    })
}

pub(super) fn has_nominal(dtype: &Type) -> bool {
    use super::super::identity::BaseIdentity;
    match dtype.carrier() {
        Type::Base(BaseIdentity::Declared(_)) => true,
        Type::Set(node) => match node.tag.as_str() {
            "literal" => has_nominal(&node.primitive),
            "union" | "intersection" => node.parts.iter().any(has_nominal),
            "product" => has_nominal(&node.left) || has_nominal(&node.right),
            _ => false,
        },
        _ => false,
    }
}
