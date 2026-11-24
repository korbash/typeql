//! Canonical physical contracts. Their references use the ordinary users
//! multimaps; there is no physical dependency graph or native registry.
use super::*;
use crate::datum::Datum;
use crate::semantic_plan::{
    domains::Domain,
    values::{StaticType, Value},
    Expr, Lookup, Type,
};
use cell_operation::{Method, Operation};
use std::collections::BTreeMap;
pub(super) const BINDINGS: TableDefinition<&str, &[u8]> = TableDefinition::new("bindings");
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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
                    .stage_physical_binding(
                        &key,
                        logical,
                        Contract::Representation(Representation {
                            domain,
                            selection,
                            scope: Default::default(),
                            storage: Storage::Table {
                                database: "db".into(),
                                table: version.to_string(),
                            },
                        }),
                        NameOwner::from_module("storage"),
                        None,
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
        store
            .stage_physical_binding(
                "source",
                cell,
                binding.contract.clone(),
                NameOwner::from_module("storage"),
                None,
            )
            .unwrap();
        let before = store.stats().cells_created;
        let Contract::Representation(ref mut source) = binding.contract else {
            unreachable!()
        };
        source.storage = Storage::Table {
            database: "db".into(),
            table: "second".into(),
        };
        store
            .stage_physical_binding(
                "source",
                cell,
                binding.contract.clone(),
                NameOwner::from_module("storage"),
                None,
            )
            .unwrap();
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
        store
            .stage_physical_binding(
                "source",
                cell,
                binding.contract.clone(),
                NameOwner::from_module("storage"),
                None,
            )
            .unwrap();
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
        store
            .stage_physical_binding(
                "source",
                cell,
                binding.contract.clone(),
                NameOwner::from_module("storage"),
                None,
            )
            .unwrap();
        assert_eq!(store.stats().cells_created, before);
        assert!(
            matches!(store.physical_binding("source").unwrap().unwrap().contract, Contract::Representation(Representation{storage:Storage::Finite{rows},..}) if rows[0]["title"].as_str() == Some("changed"))
        );
        store.cell_collect_garbage().unwrap();
        assert!(store.cell_formula(&cell).unwrap().is_some());
        store
            .cell_delete_name(&CellNameKey::Project(ProjectName::Binding("source".into())))
            .unwrap();
        assert!(store.physical_binding("source").unwrap().is_none());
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
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Recovery {
    pub target: BindingCell,
    pub target_selection: BindingCell,
    pub target_view: crate::scope::FileScope,
    pub identity: String,
    pub decoded: BindingCell,
    pub decoded_selection: BindingCell,
    pub decoded_view: crate::scope::FileScope,
    pub sources: BTreeMap<String, String>,
}

impl Recovery {
    pub(crate) fn name(&self, binding: &str) -> CellNameKey {
        // Every usable recovery has all of its inputs selected. Indexing by
        // just one of them therefore finds it without duplicating declarations.
        let source = self
            .sources
            .values()
            .min()
            .expect("nonempty recovery sources");
        CellNameKey::Project(ProjectName::Recovery {
            source: source.clone(),
            binding: binding.into(),
        })
    }

    pub(crate) fn source_name(source: &str) -> CellNameKey {
        CellNameKey::Project(ProjectName::RecoverySource(source.into()))
    }
}

#[derive(Default)]
pub(crate) struct RecoveryCheck {
    pub(crate) dependencies: BTreeSet<String>,
    pub(crate) ambiguities: Vec<crate::CoreError>,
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

/// A lookup a decoder needs from another implementation.
enum DecoderLookup {
    /// `Metric:inverse(key)`: the implementation that decodes the key.
    Inverse(CellId),
    /// A declared property of a fact found by `inverse`.
    Property(CellId),
}

fn ambiguous_implementations(
    binding: &str,
    selected: Vec<InverseBinding>,
    message: String,
) -> crate::CoreError {
    crate::error::SemanticError::new(
        crate::error::SemanticErrorKind::AmbiguousPhysicalImplementation {
            binding: binding.into(),
            candidates: selected
                .into_iter()
                .map(|implementation| implementation.binding)
                .collect(),
        },
        message,
    )
    .into()
}

pub(crate) fn inverse_ambiguity(error: &crate::CoreError) -> Option<(&str, &BTreeSet<String>)> {
    use crate::error::SemanticErrorKind::AmbiguousPhysicalImplementation;
    match error {
        crate::CoreError::Semantic(error) => match &error.kind {
            AmbiguousPhysicalImplementation {
                binding,
                candidates,
            } => Some((binding, candidates)),
            _ => None,
        },
        _ => None,
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum Contract {
    Representation(Representation),
    Recovery(Recovery),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum BindingKind {
    Table,
    Catalog,
    Recovery,
}

impl Contract {
    pub(crate) fn kind(&self) -> BindingKind {
        match self {
            Self::Representation(Representation {
                storage: Storage::Table { .. },
                ..
            }) => BindingKind::Table,
            Self::Representation(Representation {
                storage: Storage::Finite { .. },
                ..
            }) => BindingKind::Catalog,
            Self::Recovery(_) => BindingKind::Recovery,
        }
    }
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

pub(crate) fn validate_direct_column_type(name: &str, dtype: &Type) -> Result<()> {
    fn has_multiple_bases<'a>(
        dtype: &'a Type,
        first: &mut Option<&'a crate::semantic_plan::identity::BaseIdentity>,
    ) -> bool {
        use crate::{semantic_plan::identity::BaseIdentity, sets::Node};
        match dtype.carrier() {
            Type::Base(base @ BaseIdentity::Declared(_)) => match first {
                Some(first) => *first != base,
                None => {
                    *first = Some(base);
                    false
                }
            },
            Type::Set(node) => match node.as_ref() {
                Node::Literal { primitive, .. } => has_multiple_bases(primitive, first),
                Node::Union { parts } => parts.iter().any(|part| has_multiple_bases(part, first)),
                _ => false,
            },
            _ => false,
        }
    }

    if has_multiple_bases(dtype, &mut None) {
        return Err(format!(
            "physical column {name} needs a discriminator for facts from multiple nominal bases"
        )
        .into());
    }
    Ok(())
}

pub(crate) fn table_column_names(columns: &[(String, CellId)]) -> Result<Vec<String>> {
    let mut selected = BTreeMap::new();
    let mut names = Vec::with_capacity(columns.len());
    for (name, _) in columns {
        let physical = name.to_uppercase();
        if let Some(previous) = selected.insert(physical.clone(), name) {
            return Err(format!(
                "metrics {previous} and {name} map to the same physical column {physical}"
            )
            .into());
        }
        names.push(physical);
    }
    Ok(names)
}

impl Store {
    pub(crate) fn recovery_recipe(&self, cell: &CellId) -> Result<Recovery> {
        let Some(CellFormula {
            operation: Operation::ImplementationRecovery { recovery, .. },
            ..
        }) = self.cell_formula(cell)?
        else {
            return Err(crate::CoreError::Internal(
                "missing recovery declaration".into(),
            ));
        };
        Ok(*recovery)
    }

    pub(crate) fn physical_is_published(&self, binding: &str) -> Result<bool> {
        let key = CellNameKey::Project(ProjectName::Binding(binding.into()));
        let Some(candidate) = self.cell_get_name(&key)? else {
            return Ok(false);
        };
        Ok(
            !self.cell_declaration_retiring(candidate.metadata.owner(), &key)
                && !matches!(
                    self.cell_result_required(&candidate.cell)?.value,
                    Value::Error(_)
                ),
        )
    }

    pub(crate) fn checked_physical_binding(
        &self,
        binding: &str,
    ) -> Result<Option<PhysicalBinding>> {
        let key = CellNameKey::Project(ProjectName::Binding(binding.into()));
        let Some(candidate) = self.cell_get_name(&key)? else {
            return Ok(None);
        };
        if let Value::Error(cause) = self.cell_result_required(&candidate.cell)?.value {
            return Err(cause.into());
        }
        self.physical_binding(binding)
    }

    pub(crate) fn physical_binding(&self, key: &str) -> Result<Option<PhysicalBinding>> {
        if let Some(binding) = self.draft_physical_binding(key) {
            return Ok(binding);
        }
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
    pub(crate) fn published_bindings(
        &self,
        kind: BindingKind,
    ) -> Result<Vec<(String, PhysicalBinding)>> {
        self.published_binding_keys(kind)?
            .into_iter()
            .map(|key| {
                let binding = self
                    .physical_binding(&key)?
                    .ok_or("published binding has no physical contract")?;
                Ok((key, binding))
            })
            .collect()
    }

    /// Every current binding of one kind, including those whose root failed,
    /// with that cause.
    pub(crate) fn bindings_with_causes(
        &self,
        kind: BindingKind,
    ) -> Result<Vec<(String, PhysicalBinding, Option<crate::CoreError>)>> {
        self.binding_keys_with_causes(kind)?
            .into_iter()
            .map(|(key, cause)| {
                let binding = self
                    .physical_binding(&key)?
                    .ok_or("published binding has no physical contract")?;
                Ok((key, binding, cause))
            })
            .collect()
    }

    #[cfg(test)]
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
    pub(in crate::storage) fn physical_put(
        &self,
        key: &str,
        value: &PhysicalBinding,
    ) -> Result<()> {
        let bytes = encode(value)?;
        self.write(|tx| {
            let mut table = tx
                .open_table(BINDINGS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            if table
                .get(key)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .is_some_and(|old| old.value() == bytes)
            {
                return Ok(());
            }
            table
                .insert(key, bytes.as_slice())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            self.changed.set(true);
            Ok(())
        })
    }
    pub(in crate::storage) fn physical_remove(&self, key: &str) -> Result<()> {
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
        self.physical_inverse_among(binding, scope, function, |key| {
            self.physical_is_declared(key)
        })
    }

    /// A current binding, valid or not. An invalid implementation remains a
    /// candidate and reports its own cause when it is selected.
    pub(crate) fn physical_is_declared(&self, binding: &str) -> Result<bool> {
        let key = CellNameKey::Project(ProjectName::Binding(binding.into()));
        Ok(self.cell_get_name(&key)?.is_some_and(|candidate| {
            !self.cell_declaration_retiring(candidate.metadata.owner(), &key)
        }))
    }

    /// A selected source must still be declared; an invalid one reports its cause.
    fn physical_require_source(&self, binding: &str) -> Result<()> {
        let key = CellNameKey::Project(ProjectName::Binding(binding.into()));
        let Some(candidate) = self
            .cell_get_name(&key)?
            .filter(|candidate| !self.cell_declaration_retiring(candidate.metadata.owner(), &key))
        else {
            return Err("selected physical source no longer exists".into());
        };
        if let Value::Error(cause) = self.cell_result_required(&candidate.cell)?.value {
            return Err(cause.into());
        }
        Ok(())
    }

    fn physical_inverse_among(
        &self,
        binding: &str,
        scope: &Recovery,
        function: &CellId,
        available: impl Fn(&str) -> Result<bool>,
    ) -> Result<InverseBinding> {
        let mut selected =
            self.physical_implementations(binding, scope, function, true, available)?;
        match selected.len() {
            0 => Err("inverse lookup needs an explicitly selected physical implementation".into()),
            1 => self.physical_valid_implementation(selected.pop().expect("one implementation")),
            _ => Err(ambiguous_implementations(
                binding,
                selected,
                "ambiguous physical implementations for inverse lookup".into(),
            )),
        }
    }

    /// The implementation of a declared property read on a fact found by
    /// `inverse` in a decoder: exactly one decoder among the selected sources.
    fn physical_property_among(
        &self,
        binding: &str,
        scope: &Recovery,
        function: &CellId,
        available: impl Fn(&str) -> Result<bool>,
    ) -> Result<InverseBinding> {
        let name = match self
            .cell_formula(function)?
            .map(|formula| formula.operation)
        {
            Some(Operation::SourceField { key, .. }) => key.name,
            _ => {
                return Err(crate::CoreError::Internal(
                    "property read is not a declared property".into(),
                ))
            }
        };
        let mut selected =
            self.physical_implementations(binding, scope, function, false, available)?;
        match selected.len() {
            0 => Err(format!(
                "property {name} of an inverse fact needs an explicitly selected physical implementation"
            )
            .into()),
            1 => self.physical_valid_implementation(selected.pop().expect("one implementation")),
            _ => Err(ambiguous_implementations(
                binding,
                selected,
                format!("ambiguous physical implementations for property {name} of an inverse fact"),
            )),
        }
    }

    fn physical_valid_implementation(&self, selected: InverseBinding) -> Result<InverseBinding> {
        let key = CellNameKey::Project(ProjectName::Binding(selected.binding.clone()));
        if let Some(candidate) = self.cell_get_name(&key)? {
            if let Value::Error(cause) = self.cell_result_required(&candidate.cell)?.value {
                return Err(cause.into());
            }
        }
        Ok(selected)
    }

    /// Recoveries that decode `function` for its exact domain from sources
    /// selected by `scope`.
    fn physical_implementations(
        &self,
        binding: &str,
        scope: &Recovery,
        function: &CellId,
        invertible: bool,
        available: impl Fn(&str) -> Result<bool>,
    ) -> Result<Vec<InverseBinding>> {
        let mut fetch = |id: &CellId| {
            Ok((
                self.cell_formula(id)?
                    .ok_or("missing inverse key formula")?,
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
            if invertible && (!plan.unique || plan.properties.nullable) {
                return Err("inverse lookup requires a nonnull invertible key".into());
            }
            match (formula.operation, plan.expression) {
                (Operation::NamedValue { .. }, Expr::Input(input))
                | (
                    Operation::Member(_),
                    Expr::Apply {
                        function: input, ..
                    },
                ) => metric = input,
                _ => break,
            }
        }

        let sources = scope.sources.values().collect::<BTreeSet<_>>();
        let mut candidates = vec![(binding.into(), scope.clone())];
        for source in sources {
            for (name, entry) in self.recovery_names(source)? {
                let CellNameKey::Project(ProjectName::Recovery {
                    binding: candidate, ..
                }) = &name
                else {
                    continue;
                };
                if candidate != binding
                    && !self.cell_declaration_retiring(entry.metadata.owner(), &name)
                    && available(candidate)?
                {
                    candidates.push((candidate.clone(), self.recovery_recipe(&entry.cell)?));
                }
            }
        }
        let mut selected = Vec::new();
        for (key, recovery) in candidates {
            if !recovery
                .sources
                .values()
                .all(|read| scope.sources.values().any(|selected| selected == read))
            {
                continue;
            }
            let Some(candidate) = self.cell_dimension_domain(&recovery.target.cell(self)?)? else {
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
                selected.push(InverseBinding {
                    binding: key.to_owned(),
                    recovery: recovery.clone(),
                    metric: field(key_field)?,
                    identity: field(identity)?,
                });
            }
        }
        Ok(selected)
    }

    fn physical_decoder_lookups(
        &self,
        scope: &Recovery,
        mut pending: Vec<CellId>,
    ) -> Result<Vec<DecoderLookup>> {
        let mut seen = BTreeSet::new();
        let mut lookups = Vec::new();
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
                    lookups.push(DecoderLookup::Inverse(function));
                    pending.push(receiver);
                }
                Operation::Member(_) if self.inverse_fact_property(&formula)?.is_some() => {
                    let (receiver, function) = self
                        .inverse_fact_property(&formula)?
                        .expect("checked property read");
                    // The property comes from its own implementation; the
                    // inverse that found the fact is validated as usual.
                    lookups.push(DecoderLookup::Property(function));
                    pending.push(receiver);
                }
                Operation::Dimension { .. } | Operation::Set(_) | Operation::Scope(_) => {}
                _ => pending.extend(formula.inputs.into_iter().filter_map(|input| match input {
                    CellInput::Cell(cell) => Some(cell),
                    CellInput::Name(_) => None,
                })),
            }
        }
        Ok(lookups)
    }

    /// `fact.property` where the fact is the result of `inverse` and the
    /// selected metric is a declared property: (receiver, property).
    fn inverse_fact_property(&self, formula: &CellFormula) -> Result<Option<(CellId, CellId)>> {
        let (Some(CellInput::Cell(receiver)), Some(CellInput::Cell(function))) =
            (formula.inputs.first(), formula.inputs.get(1))
        else {
            return Ok(None);
        };
        let is = |cell: &CellId, test: fn(&Operation) -> bool| -> Result<bool> {
            Ok(self
                .cell_formula(cell)?
                .is_some_and(|formula| test(&formula.operation)))
        };
        Ok((is(function, |operation| {
            matches!(operation, Operation::SourceField { .. })
        })? && is(receiver, |operation| {
            matches!(
                operation,
                Operation::Call {
                    method: Method::Inverse,
                    ..
                }
            )
        })?)
        .then_some((*receiver, *function)))
    }

    fn physical_validate_lookups(
        &self,
        binding: &str,
        scope: &Recovery,
        lookups: Vec<DecoderLookup>,
        available: &impl Fn(&str) -> Result<bool>,
        active: &mut BTreeSet<(String, CellId)>,
        validated: &mut BTreeSet<(String, CellId)>,
    ) -> Result<RecoveryCheck> {
        let mut check = RecoveryCheck::default();
        // A property read needs the fact first: report a missing or invalid
        // inverse before the property read on its result.
        let (inverses, properties): (Vec<_>, Vec<_>) = lookups
            .into_iter()
            .partition(|lookup| matches!(lookup, DecoderLookup::Inverse(_)));
        for lookup in inverses.into_iter().chain(properties) {
            let selected = match lookup {
                DecoderLookup::Inverse(function) => {
                    self.physical_inverse_among(binding, scope, &function, available)
                }
                DecoderLookup::Property(function) => {
                    self.physical_property_among(binding, scope, &function, available)
                }
            };
            let selected = match selected {
                Err(error) if inverse_ambiguity(&error).is_some() => {
                    check.ambiguities.push(error);
                    continue;
                }
                result => result?,
            };
            if selected.binding != binding {
                check.dependencies.insert(selected.binding.clone());
            }
            let request = (selected.binding.clone(), selected.metric.decoded);
            if validated.contains(&request) {
                continue;
            }
            if !active.insert(request.clone()) {
                return Err("cycle in physical implementation without a terminal read".into());
            }
            let lookups = self.physical_decoder_lookups(
                &selected.recovery,
                vec![
                    selected.recovery.decoded.cell(self)?,
                    selected.metric.decoded,
                    selected.identity.decoded,
                ],
            )?;
            let result = self.physical_validate_lookups(
                &selected.binding,
                &selected.recovery,
                lookups,
                available,
                active,
                validated,
            );
            active.remove(&request);
            let nested = result?;
            if nested.ambiguities.is_empty() {
                validated.insert(request);
            }
            check.ambiguities.extend(nested.ambiguities);
        }
        Ok(check)
    }

    fn recovery_decoder_cells(&self, recovery: &Recovery) -> Result<Vec<CellId>> {
        Ok(vec![
            recovery.decoded.cell(self)?,
            recovery.decoded_selection.cell(self)?,
        ])
    }

    pub(crate) fn physical_validate_decoder_inputs(&self, recovery: &Recovery) -> Result<()> {
        for source in recovery.sources.values() {
            self.physical_require_source(source)?;
        }
        self.physical_decoder_lookups(recovery, self.recovery_decoder_cells(recovery)?)?;
        Ok(())
    }

    pub(crate) fn physical_validate_decoder(
        &self,
        binding: &str,
        recovery: &Recovery,
        available: impl Fn(&str) -> Result<bool>,
    ) -> Result<RecoveryCheck> {
        let functions =
            self.physical_decoder_lookups(recovery, self.recovery_decoder_cells(recovery)?)?;
        self.physical_validate_lookups(
            binding,
            recovery,
            functions,
            &available,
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
