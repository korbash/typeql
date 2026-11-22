//! Canonical physical contracts. Their references use the ordinary users
//! multimaps; there is no physical dependency graph or native registry.
use super::*;
use crate::datum::Datum;
use crate::semantic_plan::{
    domains::Domain,
    values::{StaticType, Value},
    Expr, Lookup,
};
use cell_operation::{Method, Operation};
use std::collections::BTreeMap;
pub(super) const BINDINGS: TableDefinition<&str, &[u8]> = TableDefinition::new("bindings");
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct BindingCell(pub CellNameKey);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic_plan::{
        identity::{BaseIdentity, BuiltinKind},
        values::{Completed, SetPlan},
        Type,
    };
    #[test]
    fn module_replacement_and_removal_release_owned_implementation_inputs() {
        let store = Store::memory().unwrap();
        let dtype = Type::Base(BaseIdentity::Builtin(BuiltinKind::Number));
        let completed = Completed::new(
            Value::Set {
                plan: SetPlan::Static(dtype.clone()),
                source: None,
            },
            StaticType::Set(dtype),
        )
        .unwrap();
        let logical = store
            .cell_put(&CellFormula {
                operation: crate::storage::cell_operation::Operation::fixture(
                    "logical-fixture".into(),
                    crate::storage::cell_operation::Datum::Null,
                ),
                inputs: vec![],
            })
            .unwrap();
        store.cell_complete(&logical, &completed).unwrap();
        store
            .cell_bind(
                "schema",
                "Item",
                &CellName {
                    source: None,
                    cell: logical.clone(),
                    metadata: NameMetadata::fixture("schema", None, None),
                },
            )
            .unwrap();
        store
            .save_module(&crate::storage::modules::ModuleRecord {
                name: "storage".into(),
                path: "/storage.lua".into(),
                code: "test".into(),
                requires: vec![],
                conservative: vec![],
                exports: vec![],
                ..Default::default()
            })
            .unwrap();
        let mut previous: Option<(String, CellId)> = None;
        for version in 0..3 {
            store.saved_names_begin("storage").unwrap();
            store.saved_name_scope("storage", false, true).unwrap();
            let current = if version < 2 {
                let key = format!("source-{version}");
                let implementation = store
                    .cell_put(&CellFormula {
                        operation: crate::storage::cell_operation::Operation::ImplementationRead(
                            key.clone(),
                        ),
                        inputs: vec![CellInput::Cell(logical.clone())],
                    })
                    .unwrap();
                store.cell_complete(&implementation, &completed).unwrap();
                let domain = store
                    .physical_input(
                        &key,
                        "domain",
                        logical.clone(),
                        NameOwner::from_module("storage"),
                    )
                    .unwrap();
                let selection = store
                    .physical_input(
                        &key,
                        "selection",
                        implementation.clone(),
                        NameOwner::from_module("storage"),
                    )
                    .unwrap();
                store
                    .physical_put(
                        &key,
                        &PhysicalBinding {
                            owner: "storage".into(),
                            factory: false,
                            contract: Contract::Representation(Representation {
                                domain,
                                selection,
                                scope: Default::default(),
                                storage: Storage::Table {
                                    database: "db".into(),
                                    table: version.to_string(),
                                },
                            }),
                        },
                    )
                    .unwrap();
                store
                    .cell_put_name(
                        &CellNameKey::Project(ProjectName::Binding(key.clone())),
                        &CellName {
                            source: None,
                            cell: logical.clone(),
                            metadata: crate::storage::NameMetadata::fixture("storage", None, None),
                        },
                    )
                    .unwrap();
                Some((key, implementation))
            } else {
                None
            };
            store.saved_name_scope_finish("storage", false).unwrap();
            store.cell_names_finish().unwrap();
            store.saved_names_end();
            store.cell_collect_garbage().unwrap();
            if let Some((key, cell)) = previous {
                assert!(store.physical_binding(&key).unwrap().is_none());
                assert!(store.cell_formula(&cell).unwrap().is_none());
            }
            if let Some((key, cell)) = &current {
                assert!(store.physical_binding(key).unwrap().is_some());
                assert!(store.cell_formula(cell).unwrap().is_some());
            }
            assert!(store.cell_formula(&logical).unwrap().is_some());
            previous = current;
        }
        assert!(store.physical_bindings().unwrap().is_empty());
    }
    #[test]
    fn changing_physical_storage_creates_zero_logical_cells_and_ordinary_names_own_gc() {
        let store = Store::memory().unwrap();
        let formula = CellFormula {
            operation: crate::storage::cell_operation::Operation::fixture(
                "binding-fixture".into(),
                crate::storage::cell_operation::Datum::String("same logical dimension".into()),
            ),
            inputs: vec![],
        };
        let cell = store.cell_put(&formula).unwrap();
        let dtype = Type::Base(BaseIdentity::Builtin(BuiltinKind::Number));
        store
            .cell_complete(
                &cell,
                &Completed::new(
                    Value::Set {
                        plan: SetPlan::Static(dtype.clone()),
                        source: None,
                    },
                    StaticType::Set(dtype),
                )
                .unwrap(),
            )
            .unwrap();
        let domain = store
            .physical_input(
                "source",
                "domain",
                cell.clone(),
                NameOwner::from_module("storage"),
            )
            .unwrap();
        let selection = store
            .physical_input(
                "source",
                "selection",
                cell.clone(),
                NameOwner::from_module("storage"),
            )
            .unwrap();
        let mut binding = PhysicalBinding {
            owner: "storage".into(),
            factory: false,
            contract: Contract::Representation(Representation {
                domain: domain.clone(),
                selection: selection.clone(),
                scope: Default::default(),
                storage: Storage::Table {
                    database: "db".into(),
                    table: "first".into(),
                },
            }),
        };
        store.physical_put("source", &binding).unwrap();
        let before = store.stats().cells_created;
        let Contract::Representation(ref mut source) = binding.contract else {
            unreachable!()
        };
        source.storage = Storage::Table {
            database: "db".into(),
            table: "second".into(),
        };
        store.physical_put("source", &binding).unwrap();
        assert_eq!(store.stats().cells_created, before);
        let loaded = store.physical_binding("source").unwrap().unwrap();
        assert!(
            matches!(loaded.contract,Contract::Representation(Representation{storage:Storage::Table{table,..},..}) if table=="second")
        );
        let Contract::Representation(ref mut source) = binding.contract else {
            unreachable!()
        };
        source.storage = Storage::Finite {
            rows: vec![BTreeMap::from([
                ("id".into(), Datum::Integer(0)),
                ("title".into(), Datum::String("".into())),
                ("enabled".into(), Datum::Boolean(false)),
            ])],
        };
        store.physical_put("source", &binding).unwrap();
        let Contract::Representation(ref mut source) = binding.contract else {
            unreachable!()
        };
        source.storage = Storage::Finite {
            rows: vec![BTreeMap::from([
                ("id".into(), Datum::Integer(1)),
                ("title".into(), Datum::String("changed".into())),
                ("enabled".into(), Datum::Null),
            ])],
        };
        store.physical_put("source", &binding).unwrap();
        assert_eq!(store.stats().cells_created, before);
        assert!(
            matches!(store.physical_binding("source").unwrap().unwrap().contract, Contract::Representation(Representation{storage:Storage::Finite{rows},..}) if rows[0]["title"].as_str() == Some("changed"))
        );
        store.cell_collect_garbage().unwrap();
        assert!(store.cell_formula(&cell).unwrap().is_some());
        store.physical_remove("source").unwrap();
        for input in [domain, selection] {
            store.cell_delete_name(&input.0).unwrap();
        }
        store.cell_collect_garbage().unwrap();
        assert!(store.cell_formula(&cell).unwrap().is_none());
    }
}
impl BindingCell {
    pub(crate) fn named(key: &str, slot: &str) -> Self {
        Self(CellNameKey::Project(ProjectName::BindingInput {
            binding: key.into(),
            slot: slot.into(),
        }))
    }
    pub(crate) fn cell(&self, store: &Store) -> Result<CellId> {
        Ok(store
            .cell_get_name(&self.0)?
            .ok_or("physical input name is no longer published")?
            .cell)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum Storage {
    Table { database: String, table: String },
    Finite { rows: Vec<BTreeMap<String, Datum>> },
}
impl Storage {
    pub(crate) fn table(&self) -> Option<(&str, &str)> {
        match self {
            Self::Table { database, table } => Some((database, table)),
            Self::Finite { .. } => None,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Representation {
    pub domain: BindingCell,
    pub selection: BindingCell,
    pub scope: crate::scope::FileScope,
    pub storage: Storage,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Recovery {
    pub target: BindingCell,
    pub target_selection: BindingCell,
    pub target_view: crate::scope::FileScope,
    pub identity: String,
    pub decoded: BindingCell,
    pub decoded_selection: BindingCell,
    pub decoded_view: crate::scope::FileScope,
    pub sources: BTreeMap<String, String>,
    /// These are asserted by `from`, not queries against the database.
    pub constraints: DeclaredConstraints,
}

pub(crate) struct InverseBinding {
    pub binding: String,
    pub recovery: Recovery,
    pub metric: InverseField,
    pub identity: InverseField,
}

pub(crate) struct InverseField {
    pub declared: CellId,
    pub decoded: CellId,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct DeclaredConstraints {
    pub complete: bool,
    pub unique: bool,
    pub nonnull: bool,
    pub identity_image: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum Contract {
    Representation(Representation),
    Recovery(Recovery),
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct PhysicalBinding {
    pub owner: String,
    pub factory: bool,
    pub contract: Contract,
}
pub(crate) fn columns(store: &Store, selection: &CellId) -> Result<Vec<(String, CellId)>> {
    match store.cell_result_required(selection)?.value {
        Value::Composition { members, .. } => {
            let mut names = BTreeSet::new();
            for (name, _) in &members {
                if !names.insert(name) {
                    return Err(format!("ambiguous metric {name} in physical contract").into());
                }
            }
            Ok(members)
        }
        Value::Error(cause) => Err(cause.into()),
        _ => Err("physical contract has no selected metric view".into()),
    }
}

impl Store {
    pub(crate) fn physical_binding(&self, key: &str) -> Result<Option<PhysicalBinding>> {
        read!(self, tx, {
            let table = tx
                .open_table(BINDINGS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            table
                .get(key)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|v| decode(v.value()))
                .transpose()
        })
    }
    pub(crate) fn physical_bindings(&self) -> Result<Vec<(String, PhysicalBinding)>> {
        read!(self, tx, {
            tx.open_table(BINDINGS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .iter()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|row| {
                    let (k, v) = row.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    Ok((k.value().into(), decode(v.value())?))
                })
                .collect()
        })
    }
    pub(crate) fn physical_input(
        &self,
        key: &str,
        slot: &str,
        cell: CellId,
        origin: NameOwner,
    ) -> Result<BindingCell> {
        let name = BindingCell::named(key, slot);
        self.cell_put_name(
            &name.0,
            &CellName {
                source: None,
                cell,
                metadata: NameMetadata::new(origin, NameProvenance::ImplementationInput),
            },
        )?;
        Ok(name)
    }
    pub(crate) fn physical_put(&self, key: &str, value: &PhysicalBinding) -> Result<()> {
        let bytes = encode(value)?;
        self.write(|tx| {
            tx.open_table(BINDINGS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert(key, bytes.as_slice())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            self.changed.set(true);
            Ok(())
        })
    }
    pub(crate) fn physical_remove(&self, key: &str) -> Result<()> {
        self.write(|tx| {
            tx.open_table(BINDINGS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .remove(key)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            self.changed.set(true);
            Ok(())
        })
    }
    pub(crate) fn physical_inverse(
        &self,
        binding: &str,
        scope: &Recovery,
        function: &CellId,
    ) -> Result<InverseBinding> {
        self.physical_inverse_among(binding, scope, function, &BTreeMap::new())
    }

    fn physical_inverse_among(
        &self,
        binding: &str,
        scope: &Recovery,
        function: &CellId,
        staged: &BTreeMap<String, Recovery>,
    ) -> Result<InverseBinding> {
        let mut fetch = |id: &CellId| {
            Ok((
                self.cell_formula(id)?.ok_or("missing inverse key formula")?,
                self.cell_result_required(id)?,
            ))
        };
        let (formula, value) = fetch(function)?;
        let domain = Domain::metric(&formula, &value, &mut fetch)?
            .ok_or("inverse lookup requires a metric domain")?;
        let mut metric = *function;
        // Unwrap the selected member or a saved alias. The exact domain above
        // still belongs to the receiver of the inverse, including any subset.
        loop {
            let (formula, value) = fetch(&metric)?;
            let Value::Metric(plan) = value.value else {
                return Err("inverse lookup requires a metric".into());
            };
            if !plan.unique || plan.properties.nullable {
                return Err("inverse lookup requires a nonnull invertible key".into());
            }
            match (formula.operation, plan.expression) {
                (Operation::NamedValue { .. }, Expr::Input(input))
                | (Operation::Member(_), Expr::Apply { function: input, .. }) => metric = input,
                _ => break,
            }
        }

        let mut selected = None;
        let published = self
            .physical_bindings()?
            .into_iter()
            .filter_map(|(key, candidate)| {
                if key == binding
                    || staged.contains_key(&key)
                    || self.cell_declaration_retiring(
                        &candidate.owner,
                        &CellNameKey::Project(ProjectName::Binding(key.clone())),
                    )
                {
                    return None;
                }
                match candidate.contract {
                    Contract::Recovery(recovery) => Some((key, recovery)),
                    Contract::Representation(_) => None,
                }
            })
            .collect::<Vec<_>>();
        let prepared = staged
            .iter()
            .filter(|(key, _)| key.as_str() != binding)
            .map(|(key, recovery)| (key.as_str(), recovery));
        let published = published.iter().map(|(key, recovery)| (key.as_str(), recovery));
        for (key, recovery) in std::iter::once((binding, scope)).chain(prepared).chain(published) {
            if !recovery
                .sources
                .values()
                .all(|read| scope.sources.values().any(|selected| selected == read))
            {
                continue;
            }
            let Some(candidate) = self.cell_dimension_domain(&recovery.target.cell(self)?)?
            else {
                continue;
            };
            if !domain.equivalent(&candidate)? {
                continue;
            }
            let target = columns(self, &recovery.target_selection.cell(self)?)?;
            if !target.iter().any(|(_, cell)| cell == &metric) {
                continue;
            }
            let decoded = columns(self, &recovery.decoded_selection.cell(self)?)?
                .into_iter()
                .collect::<BTreeMap<_, _>>();
            let field = |(name, declared): &(String, CellId)| -> Result<InverseField> {
                Ok(InverseField {
                    declared: *declared,
                    decoded: *decoded
                        .get(name)
                        .ok_or("decoder lost its selected inverse field")?,
                })
            };
            let identity = target
                .iter()
                .find(|(name, _)| name == &recovery.identity)
                .ok_or("decoder lost its selected inverse identity")?;
            for key_field in target.iter().filter(|(_, cell)| cell == &metric) {
                if selected.is_some() {
                    return Err("ambiguous physical implementations for inverse lookup".into());
                }
                selected = Some(InverseBinding {
                    binding: key.to_owned(),
                    recovery: recovery.clone(),
                    metric: field(key_field)?,
                    identity: field(identity)?,
                });
            }
        }
        selected
            .ok_or_else(|| "inverse lookup needs an explicitly selected physical implementation".into())
    }

    fn physical_validate_reads(
        &self,
        binding: &str,
        scope: &Recovery,
        staged: &BTreeMap<String, Recovery>,
        mut pending: Vec<CellId>,
        active_lookups: &mut BTreeSet<(String, CellId)>,
        validated_lookups: &mut BTreeSet<(String, CellId)>,
    ) -> Result<()> {
        let mut seen = BTreeSet::new();
        while let Some(cell) = pending.pop() {
            if !seen.insert(cell) {
                continue;
            }
            let formula = self.cell_formula(&cell)?.ok_or("missing decoder formula")?;
            match formula.operation {
                Operation::ImplementationRead(key) => {
                    if !scope.sources.values().any(|source| source == &key) {
                        return Err("decoder reads an unselected physical source".into());
                    }
                }
                Operation::ImplementationColumn(_) => {
                    if let Some(CellInput::Cell(read)) = formula.inputs.first() {
                        pending.push(*read);
                    }
                }
                Operation::SourceField { .. } => {
                    return Err("decoder needs an explicitly selected physical read; logical properties are not physical inputs".into());
                }
                Operation::Call {
                    method: Method::Inverse,
                    ..
                } => {
                    let Value::Metric(plan) = self.cell_result_required(&cell)?.value else {
                        continue;
                    };
                    let Expr::Lookup {
                        function,
                        receiver,
                        lookup: Lookup::Inverse,
                    } = plan.expression
                    else {
                        continue;
                    };
                    let selected = self.physical_inverse_among(binding, scope, &function, staged)?;
                    let request = (selected.binding.clone(), selected.metric.decoded);
                    if !validated_lookups.contains(&request) {
                        if !active_lookups.insert(request.clone()) {
                            return Err("cycle in physical implementation without a terminal read".into());
                        }
                        self.physical_validate_reads(
                            &selected.binding,
                            &selected.recovery,
                            staged,
                            vec![
                                selected.recovery.decoded.cell(self)?,
                                selected.metric.decoded,
                                selected.identity.decoded,
                            ],
                            active_lookups,
                            validated_lookups,
                        )?;
                        active_lookups.remove(&request);
                        validated_lookups.insert(request);
                    }
                    pending.push(receiver);
                }
                Operation::Dimension { .. } | Operation::Set(_) | Operation::Scope(_) => {}
                _ => pending.extend(formula.inputs.into_iter().filter_map(|input| match input {
                        CellInput::Cell(cell) => Some(cell),
                        CellInput::Name(_) => None,
                })),
            }
        }
        Ok(())
    }

    pub(crate) fn physical_validate(&self, binding: &str, recovery: &Recovery) -> Result<()> {
        self.physical_validate_decoder(binding, recovery, &BTreeMap::new())?;
        self.physical_validate_columns(recovery)
    }

    pub(crate) fn physical_validate_decoder(
        &self,
        binding: &str,
        recovery: &Recovery,
        staged: &BTreeMap<String, Recovery>,
    ) -> Result<()> {
        self.physical_validate_reads(
            binding,
            recovery,
            staged,
            vec![recovery.decoded.cell(self)?, recovery.decoded_selection.cell(self)?],
            &mut BTreeSet::new(),
            &mut BTreeSet::new(),
        )
    }

    pub(crate) fn physical_validate_columns(&self, recovery: &Recovery) -> Result<()> {
        let target = columns(self, &recovery.target_selection.cell(self)?)?;
        let decoded = columns(self, &recovery.decoded_selection.cell(self)?)?
            .into_iter()
            .collect::<BTreeMap<_, _>>();
        let identity = target
            .iter()
            .find(|(name, _)| name == &recovery.identity)
            .ok_or("selected inverse identity metric is absent from target view")?;
        if !matches!(self.cell_result_required(&identity.1)?.value,Value::Metric(plan) if plan.unique && !plan.properties.nullable)
        {
            return Err(
                "identity must explicitly select a declared invertible nonnull metric".into(),
            );
        }
        for (name, cell) in target {
            let source = decoded
                .get(&name)
                .ok_or_else(|| format!("decoder is missing target metric {name}"))?;
            let (StaticType::Metric(target), StaticType::Metric(actual)) = (
                self.cell_result_required(&cell)?.r#type,
                self.cell_result_required(source)?.r#type,
            ) else {
                return Err("binding columns must be metrics".into());
            };
            if !actual.result.subtype(&target.result)? {
                return Err(format!(
                    "decoder metric {name} has incompatible type or nullable result"
                )
                .into());
            }
        }
        Ok(())
    }
}
