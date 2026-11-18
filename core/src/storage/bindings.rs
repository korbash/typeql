//! Canonical physical contracts. Their references use the ordinary users
//! multimaps; there is no physical dependency graph or native registry.
use super::*;
use crate::semantic_plan::values::{StaticType, Value};
use std::collections::BTreeMap;
pub(super) const BINDINGS: TableDefinition<&str, &[u8]> = TableDefinition::new("bindings");
pub(crate) const BINDING_NAMES: &str = "@project/bindings";
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct BindingCell(#[serde(with = "name_key")] pub CellNameKey);
mod name_key {
    use super::*;
    pub fn serialize<S: serde::Serializer>(
        key: &CellNameKey,
        s: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        (&key.namespace, &key.name, &key.domain).serialize(s)
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        d: D,
    ) -> std::result::Result<CellNameKey, D::Error> {
        let (namespace, name, domain) = <(String, String, Option<String>)>::deserialize(d)?;
        Ok(CellNameKey {
            namespace,
            name,
            domain,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic_plan::{
        identity::{BaseIdentity, BuiltinKind},
        values::{Completed, SetPlan},
        Type,
    };
    use serde_json::json;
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
                operation: "logical-fixture".into(),
                inputs: vec![],
                literals: json!(null),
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
                    metadata: json!({"declared_by":"schema"}),
                },
            )
            .unwrap();
        let module = store
            .selected_id(Role::Definition, "module:storage")
            .unwrap();
        store
            .save(
                Role::Definition,
                &module,
                &crate::storage::facade::Definition::Module {
                    name: "storage".into(),
                    path: "/storage.lua".into(),
                    code: "test".into(),
                    barrier_reads: vec![],
                    requires: vec![],
                    value: None,
                    conservative: vec![],
                    exports: vec![],
                    display_dimension: None,
                    display_view: None,
                },
            )
            .unwrap();
        let mut previous: Option<(String, CellId)> = None;
        for version in 0..3 {
            store.saved_names_begin("storage").unwrap();
            store.saved_name_scope("storage", false, true).unwrap();
            let current = if version < 2 {
                let key = format!("source-{version}");
                let implementation = store
                    .cell_put(&CellFormula {
                        operation: "implementation-read".into(),
                        inputs: vec![CellInput::Cell(logical.clone())],
                        literals: json!({"binding":key}),
                    })
                    .unwrap();
                store.cell_complete(&implementation, &completed).unwrap();
                let domain = store
                    .physical_input(&key, "domain", logical.clone())
                    .unwrap();
                let selection = store
                    .physical_input(&key, "selection", implementation.clone())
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
                    .cell_bind(
                        BINDING_NAMES,
                        &key,
                        &CellName {
                            source: None,
                            cell: logical.clone(),
                            metadata: json!({}),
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
            operation: "binding-fixture".into(),
            inputs: vec![],
            literals: json!("same logical dimension"),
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
            .physical_input("source", "domain", cell.clone())
            .unwrap();
        let selection = store
            .physical_input("source", "selection", cell.clone())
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
        let before = store.stats()["cells_created"].clone();
        let Contract::Representation(ref mut source) = binding.contract else {
            unreachable!()
        };
        source.storage = Storage::Table {
            database: "db".into(),
            table: "second".into(),
        };
        store.physical_put("source", &binding).unwrap();
        assert_eq!(store.stats()["cells_created"], before);
        let loaded = store.physical_binding("source").unwrap().unwrap();
        assert!(
            matches!(loaded.contract,Contract::Representation(Representation{storage:Storage::Table{table,..},..}) if table=="second")
        );
        let Contract::Representation(ref mut source) = binding.contract else { unreachable!() };
        source.storage = Storage::Finite { rows: vec![BTreeMap::from([("id".into(), PhysicalLiteral::Integer(0)), ("title".into(), PhysicalLiteral::String("".into())), ("enabled".into(), PhysicalLiteral::Bool(false))])] };
        store.physical_put("source", &binding).unwrap();
        let Contract::Representation(ref mut source) = binding.contract else { unreachable!() };
        source.storage = Storage::Finite { rows: vec![BTreeMap::from([("id".into(), PhysicalLiteral::Integer(1)), ("title".into(), PhysicalLiteral::String("changed".into())), ("enabled".into(), PhysicalLiteral::Null)])] };
        store.physical_put("source", &binding).unwrap();
        assert_eq!(store.stats()["cells_created"], before);
        assert!(matches!(store.physical_binding("source").unwrap().unwrap().contract, Contract::Representation(Representation{storage:Storage::Finite{rows},..}) if rows[0]["title"].json()=="changed"));
        store.cell_collect_garbage().unwrap();
        assert!(store.cell_formula(&cell).unwrap().is_some());
        store.physical_remove("source").unwrap();
        for input in [domain, selection] {
            store
                .cell_unbind(&input.0.namespace, &input.0.storage_name())
                .unwrap();
        }
        store.cell_collect_garbage().unwrap();
        assert!(store.cell_formula(&cell).unwrap().is_none());
    }
}
impl BindingCell {
    pub(crate) fn named(key: &str, slot: &str) -> Self {
        Self(CellNameKey {
            domain: None,
            namespace: format!("@project/binding-inputs/{key}"),
            name: slot.into(),
        })
    }
    pub(crate) fn cell(&self, store: &Store) -> Result<CellId> {
        Ok(store
            .cell_name(&self.0.namespace, &self.0.storage_name())?
            .ok_or("physical input name is no longer published")?
            .cell)
    }
}
/// Inline source data has a closed scalar representation, separate from cells.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum PhysicalLiteral {
    Null, Bool(bool), Integer(i64), Unsigned(u64), Number(f64), String(String),
}
impl PhysicalLiteral {
    pub(crate) fn from_json(value: &serde_json::Value) -> Result<Self> {
        Ok(match value {
            serde_json::Value::Null => Self::Null,
            serde_json::Value::Bool(value) => Self::Bool(*value),
            serde_json::Value::String(value) => Self::String(value.clone()),
            serde_json::Value::Number(value) => {
                if let Some(value) = value.as_i64() { Self::Integer(value) }
                else if let Some(value) = value.as_u64() { Self::Unsigned(value) }
                else { Self::Number(value.as_f64().filter(|n|n.is_finite()).ok_or("catalog literals must be finite")?) }
            }
            _ => return Err("catalog values must be scalar literals".into()),
        })
    }
    pub(crate) fn json(&self) -> serde_json::Value {
        match self {
            Self::Null => serde_json::Value::Null,
            Self::Bool(value) => serde_json::json!(value),
            Self::Integer(value) => serde_json::json!(value),
            Self::Unsigned(value) => serde_json::json!(value),
            Self::Number(value) => serde_json::json!(value),
            Self::String(value) => serde_json::json!(value),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum Storage {
    Table {
        database: String,
        table: String,
    },
    Finite {
        rows: Vec<BTreeMap<String, PhysicalLiteral>>,
    },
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
    ) -> Result<BindingCell> {
        let name = BindingCell::named(key, slot);
        self.cell_bind(
            &name.0.namespace,
            &name.0.storage_name(),
            &CellName {
                source: None,
                cell,
                metadata: serde_json::json!({"kind":"implementation-input"}),
            },
        )?;
        Ok(name)
    }
    pub(crate) fn physical_put(&self, key: &str, value: &PhysicalBinding) -> Result<()> {
        let bytes =
            rmp_serde::to_vec(value).map_err(|e| crate::CoreError::Storage(e.to_string()))?;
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
    pub(crate) fn physical_validate(&self, recovery: &Recovery) -> Result<()> {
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
        let mut sets = crate::sets::Engine::default();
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
            let expected = target.result.restore(&mut sets)?;
            let actual = actual.result.restore(&mut sets)?;
            if !sets.subtype(&actual, &expected)? {
                return Err(format!(
                    "decoder metric {name} has incompatible type or nullable result"
                )
                .into());
            }
        }
        Ok(())
    }
}
