//! Canonical physical contracts. Their references use the ordinary users
//! multimaps; there is no physical dependency graph or native registry.
use super::*;
use crate::datum::Datum;
use crate::semantic_plan::{
    domains::Domain,
    values::{StaticType, Value},
    Expr, Lookup, Type,
};
use crate::storage::ReadCells;
use cell_operation::{Method, Operation};
use std::collections::BTreeMap;
pub(crate) mod constraints;
pub(crate) mod equations;
pub(crate) mod fact;
pub(crate) mod history;
mod inverse;
mod lag;
pub(crate) mod row_key;
pub(crate) use lag::meets_lag;
pub(crate) use row_key::infer_row_key;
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
    fn recipe_dependencies_stop_at_each_distinct_choice() -> Result<()> {
        let store = Store::memory()?;
        let dtype = Type::builtin(BuiltinKind::Number);
        let completed = Completed::new(
            Value::Set {
                plan: SetPlan::Static(dtype.clone()),
                source: None,
            },
            StaticType::Set(dtype),
        )?;
        let put = |operation, inputs: &[CellId]| -> Result<CellId> {
            store.save_cell(
                CellFormula {
                operation,
                inputs: inputs.iter().copied().map(CellInput::Cell).collect(),
                },
                completed.clone(),
            )
        };
        let a = put(Operation::ImplementationRead("a".into()), &[])?;
        let b = put(Operation::ImplementationRead("b".into()), &[])?;
        let nested = put(Operation::ImplementationChoice, &[a, b])?;
        let left = put(Operation::ImplementationChoice, &[nested, b])?;
        let right = put(Operation::ImplementationChoice, &[b, a])?;
        let recipe = put(Operation::fixture("parent".into(), Default::default()), &[left, right, right])?;
        let dependencies = store.recipe_dependencies(&recipe)?;
        assert!(dependencies.keys.is_empty());
        assert_eq!(dependencies.choices, [right, left]);
        assert!(std::sync::Arc::ptr_eq(&dependencies, &store.recipe_dependencies(&recipe)?));
        assert_eq!(store.recipe_alternatives(&left)?, [nested, b]);
        assert_eq!(store.recipe_dependencies(&nested)?.choices, [nested]);
        assert!(store.recipe_alternatives(&a).is_err());
        let empty = put(Operation::ImplementationChoice, &[])?;
        assert!(store.recipe_alternatives(&empty).is_err());
        Ok(())
    }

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
            .save_cell(
                CellFormula {
                operation: crate::storage::cell_operation::Operation::fixture(
                    "logical-fixture".into(),
                    crate::storage::cell_operation::Datum::Null,
                ),
                inputs: vec![],
            },
                completed.clone(),
            )
            .unwrap();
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
                    .save_cell(
                        CellFormula {
                        operation: crate::storage::cell_operation::Operation::ImplementationRead(
                            key.clone(),
                        ),
                        inputs: vec![CellInput::Cell(logical.clone())],
                    },
                        completed.clone(),
                    )
                    .unwrap();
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
                            row: None,
                            slots: None,
                            optional: false,
                            max_lag: None,
                            fill: Default::default(),
                            scope: Default::default(),
                            storage: Storage::Table(TableStorage {
                                database: "db".into(),
                                table: version.to_string(),
                                key: None,
                                json: Default::default(),
                            }),
                            name: String::new(),
                            unused: vec![],
                            row_inverse: vec![],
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
                assert!(store.formula(&cell).unwrap().is_none());
            }
            if let Some((key, cell)) = &current {
                assert!(store.physical_binding(key).unwrap().is_some());
                assert!(store.formula(cell).unwrap().is_some());
            }
            assert!(store.formula(&logical).unwrap().is_some());
            previous = current;
        }
        assert!(store.physical_bindings().unwrap().is_empty());
    }
    #[test]
    fn changing_physical_storage_creates_only_the_table_cell_and_ordinary_names_own_gc() {
        let store = Store::memory().unwrap();
        let formula = CellFormula {
            operation: crate::storage::cell_operation::Operation::fixture(
                "binding-fixture".into(),
                crate::storage::cell_operation::Datum::String("same logical dimension".into()),
            ),
            inputs: vec![],
        };
                let dtype = Type::Base(BaseIdentity::Builtin(BuiltinKind::Number));
        let cell = store.save_cell(formula, Completed::new(
                    Value::Set {
                        plan: SetPlan::Static(dtype.clone()),
                        source: None,
                    },
                    StaticType::Set(dtype),
                )
                .unwrap()).unwrap();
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
            contract: Contract::Representation(Representation {
                domain: domain.clone(),
                selection: selection.clone(),
                row: None,
                slots: None,
                optional: false,
                max_lag: None,
                fill: Default::default(),
                scope: Default::default(),
                storage: Storage::Table(TableStorage {
                    database: "db".into(),
                    table: "first".into(),
                    key: None,
                    json: Default::default(),
                }),
                name: String::new(),
                unused: vec![],
                row_inverse: vec![],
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
        source.max_lag = Some(900);
        source.storage = Storage::Table(TableStorage {
            database: "db".into(),
            table: "second".into(),
            key: None,
            json: Default::default(),
        });
        store
            .stage_physical_binding(
                "source",
                cell,
                binding.contract.clone(),
                NameOwner::from_module("storage"),
                None,
            )
            .unwrap();
        // The table cell records the contract; no logical cell is created.
        assert_eq!(store.stats().cells_created, before + 1);
        let loaded = store.physical_binding("source").unwrap().unwrap();
        assert!(
            matches!(loaded.contract, Contract::Representation(Representation {
                max_lag: Some(900),
                storage: Storage::Table(TableStorage { table, .. }),
                ..
            }) if table == "second")
        );
        let Contract::Representation(ref mut source) = binding.contract else {
            unreachable!()
        };
        source.max_lag = None;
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
        assert_eq!(store.stats().cells_created, before + 3);
        assert!(
            matches!(store.physical_binding("source").unwrap().unwrap().contract, Contract::Representation(Representation{storage:Storage::Finite{rows},..}) if rows[0]["title"].as_str() == Some("changed"))
        );
        store.cell_collect_garbage().unwrap();
        assert!(store.formula(&cell).unwrap().is_some());
        store
            .cell_delete_name(&CellNameKey::Project(ProjectName::Binding("source".into())))
            .unwrap();
        assert!(store.physical_binding("source").unwrap().is_none());
        for input in [domain, selection] {
            store.cell_delete_name(&input.0).unwrap();
        }
        store.cell_collect_garbage().unwrap();
        assert!(store.formula(&cell).unwrap().is_none());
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

/// The compact row codec numbers fields of structs, but stores the fields of
/// struct variants positionally. Keep the table payload a struct so omitting
/// an empty format map cannot shift the key. Named contract bytes stay stable.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct TableStorage {
    pub database: String,
    pub table: String,
    /// Physical document formats and key mappings by column.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub json: BTreeMap<String, crate::model::DocumentFormat>,
    /// The trusted explicit row key by physical column names.
    #[serde(default)]
    pub key: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) enum Storage {
    Table(TableStorage),
    Finite {
        rows: Vec<BTreeMap<String, Datum>>,
    },
}
impl Storage {
    pub(crate) fn table(&self) -> Option<(&str, &str)> {
        match self {
            Self::Table(source) => Some((&source.database, &source.table)),
            Self::Finite { .. } => None,
        }
    }

    /// An error of the table's own declaration names its physical address:
    /// one builder line publishes many tables. `H:changes{input = ...}` has
    /// no output table and is addressed by its input. A catalog has no
    /// address, and an error of another kind is not a statement about it.
    pub(crate) fn located(&self, fill: &crate::refresh::Fill, error: crate::CoreError) -> crate::CoreError {
        let address = match (self.table(), fill) {
            (Some(_), crate::refresh::Fill::Changes(changes)) if self.direct_input() => {
                constraints::scan(&changes.input.database, &changes.input.table)
            }
            (Some((database, table)), _) => constraints::scan(database, table),
            (None, _) => return error,
        };
        match error {
            crate::CoreError::Invalid(message) => crate::CoreError::Invalid(format!("table {address}: {message}")),
            other => other,
        }
    }

    /// The input of `H:changes`, which has no output table. The protocol
    /// binds everything except the key.
    pub(crate) fn direct_input(&self) -> bool {
        self.table().is_some_and(|(database, _)| {
            database == typeql_protocol::read_manifest::HISTORY_DOMAIN
        })
    }

    /// The trusted explicit row key of a physical table.
    pub(crate) fn explicit_key(&self) -> Option<&[String]> {
        match self {
            Self::Table(source) => source.key.as_deref(),
            Self::Finite { .. } => None,
        }
    }

    pub(crate) fn json(&self) -> Option<&BTreeMap<String, crate::model::DocumentFormat>> {
        match self {
            Self::Table(source) => Some(&source.json),
            Self::Finite { .. } => None,
        }
    }

    pub(crate) fn catalog_rows(&self) -> Option<&[BTreeMap<String, Datum>]> {
        match self {
            Self::Table(_) => None,
            Self::Finite { rows } => Some(rows),
        }
    }
}
/// A published table (architecture §3.10 `tables`). `selection` is the
/// composition of the column formulas by physical column name; `unused`
/// columns have no formula and are never read.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Representation {
    pub domain: BindingCell,
    pub selection: BindingCell,
    /// `t:row`: the `row.COL` cells of the declared physical columns, by name.
    #[serde(default)]
    pub row: Option<BindingCell>,
    /// The expressions of the full bindings `t[expression] = formula`, by the
    /// label of their slot in `selection`.
    #[serde(default)]
    pub slots: Option<BindingCell>,
    /// A table of the whole set whose row a fact may lack (semantics §5.3):
    /// joined on the left, a missing row reads as NULL columns.
    #[serde(default)]
    pub optional: bool,
    /// Declared end-to-end delay, in seconds. None gives no guarantee.
    #[serde(default)]
    pub max_lag: Option<u64>,
    #[serde(default, skip_serializing_if = "crate::refresh::Fill::unmanaged")]
    pub fill: crate::refresh::Fill,
    pub scope: crate::scope::FileScope,
    pub storage: Storage,
    /// `(namespace, name)` of the table object, `namespace.name`.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub unused: Vec<String>,
    /// The conditions on rows given by `t:with_inverse(...)` (rule 7), a
    /// conjunction; they are binding records, not a logical set.
    #[serde(default)]
    pub row_inverse: Vec<BindingCell>,
}
/// A requirement checks one proof. Only automatic records serve reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum RecoveryRole {
    Automatic,
    Required {
        explicit: bool,
        max_lag: Option<u64>,
    },
}

impl RecoveryRole {
    /// Only a named requirement must prove the exact bundle it lists.
    pub(crate) fn explicit(self) -> bool {
        matches!(self, Self::Required { explicit: true, .. })
    }

    pub(crate) fn max_lag(self) -> Option<u64> {
        match self {
            Self::Automatic => None,
            Self::Required { max_lag, .. } => max_lag,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Recovery {
    pub role: RecoveryRole,
    pub target: BindingCell,
    pub target_selection: BindingCell,
    pub target_view: crate::scope::FileScope,
    /// The name of the identifying total injective metric in the target
    /// view; empty when the fact is the value of its key (`fact_value`).
    pub identity: String,
    /// The fact of an image or a by-key result is the value of its key: the
    /// tuple of these target projections (the identity projection of a
    /// scalar image) is its total injective identity without a declaration
    /// (semantics §5.4, rules 2 and 3). It exists only in the implementation.
    #[serde(default)]
    pub fact_value: Vec<FactProjection>,
    /// Every read of the record, in `namespace.name` order: the record holds
    /// all implementations and no choice between them (semantics §5.4.2,
    /// architecture §3.10). A proven partition (rule 7) is one read, the
    /// union of its parts.
    #[serde(default)]
    pub reads: Vec<RecoveryRead>,
    /// The proven covering partition of this recovery, in population order.
    #[serde(default)]
    pub parts: Vec<RecoveryPart>,
    #[serde(default)]
    pub discriminator: Option<RecoveryDiscriminator>,
    /// Selected tables: `namespace.name` to the binding key.
    pub sources: BTreeMap<String, String>,
    /// The table objects of this declaration, resolved through the name graph:
    /// a table published later or elsewhere reaches the recovery by Name.
    #[serde(default)]
    pub tables: Vec<CellNameKey>,
    /// Rule 4: for each inverse key a derived field needs, its recovery
    /// through a published implementation of the referenced set (§5.4.1).
    #[serde(default)]
    pub lookups: Vec<KeyLookup>,
    /// Every binding of every table of the record by its formula (semantics
    /// §5.4.2, architecture §3.10 `stored`), the computed facts and tuples
    /// a slot decodes, and the stored fields of a derived set by their
    /// formula; ordered by formula, table and slot. An entry with a read is
    /// a recipe the planner may read the formula by.
    #[serde(default)]
    pub stored: Vec<StoredFormula>,
}

/// How a read of a recovery record stores the target (semantics §5.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum ReadKind {
    /// A table of the whole set: one row per fact; it enumerates the facts.
    Whole,
    /// A table of the whole set whose row a fact may lack: joined on the
    /// left by identity without a presence guard; it lists no facts.
    Optional,
    /// A table of a filtered part: joined on the left by identity, its
    /// slots read where the part's row is present.
    Part,
    /// The union of the parts of a proven partition (rule 7); it
    /// enumerates the facts.
    Partition,
}

impl Representation {
    /// The contract recorded by a representation cell. Its inputs are read
    /// through the names `physical_input` publishes under its binding key:
    /// selection, domain, row, slots, then each row condition.
    pub(crate) fn of(formula: &CellFormula) -> Result<Self> {
        let Operation::ImplementationRepresentation {
            binding,
            storage,
            scope,
            name,
            unused,
            optional,
            max_lag,
            fill,
        } = &formula.operation
        else {
            return Err(crate::CoreError::Internal("not a table representation".into()));
        };
        let named = |slot: &str| BindingCell::named(binding, slot);
        let conditions = row_key::representation_inputs(&formula.inputs)
            .0
            .len()
            .saturating_sub(4);
        Ok(Self {
            domain: named("domain"),
            selection: named("selection"),
            row: Some(named("row")),
            slots: Some(named("slots")),
            optional: *optional,
            max_lag: *max_lag,
            fill: fill.clone(),
            scope: scope.clone(),
            storage: storage.clone(),
            name: name.clone(),
            unused: unused.clone(),
            row_inverse: (0..conditions)
                .map(|index| named(&format!("row_inverse:{index}")))
                .collect(),
        })
    }

    /// Conditions selecting the rows that are facts. The list of an input
    /// table orders its branches and never removes a row.
    pub(crate) fn row_conditions(&self) -> &[BindingCell] {
        match self.fill {
            crate::refresh::Fill::Changes(_) => &[],
            _ => &self.row_inverse,
        }
    }

    /// The branches of `with_inverse` on a table that accepts changes.
    pub(crate) fn decode_order(&self) -> &[BindingCell] {
        match self.fill {
            crate::refresh::Fill::Changes(_) => &self.row_inverse,
            _ => &[],
        }
    }

    /// Resolve only the physical carrier, never a promise about document
    /// contents. The same saved writer name governs ordinary reads and checks.
    pub(crate) fn document_storage(
        &self,
        store: &Store,
        column: &str,
    ) -> Result<Option<crate::model::DocumentFormat>> {
        use crate::model::{DocumentFormat, DocumentStorage, PhysicalType};
        let Storage::Table(TableStorage { database, table, json, .. }) = &self.storage else {
            return Ok(None);
        };
        let specified = json.get(column);
        let resolved = |storage| {
            specified.map_or(DocumentFormat::Storage(storage), |f| f.resolved(storage))
        };
        if !self.fill.unmanaged() {
            return Ok(Some(resolved(DocumentStorage::Variant)));
        }
        let address = constraints::scan(database, table);
        let key = CellNameKey::Project(ProjectName::Writer(address.clone()));
        let Some(writer) = store.cell_selector_bindings(&key)?.into_iter().next() else {
            return Ok(specified.cloned());
        };
        let root = store.require_cell(&writer.cell)?;
        let Operation::ImplementationRepresentation { binding, .. } = &root.formula.operation else {
            return Err(crate::CoreError::Internal(
                "writer candidate without a table".into(),
            ));
        };
        let Some(PhysicalBinding { contract: Contract::Representation(rep), .. }) =
            store.checked_physical_binding(binding)? else {
            return Ok(specified.cloned());
        };
        for (name, cell) in physical_columns(store, &rep)? {
            if name != column {
                continue;
            }
            let actual = match PhysicalType::logical(&declared_type(store, &cell)?)? {
                PhysicalType::Text => DocumentStorage::Text,
                PhysicalType::Variant => DocumentStorage::Variant,
                _ => return Ok(specified.cloned()),
            };
            if specified.and_then(DocumentFormat::storage).is_some_and(|format| format != actual) {
                return Err(format!("{}: json.{column} conflicts with writer {} at {address}", self.name, rep.name).into());
            }
            return Ok(Some(resolved(actual)));
        }
        Ok(specified.cloned())
    }

    /// Classify one table relative to the exact target population. A
    /// partition is proved separately over a complete collection of parts.
    pub(crate) fn read_kind(&self, target: &Domain, source: &Domain) -> Result<Option<ReadKind>> {
        if !target.covers(source)? {
            return Ok(None);
        }
        Ok(match (self.optional, source.covers(target)?) {
            (false, true) => Some(ReadKind::Whole),
            (false, false) => Some(ReadKind::Part),
            (true, true) => Some(ReadKind::Optional),
            (true, false) => None,
        })
    }
}

impl ReadKind {
    /// Whether the read lists every fact of the set.
    pub(crate) fn enumerates(self) -> bool {
        matches!(self, Self::Whole | Self::Partition)
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Whole => "whole",
            Self::Optional => "optional",
            Self::Part => "part",
            Self::Partition => "partition",
        }
    }
}

/// One read of a recovery record: a table (or the union of the parts of a
/// partition) with all its property recipes (architecture §3.10).
/// Different recipes for a property share this read and its population.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct RecoveryRead {
    /// `namespace.name` of the table; the part names for a partition.
    pub source: String,
    /// The binding key of the table; empty for a partition.
    pub binding: String,
    pub kind: ReadKind,
    /// The read with its row filters, or the union of the parts.
    pub population: BindingCell,
    /// The identity and every property this read recovers, in view order.
    pub fields: Vec<FieldDerivation>,
}

/// A binding of a table of the record (architecture §3.10 `stored`): the
/// formula behind publications, the table and the slot that store it. A
/// formula the record can supply (semantics §5.4.2, items 3 and 4) also has
/// its recipe: the read of the record it is taken from and the
/// implementation cell over that read, derived like a stored property
/// (rule 1, or rules 2 and 4 for a tuple or a fact decoded from the slot).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct StoredFormula {
    /// The formula cell through publications on the same population, the
    /// key a read of a cell is matched by
    /// (`semantic_plan::values::stored_key`).
    pub formula: CellId,
    /// `namespace.name` of the table (the part names of a partition).
    pub table: String,
    /// The label of the slot: the physical column of the short form, the
    /// technical label of a full binding; the field of a promised field.
    pub slot: String,
    pub kind: ReadKind,
    /// The formula rendered over the stored fact, for explanations.
    #[serde(default)]
    pub subject: String,
    /// The read of the record that supplies the formula, when it does: a
    /// table of the whole set or an `optional` one (a table over a filter
    /// serves only its part, stage M5). Recipes may share a read.
    #[serde(default)]
    pub read: Option<usize>,
    /// The implementation cell of the recipe over that read.
    #[serde(default)]
    pub cell: Option<BindingCell>,
    /// The rule of the recipe (semantics §5.4.1).
    #[serde(default)]
    pub rule: String,
    /// A promised field of a derived set (a measure of an image) whose
    /// recipe this is: shown with the fields, not among the bindings.
    #[serde(default)]
    pub field: Option<String>,
}

/// A branch of a proven partition. The population includes the row filter;
/// the binding identifies the terminal read and tags its physical keys.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct RecoveryPart {
    pub population: BindingCell,
    pub binding: String,
    pub literals: Vec<Datum>,
    pub bound: Option<Type>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct RecoveryDiscriminator {
    pub metric: CellId,
    pub roles: Vec<String>,
}

/// The implementation of an inverse key `key` (a declared metric) through
/// an automatic record of its set: the identity and the key read from its tables.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct KeyLookup {
    pub key: CellId,
    /// The referenced set.
    pub table: String,
    pub recovery: Recovery,
    /// The automatic declaration of the referenced set.
    #[serde(default)]
    pub declaration: Option<CellNameKey>,
}

/// A target projection of a fact-valued recovery: the field and its role
/// path in the fact value (empty for a scalar image's identity projection).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct FactProjection {
    pub field: String,
    pub path: Vec<String>,
}

mod options;
pub(crate) use options::{RecoveryGoal, RecoveryOption};

impl RecoveryRead {
    fn recipes<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a FieldDerivation> {
        self.fields.iter().filter(move |field| field.field == name)
    }
}

impl Recovery {
    /// Group equivalent paths *after* filtering a query-local copy. A
    /// representative comes from an eligible recipe. The saved formulas,
    /// read positions and individual implementations remain unchanged.
    pub(crate) fn coalesce_stored_applications(&mut self, store: &Store) -> Result<()> {
        if self.stored.first().map(|s| s.formula) == self.stored.last().map(|s| s.formula) {
            return Ok(());
        }
        let mut applications = crate::semantic_plan::values::StoredApplications::default();
        let mut fetch = store.fetch();
        let mut changed = false;
        for stored in &mut self.stored {
            if stored.read.is_some() && stored.cell.is_some() {
                let key = applications.register(stored.formula, &mut fetch)?;
                changed |= stored.formula != key;
                stored.formula = key;
            }
        }
        if changed {
            self.stored.sort_by(|a, b| {
                (a.formula, &a.table, &a.slot).cmp(&(b.formula, &b.table, &b.slot))
            });
        }
        Ok(())
    }

    pub(crate) fn is_automatic(&self) -> bool {
        self.role == RecoveryRole::Automatic
    }

    /// Rule 4 allows a reference through a covering population. A
    /// requirement on that population is never itself a provider.
    pub(crate) fn reference_target(&self, store: &Store, domain: &Domain) -> Result<Option<(CellId, Domain)>> {
        if !self.is_automatic() {
            return Ok(None);
        }
        let target = self.target.cell(store)?;
        let Some(candidate) = store.cell_dimension_domain(&target)? else {
            return Ok(None);
        };
        Ok(candidate.covers(domain)?.then_some((target, candidate)))
    }

    pub(crate) fn is_fact_value(&self) -> bool {
        !self.fact_value.is_empty()
    }

    /// The reads that enumerate the facts of the set (semantics §5.4.2,
    /// item 2): the tables of the whole set, or the union of a partition.
    pub(crate) fn enumerators(&self) -> impl Iterator<Item = (usize, &RecoveryRead)> {
        self.reads
            .iter()
            .enumerate()
            .filter(|(_, read)| read.kind.enumerates())
    }

    /// Every recipe of a promised property, in read and derivation order.
    pub(crate) fn recipes<'a>(
        &'a self,
        field: &'a str,
    ) -> impl Iterator<Item = (usize, &'a FieldDerivation)> + 'a {
        self.reads.iter().enumerate().flat_map(move |(index, read)| {
            read.recipes(field).map(move |derivation| (index, derivation))
        })
    }

    /// The bindings of the record's tables that store `formula`, a key of
    /// `semantic_plan::values::stored_key`.
    pub(crate) fn stored_formulas<'a>(
        &'a self,
        formula: &'a CellId,
    ) -> impl Iterator<Item = &'a StoredFormula> + 'a {
        let start = self.stored.partition_point(|stored| stored.formula < *formula);
        self.stored[start..]
            .iter()
            .take_while(move |stored| stored.formula == *formula)
    }

    /// Every executable recipe, preserving slot order within each read.
    pub(crate) fn stored_recipes<'a>(
        &'a self,
        formula: &'a CellId,
    ) -> impl Iterator<Item = (usize, &'a StoredFormula)> + 'a {
        let mut recipes = self
            .stored_formulas(formula)
            .filter_map(|stored| Some((stored.read?, stored)))
            .filter(|(_, stored)| stored.cell.is_some())
            .collect::<Vec<_>>();
        recipes.sort_by_key(|(read, _)| *read);
        recipes.into_iter()
    }
}

/// The explanation and implementation of one target field of a recovery.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct FieldDerivation {
    /// The field's name in the target view.
    pub field: String,
    /// `Target.field`, the diagnostic subject.
    pub subject: String,
    /// The derivation rule (semantics §5.4.1).
    pub rule: String,
    /// The selected source whose stored columns the recipe reads.
    pub source: Option<String>,
    /// Physical names of the columns the recipe reads.
    pub columns: Vec<String>,
    pub premises: Vec<String>,
    /// Inverse lookup keys the recipe needs, rendered as `Base.metric`.
    pub keys: Vec<String>,
    /// The implementation cell of the derived field.
    pub cell: Option<BindingCell>,
}

impl Recovery {
    pub(crate) fn name(&self, binding: &str) -> CellNameKey {
        // The declaration survives edits to its candidate tables, including
        // the interval before the first matching table is published.
        CellNameKey::Project(ProjectName::Recovery {
            source: binding.into(),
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
}

/// The mandatory inverse keys and the choices still to resolve in a recipe.
/// Dependencies inside alternatives belong to those alternatives alone.
#[derive(Default)]
pub(crate) struct RecipeDependencies {
    pub keys: Vec<CellId>,
    pub choices: Vec<CellId>,
}

/// The inverse key, if any, and the value inputs of a physical recipe.
/// A slot reads its row expression, never the logical side of the equation.
/// An inverse reads its receiver and needs the function as a separate goal.
/// Checking table membership additionally follows column and slot origins.
pub(crate) fn recipe_inputs(
    entry: &GraphCell,
) -> (Option<CellId>, impl DoubleEndedIterator<Item = CellId> + '_) {
    let inputs = entry.formula.inputs.as_slice();
    let mut key = None;
    let mut receiver = None;
    let values = match entry.formula.operation {
        Operation::ImplementationColumn(_) | Operation::ImplementationRead(_)
        | Operation::Dimension { .. } | Operation::Set(_) | Operation::Scope(_) => &[][..],
        Operation::ImplementationSlot(_) => inputs.get(2..3).unwrap_or_default(),
        Operation::Call { method: Method::Inverse, .. } | Operation::DiscriminatedInverse => {
            if let Value::Metric(plan) = &entry.result.value {
                if let Expr::Lookup {
                    function, receiver: argument,
                    lookup: Lookup::Inverse | Lookup::DiscriminatedInverse { .. },
                } = &plan.expression {
                    key = Some(*function);
                    receiver = Some(*argument);
                }
            }
            &[][..]
        }
        _ => inputs,
    };
    (key, receiver.into_iter().chain(values.iter().filter_map(|input| match input {
        CellInput::Cell(cell) => Some(*cell),
        CellInput::Name(_) => None,
    })))
}

/// A lookup needed by a derived field, decoded through the target's key.
struct KeyRead(CellId);

struct InverseBinding<'a> {
    binding: &'a str,
    recovery: &'a Recovery,
    cells: Vec<CellId>,
}

impl Store {
    /// Whether the recovered value `cell` fits the promised type when only
    /// the nulls its recovery adds are ignored: a lookup by a stored key
    /// (rule 4) and an `Integer` inverse outside the integers (rule 5) give
    /// null where the promised exact value is nonnull; a dangling key of a
    /// promised exact composition violates the trusted contract
    /// (reverse-sources.md «Ключ, образ и показ»). Other nulls, also inside
    /// the components of a tuple, still have to fit the promised type.
    pub(crate) fn trusted_recovered(
        &self,
        cell: &CellId,
        target: &Type,
        null: &Type,
        depth: usize,
    ) -> Result<bool> {
        let StaticType::Metric(actual) = self.require_result(cell)?.r#type else {
            return Ok(false);
        };
        let actual = actual.result;
        if actual.subtype(target)? {
            return Ok(true);
        }
        if depth > crate::semantic_plan::depth::MAX_FORMULA_DEPTH {
            return Ok(false);
        }
        let formula = self
            .formula(cell)?
            .ok_or("missing recovered value formula")?;
        let inputs = formula
            .inputs
            .iter()
            .filter_map(|input| match input {
                CellInput::Cell(cell) => Some(*cell),
                CellInput::Name(_) => None,
            })
            .collect::<Vec<_>>();
        let added = || -> Result<bool> { actual.without_null(null)?.subtype(target) };
        match &formula.operation {
            // KnownReference carries the physical key unchanged. In a full
            // binding the logical projection may be nullable even though the
            // very same row slot is a required component of the local key.
            Operation::KnownReference if added()? => {
                let [raw, key] = inputs.as_slice() else { return Ok(false) };
                let StaticType::Metric(key) = self.require_result(key)?.r#type else {
                    return Ok(false);
                };
                self.trusted_recovered(raw, &key.result, null, depth + 1)
            }
            Operation::Call {
                method: Method::Inverse,
                ..
            } => added(),
            // A full binding can have a non-null physical expression
            // even if its logical projection has a membership guard.
            // Only its actual stored value can prove that null is absent.
            Operation::ImplementationSlot(_) if added()? => {
                let [_, _, value] = inputs.as_slice() else { return Ok(false) };
                let StaticType::Metric(slot) = self.require_result(value)?.r#type else {
                    return Ok(false);
                };
                slot.result.disjoint(null)
            }
            Operation::ImplementationChoice => {
                for alternative in self.recipe_alternatives(cell)? {
                    if !self.trusted_recovered(&alternative, target, null, depth + 1)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Operation::Product { fields, .. } => {
                let target = target.without_null(null)?;
                for (index, field) in fields.iter().enumerate() {
                    let Some(component) = field.value.input().and_then(|index| inputs.get(index)) else {
                        return Ok(false);
                    };
                    let name = field.name.clone().unwrap_or_else(|| (index + 1).to_string());
                    let Some(role) = target.role_projection(&name, null)? else {
                        return Ok(false);
                    };
                    if !self.trusted_recovered(component, &role.dtype, null, depth + 1)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            Operation::Case if inputs.len() >= 2 => {
                let rest = &inputs[1..];
                // `case{{v:eq(floor(v)), floor(v)}}`: rule 5 on an Integer.
                if let [condition, value, _] = rest {
                    let integral = self.formula(condition)?.is_some_and(|formula| {
                        matches!(
                            formula.operation,
                            Operation::Call {
                                method: Method::Eq,
                                ..
                            }
                        ) && formula.inputs.contains(&CellInput::Cell(*value))
                    });
                    if integral {
                        return added();
                    }
                }
                let mut values = rest
                    .chunks(2)
                    .map(|pair| pair[pair.len() - 1])
                    .collect::<Vec<_>>();
                // Branches of a reference to a union: every value is a lookup
                // and an unmatched discriminator gives the lookup's null.
                let mut lookups = true;
                let mut nulls = Vec::new();
                values.retain(|value| {
                    let literal_null = self.require_result(value).is_ok_and(|result| match result
                        .r#type
                    {
                        StaticType::Metric(dtype) => dtype.result.subtype(null).unwrap_or(false),
                        _ => false,
                    });
                    if literal_null {
                        nulls.push(*value);
                    }
                    !literal_null
                });
                for value in &values {
                    lookups &= self.formula(value)?.is_some_and(|formula| {
                        matches!(
                            formula.operation,
                            Operation::DiscriminatedInverse
                                | Operation::Call {
                                    method: Method::Inverse,
                                    ..
                                }
                        )
                    });
                }
                if lookups && !values.is_empty() {
                    return added();
                }
                if !nulls.is_empty() && !null.subtype(target)? {
                    return Ok(false);
                }
                for value in values {
                    if !self.trusted_recovered(&value, target, null, depth + 1)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            _ => Ok(false),
        }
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
    /// A static proof has a binding and diagnostics but supplies no SQL reads.
    Requirement,
}

impl Contract {
    pub(crate) fn kind(&self) -> BindingKind {
        match self {
            Self::Representation(Representation {
                storage: Storage::Table(_),
                ..
            }) => BindingKind::Table,
            Self::Representation(Representation {
                storage: Storage::Finite { .. },
                ..
            }) => BindingKind::Catalog,
            Self::Recovery(recovery) if recovery.is_automatic() => BindingKind::Recovery,
            Self::Recovery(_) => BindingKind::Requirement,
        }
    }
}
/// The contract a published binding Name selects through its cell.
#[derive(Clone, Debug)]
pub(crate) struct PhysicalBinding {
    pub contract: Contract,
}

/// The technical label of the slot of a full binding `t[expression] =
/// formula`: it names the slot in the representation, never a physical
/// column, and decides no semantics (the name pass gives readable names).
pub(crate) fn row_slot_label(expression: &CellId, formula: &CellId) -> String {
    let digest = CellId::digest(format!("{expression}{formula}").as_bytes()).to_string();
    format!("{ROW_SLOT}{}", &digest[..16])
}

/// The prefix of a slot label (`row_slot_label`).
pub(crate) const ROW_SLOT: &str = "__typeql_row_slot_";

/// The physical columns of `t:row` with their `row.COL` cells, by name.
pub(crate) fn row_columns(store: &Store, representation: &Representation) -> Result<Vec<(String, CellId)>> {
    match &representation.row {
        Some(row) => columns(store, &row.cell(store)?),
        None => Ok(Vec::new()),
    }
}

/// The columns a row key is inferred from or named by (semantics §5.4):
/// each slot whose expression is one column (`row.COL`), with its formula,
/// and every other column of `t:row` (an explicit key may name it).
pub(crate) fn key_columns(
    members: &[(String, CellId)],
    row: &[(String, CellId)],
    slots: &[(String, CellId)],
    formula_of: &mut dyn FnMut(&CellId) -> Result<crate::storage::CellFormula>,
) -> Result<Vec<(String, CellId)>> {
    let mut columns = Vec::<(String, CellId)>::new();
    for (label, expression) in slots {
        let Operation::RowColumn(column) = formula_of(expression)?.operation else { continue };
        let Some((_, formula)) = members.iter().find(|(name, _)| name == label) else { continue };
        // One physical slot can supply both a local key component and a
        // foreign key. Keep every distinct equation for key inference.
        // Prefer the short binding when an explicit key names this column.
        if !columns.iter().any(|(name, id)| *name == column && id == formula) {
            if label == &column {
                if let Some(first) = columns.iter().position(|(name, _)| *name == column) {
                    columns.insert(first, (column, *formula));
                    continue;
                }
            }
            columns.push((column, *formula));
        }
    }
    // A table without slots (a catalog) keys by its columns.
    if slots.is_empty() {
        columns.extend(members.iter().cloned());
    }
    for (name, cell) in row {
        if !columns.iter().any(|(column, _)| column == name) {
            columns.push((name.clone(), *cell));
        }
    }
    Ok(columns)
}

/// The physical columns of a table with the cells that type them: those of
/// `t:row` (declared types) and those the short form names without it (the
/// formula of the slot). A table without slots (a catalog of an older
/// recipe) has its columns.
pub(crate) fn physical_columns(store: &Store, representation: &Representation) -> Result<Vec<(String, CellId)>> {
    let members = columns(store, &representation.selection.cell(store)?)?;
    let slots = row_slots(store, representation)?;
    if slots.is_empty() {
        return Ok(members);
    }
    let mut physical = row_columns(store, representation)?;
    for (label, expression) in &slots {
        let formula = store.formula(expression)?.ok_or("a slot expression has no formula")?;
        let (Operation::RowColumn(column), 1) = (&formula.operation, formula.inputs.len()) else { continue };
        if physical.iter().any(|(name, _)| name == column) {
            continue;
        }
        if let Some((_, cell)) = members.iter().find(|(name, _)| name == label) {
            physical.push((column.clone(), *cell));
        }
    }
    Ok(physical)
}

/// A conditional property (or the total key representing its value) keeps
/// its declared carrier and nullability across changes in the population.
/// The right-hand side can still narrow to T or even Null.
pub(crate) fn physical_result(cell: CellId, fetch: &mut dyn ReadCells) -> Result<(Type, bool)> {
    use crate::semantic_plan::{evaluation::set_type, identity::BuiltinKind};

    if let Some(binding) = fact::conditional_binding(cell, fetch)? {
        let carrier = fetch.source_cell(&binding.carrier)?;
        let dtype = set_type(&carrier.result)?.union(&Type::builtin(BuiltinKind::Null))?;
        return Ok((dtype, true));
    }
    let column = fetch.cell(&cell)?;
    let Value::Metric(plan) = &column.result.value else {
        return Err("a physical column must be a metric".into());
    };
    Ok((set_type(&column.result)?, plan.properties.nullable))
}

/// The declared type of a physical column: that of `t:row` (in an optional
/// table without the added `| nil`) or the formula's.
pub(crate) fn declared_type(store: &Store, cell: &CellId) -> Result<Type> {
    if let Some(formula) = store.formula(cell)? {
        if let (Operation::RowColumn(_), [_, _, CellInput::Cell(declared)]) =
            (&formula.operation, formula.inputs.as_slice())
        {
            if let StaticType::Set(dtype) = store.require_result(declared)?.r#type {
                return Ok(dtype);
            }
        }
    }
    Ok(physical_result(*cell, &mut store.fetch())?.0)
}

/// The expressions of the full bindings, by slot label.
pub(crate) fn row_slots(store: &Store, representation: &Representation) -> Result<Vec<(String, CellId)>> {
    match &representation.slots {
        Some(slots) => columns(store, &slots.cell(store)?),
        None => Ok(Vec::new()),
    }
}

pub(crate) fn columns(store: &Store, selection: &CellId) -> Result<Vec<(String, CellId)>> {
    match store.require_result(selection)?.value {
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
    use crate::{semantic_plan::identity::BaseIdentity, sets::Node};

    #[derive(Default)]
    struct Role<'a> {
        base: Option<&'a BaseIdentity>,
        fields: BTreeMap<&'a str, Role<'a>>,
    }

    // Alternatives at a role share the same stored value. Different
    // roles have their own carriers and may name independent bases.
    fn has_multiple_bases<'a>(dtype: &'a Type, role: &mut Role<'a>) -> bool {
        match dtype.carrier() {
            Type::Base(base @ BaseIdentity::Declared(_)) => match role.base {
                Some(first) => first != base,
                None => {
                    role.base = Some(base);
                    false
                }
            },
            Type::Set(node) => match node.as_ref() {
                Node::Literal { primitive, .. } => has_multiple_bases(primitive, role),
                Node::Union { parts } => parts.iter().any(|part| has_multiple_bases(part, role)),
                Node::Product { fields } => fields.iter().any(|field| {
                    has_multiple_bases(&field.dtype, role.fields.entry(&field.name).or_default())
                }),
                _ => false,
            },
            _ => false,
        }
    }

    if has_multiple_bases(dtype, &mut Role::default()) {
        return Err(format!(
            "physical column {name} needs a discriminator for facts from multiple nominal bases"
        )
        .into());
    }
    Ok(())
}

impl Store {
    pub(crate) fn recovery_recipe(&self, cell: &CellId) -> Result<Recovery> {
        let Some(CellFormula {
            operation: Operation::ImplementationRecovery { recovery, .. },
            ..
        }) = self.formula(cell)?
        else {
            return Err(crate::CoreError::Internal(
                "missing recovery declaration".into(),
            ));
        };
        Ok(*recovery)
    }

    fn physical_name(&self, binding: &str) -> Result<Option<(CellNameKey, CellName)>> {
        let key = CellNameKey::Project(ProjectName::Binding(binding.into()));
        Ok(self.cell_get_name(&key)?.map(|name| (key, name)))
    }

    /// The set a binding Name answers for: a recovery declaration has its
    /// target as the first input; a table is its own subject.
    pub(in crate::storage) fn binding_subject(&self, cell: &CellId) -> Result<CellId> {
        let root = self.require_cell(cell)?;
        Ok(match (&root.formula.operation, root.formula.inputs.first()) {
            (Operation::ImplementationRecovery { .. }, Some(CellInput::Cell(target))) => *target,
            _ => *cell,
        })
    }

    pub(crate) fn physical_is_published(&self, binding: &str) -> Result<bool> {
        let Some((key, candidate)) = self.physical_name(binding)? else {
            return Ok(false);
        };
        let subject = self.binding_subject(&candidate.cell)?;
        Ok(
            !self.cell_declaration_retiring(candidate.metadata.owner(), &key)
                && !matches!(self.require_result(&subject)?.value, Value::Error(_)),
        )
    }

    pub(crate) fn checked_physical_binding(
        &self,
        binding: &str,
    ) -> Result<Option<PhysicalBinding>> {
        let Some((_, candidate)) = self.physical_name(binding)? else {
            return Ok(None);
        };
        let subject = self.binding_subject(&candidate.cell)?;
        if let Value::Error(cause) = self.require_result(&subject)?.value {
            return Err(cause.into());
        }
        self.physical_binding(binding)
    }

    /// The contract of a binding, read from the literals of the cell its
    /// Name selects. No other record of a physical contract exists.
    pub(crate) fn physical_binding(&self, key: &str) -> Result<Option<PhysicalBinding>> {
        self.observe_read(|reads| reads.binding(key));
        let address = CellNameKey::Project(ProjectName::Binding(key.into()));
        match self.cell_stored_name(&address)? {
            Some(name) => self.binding_of(&name),
            None => Ok(None),
        }
    }

    /// The contract a binding Name carries.
    pub(in crate::storage) fn binding_of(&self, name: &CellName) -> Result<Option<PhysicalBinding>> {
        Ok(self.contract(&name.cell)?.map(|contract| PhysicalBinding { contract }))
    }

    /// A table is the representation inside its writer claims; a recovery is
    /// its declaration. A forwarded failure carries no contract.
    pub(crate) fn contract(&self, cell: &CellId) -> Result<Option<Contract>> {
        let Some((_, root)) = self.contract_cell(cell)? else { return Ok(None) };
        Ok(match &root.formula.operation {
            Operation::ImplementationRecovery { recovery, .. } => Some(Contract::Recovery((**recovery).clone())),
            _ => Some(Contract::Representation(Representation::of(&root.formula)?)),
        })
    }

    /// The cell a contract is read from.
    fn contract_cell(&self, cell: &CellId) -> Result<Option<(CellId, std::sync::Arc<GraphCell>)>> {
        let mut cell = *cell;
        loop {
            let root = self.require_cell(&cell)?;
            match (&root.formula.operation, root.formula.inputs.first()) {
                (Operation::ImplementationWriter(_), Some(CellInput::Cell(inner))) => cell = *inner,
                (Operation::ImplementationRepresentation { .. } | Operation::ImplementationRecovery { .. }, _) => {
                    return Ok(Some((cell, root)))
                }
                _ => return Ok(None),
            }
        }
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
        let mut bindings = Vec::new();
        for (key, name) in self.cell_name_prefix(CellNameKey::BINDING_PREFIX)? {
            if let (CellNameKey::Project(ProjectName::Binding(key)), Some(binding)) =
                (key, self.binding_of(&name)?)
            {
                bindings.push((key, binding));
            }
        }
        Ok(bindings)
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
    /// The declared metric selected by a member or a saved alias.
    pub(crate) fn physical_declared_metric(&self, function: &CellId) -> Result<CellId> {
        Self::declared_key(function, false, |id| {
            let formula = self.formula(id)?.ok_or("missing inverse key formula")?;
            Ok((formula, self.require_result(id)?))
        })
    }

    /// For an inverse every intermediate selection must be total and unique.
    fn declared_key(
        function: &CellId,
        invertible: bool,
        mut read: impl FnMut(&CellId) -> Result<(CellFormula, crate::semantic_plan::values::Completed)>,
    ) -> Result<CellId> {
        let mut metric = *function;
        loop {
            let (formula, value) = read(&metric)?;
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
                _ => return Ok(metric),
            }
        }
    }

    /// A declaration can list competing tables. Check the tables of the
    /// derived reads, or the entire list for an explicit requirement.
    fn require_sources(&self, recovery: &Recovery, max_lag: Option<u64>) -> Result<()> {
        if recovery.options(RecoveryGoal::Facts).next().is_none() {
            return Err("recovery needs a complete enumeration of the set".into());
        }
        let explicit = recovery.role.explicit();
        let mut used = recovery.reads.iter()
            .filter(|read| read.kind != ReadKind::Partition)
            .map(|read| read.binding.as_str())
            .chain(recovery.parts.iter().map(|part| part.binding.as_str()))
            .collect::<BTreeSet<_>>();
        for (table, binding) in &recovery.sources {
            if !used.remove(binding.as_str()) && !explicit {
                continue;
            }
            let Some((_, candidate)) = self.physical_name(binding)? else {
                return Err(format!("physical source {table} is no longer published").into());
            };
            if let Value::Error(cause) = self.require_result(&candidate.cell)?.value {
                return Err(cause.into());
            }
            if !self.source_meets_lag(binding, max_lag)? {
                return Err(match max_lag {
                    Some(limit) => format!("physical source {table} does not meet max_lag {limit}s"),
                    None => format!("physical source {table} is not a published table"),
                }.into());
            }
        }
        if !used.is_empty() {
            return Err("recovery reads a table outside its implementation".into());
        }
        Ok(())
    }

    /// The declaration pass has already derived the compatible tables and
    /// identity for this key. Check that very proof, including its inputs,
    /// without looking for a substitute among requirements on the same set.
    fn inverse_binding<'a>(
        &self,
        scope: &'a Recovery,
        function: &CellId,
        max_lag: Option<u64>,
        available: &impl Fn(&str) -> Result<bool>,
    ) -> Result<InverseBinding<'a>> {
        let mut fetch = self.fetch();
        // inverse_inputs already checked the complete key, including every selection.
        let (domain, metric) = self.inverse_input_domain(function)?;
        for lookup in &scope.lookups {
            let recovery = &lookup.recovery;
            if lookup.key != metric {
                continue;
            }
            let Some(name @ CellNameKey::Project(ProjectName::Recovery { binding, .. })) =
                lookup.declaration.as_ref()
            else {
                continue;
            };
            let Some(entry) = self.cell_get_name(name)? else {
                continue;
            };
            let declaration = self.require_cell(&entry.cell)?;
            if !available(binding)? || !matches!(
                &declaration.formula.operation,
                Operation::ImplementationRecovery { binding: key, recovery }
                    if key == binding && recovery.is_automatic()
            ) {
                continue;
            }
            // Revalidate the precise source for an image/current inverse
            // just as for one served by a materialization of the image.
            let (required, version) = if recovery.reference_target(self, &domain)?.is_some() {
                (metric, None)
            } else if let Some(history) = history::lookup(metric, &mut fetch)? {
                let Some((_, candidate)) = recovery.reference_target(self, &history.population)?
                else {
                    continue;
                };
                if !history.population.covers(&candidate)? {
                    continue;
                }
                (history.state_key, history.version)
            } else {
                continue;
            };
            self.require_sources(recovery, max_lag)?;
            let target = columns(self, &recovery.target_selection.cell(self)?)?;
            let population = matches!(self.require_result(&required)?.r#type, StaticType::Set(_));
            let (field, _) = target
                .iter()
                .find(|(name, cell)| if population { name == &recovery.identity } else { *cell == required })
                .ok_or("recovery lost its inverse key field")?;
            let mut cells = Vec::new();
            // checked_group retained only proven alternatives. Recheck
            // all their dependencies, sharing the population and identity.
            let mut previous = None;
            for RecoveryOption { index, read, cell } in recovery.options(RecoveryGoal::Field(field)) {
                cells.push(cell.cell(self)?);
                if previous.replace(index) == Some(index) {
                    continue;
                }
                cells.push(read.population.cell(self)?);
                if field != &recovery.identity {
                    let mut identities = read.recipes(&recovery.identity)
                        .filter_map(|recipe| recipe.cell.as_ref()).peekable();
                    identities.peek().ok_or("recovery lost its identity field")?;
                    for identity in identities {
                        cells.push(identity.cell(self)?);
                    }
                }
            }
            if !cells.is_empty() {
                if let Some(version) = version {
                    let (field, _) = target
                        .iter()
                        .find(|(_, cell)| *cell == version)
                        .ok_or("current inverse lost its version field")?;
                    let mut tags = recovery.options(RecoveryGoal::Field(field)).peekable();
                    tags.peek()
                        .ok_or("current inverse requires history version")?;
                    for option in tags {
                        cells.push(option.read.population.cell(self)?);
                        cells.push(option.cell.cell(self)?);
                    }
                }
                return Ok(InverseBinding { binding, recovery, cells });
            }
        }
        Err("inverse lookup needs a published implementation of the referenced key".into())
    }

    /// Follow physical inputs only as far as the first unresolved choices.
    pub(crate) fn recipe_dependencies(
        &self,
        cell: &CellId,
    ) -> Result<std::sync::Arc<RecipeDependencies>> {
        let entry = self.require_cell(cell)?;
        if let Some(dependencies) = entry.queries().recipe_dependencies.get() {
            return Ok(dependencies.clone());
        }
        crate::interrupt::check()?;
        let mut dependencies = RecipeDependencies::default();
        if matches!(entry.formula.operation, Operation::ImplementationChoice) {
            dependencies.choices.push(*cell);
        } else {
            let (key, inputs) = recipe_inputs(&entry);
            let mut keys = BTreeSet::new();
            let mut choices = BTreeSet::new();
            if let Some(key) = key {
                // Keep the original application. Only a selected
                // implementation tells us whether its inputs are needed.
                keys.insert(key);
                dependencies.keys.push(key);
            }
            for input in inputs.rev() {
                let nested = self.recipe_dependencies(&input)?;
                dependencies.keys.extend(nested.keys.iter().copied().filter(|id| keys.insert(*id)));
                dependencies.choices.extend(nested.choices.iter().copied().filter(|id| choices.insert(*id)));
            }
        }
        Ok(entry.queries().recipe_dependencies.get_or_init(|| std::sync::Arc::new(dependencies)).clone())
    }

    pub(crate) fn recipe_alternatives(&self, cell: &CellId) -> Result<Vec<CellId>> {
        let entry = self.require_cell(cell)?;
        if !matches!(entry.formula.operation, Operation::ImplementationChoice) {
            return Err("expected a choice of physical implementations".into());
        }
        let alternatives = recipe_inputs(&entry).1.collect::<Vec<_>>();
        if alternatives.is_empty() || alternatives.len() != entry.formula.inputs.len() {
            return Err("physical choice requires a nonempty list of implementation cells".into());
        }
        Ok(alternatives)
    }

    // Revalidate the exact whole-domain key or its original leaf proof.
    // In both cases inverse_inputs checks the entire chain for totality.
    fn resolved_inverse_inputs(&self, scope: &Recovery, function: CellId) -> Result<Vec<CellId>> {
        let inputs = self.inverse_inputs(function)?;
        if inputs.as_slice() != [function] {
            let metric = self.physical_declared_metric(&function)?;
            if scope.lookups.iter().any(|lookup| lookup.key == metric) {
                return Ok(vec![function]);
            }
        }
        Ok(inputs)
    }

    fn physical_recovery_lookups(
        &self,
        scope: &Recovery,
        mut pending: Vec<CellId>,
    ) -> Result<Vec<KeyRead>> {
        let mut seen = BTreeSet::new();
        let mut lookups = Vec::new();
        while let Some(cell) = pending.pop() {
            if !seen.insert(cell) {
                continue;
            }
            let entry = self.require_cell(&cell)?;
            match &entry.formula.operation {
                Operation::ImplementationRead(key) => {
                    if !scope.sources.values().any(|source| source == key) {
                        return Err("recovery reads a table outside its implementation".into());
                    }
                }
                Operation::ImplementationColumn(_) | Operation::ImplementationSlot(_) => {
                    if let Some(CellInput::Cell(read)) = entry.formula.inputs.first() {
                        pending.push(*read);
                    }
                }
                Operation::SourceField { .. } => {
                    return Err("a table inverse reads only its rows: logical properties of other sets are not physical inputs".into());
                }
                _ => {}
            }
            let (key, inputs) = recipe_inputs(&entry);
            if let Some(function) = key {
                lookups.extend(self.resolved_inverse_inputs(scope, function)?.into_iter().map(KeyRead));
            }
            pending.extend(inputs);
        }
        Ok(lookups)
    }

    fn physical_validate_lookups(
        &self,
        scope: &Recovery,
        lookups: Vec<KeyRead>,
        max_lag: Option<u64>,
        available: &impl Fn(&str) -> Result<bool>,
        active: &mut BTreeSet<(String, CellId)>,
        validated: &mut BTreeSet<(String, CellId)>,
    ) -> Result<RecoveryCheck> {
        let mut check = RecoveryCheck::default();
        for KeyRead(function) in lookups {
            crate::interrupt::check()?;
            let selected = match self.inverse_binding(scope, &function, max_lag, available) {
                Ok(selected) => selected,
                Err(error) if error.invalidates_command() => return Err(error),
                Err(error) => {
                    // Name the missing premise at its use site, only on a failure.
                    for field in scope.reads.iter().flat_map(|read| &read.fields) {
                        let Some(cell) = &field.cell else { continue };
                        for key in &self.recipe_dependencies(&cell.cell(self)?)?.keys {
                            if self.resolved_inverse_inputs(scope, *key)?.contains(&function) {
                                return Err(format!("{}: {error}", field.subject).into());
                            }
                        }
                    }
                    return Err(error);
                }
            };
            check.dependencies.insert(selected.binding.to_owned());
            let request = (selected.binding.to_owned(), function);
            if validated.contains(&request) {
                continue;
            }
            if !active.insert(request.clone()) {
                return Err("cycle in physical implementation without a terminal read".into());
            }
            let lookups = self.physical_recovery_lookups(selected.recovery, selected.cells)?;
            let nested = self.physical_validate_lookups(
                selected.recovery,
                lookups,
                max_lag,
                available,
                active,
                validated,
            )?;
            active.remove(&request);
            validated.insert(request);
            check.dependencies.extend(nested.dependencies);
        }
        Ok(check)
    }

    fn recovery_cells(&self, recovery: &Recovery) -> Result<Vec<CellId>> {
        let mut cells = Vec::new();
        for read in &recovery.reads {
            cells.push(read.population.cell(self)?);
            for field in &read.fields {
                if let Some(cell) = &field.cell {
                    cells.push(cell.cell(self)?);
                }
            }
        }
        Ok(cells)
    }

    pub(crate) fn physical_validate_recovery_inputs(&self, recovery: &Recovery) -> Result<()> {
        self.require_sources(recovery, recovery.role.max_lag())
    }

    pub(crate) fn physical_validate_recovery(
        &self,
        _binding: &str,
        recovery: &Recovery,
        available: impl Fn(&str) -> Result<bool>,
    ) -> Result<RecoveryCheck> {
        let functions = self.physical_recovery_lookups(recovery, self.recovery_cells(recovery)?)?;
        // A query can read an independent field even if another field needs
        // a key with no implementation. Only a requirement promises all fields.
        if recovery.is_automatic() {
            return Ok(RecoveryCheck::default());
        }
        self.physical_validate_lookups(
            recovery,
            functions,
            recovery.role.max_lag(),
            &available,
            &mut BTreeSet::new(),
            &mut BTreeSet::new(),
        )
    }

    pub(crate) fn physical_validate_columns(&self, recovery: &Recovery) -> Result<()> {
        let target = columns(self, &recovery.target_selection.cell(self)?)?;
        // An empty identity without a fact value: a single-fact (Unit) set.
        if !recovery.is_fact_value() && !recovery.identity.is_empty() {
            let identity = target
                .iter()
                .find(|(name, _)| name == &recovery.identity)
                .ok_or("selected inverse identity metric is absent from target view")?;
            let fact = matches!(self.require_result(&identity.1)?.value, Value::Set { .. });
            if !fact && self.invertibility(&identity.1)?.is_none() {
                return Err(
                    "identity must explicitly select a declared invertible nonnull metric".into(),
                );
            }
        }
        // Validate every alternative, even when it shares a read and field
        // with another one. Build the index once for the whole target view.
        let mut fields = BTreeMap::<&str, Vec<_>>::new();
        for read in &recovery.reads {
            for field in &read.fields {
                if let Some(cell) = &field.cell {
                    fields.entry(&field.field).or_default().push((read.kind, cell.cell(self)?));
                }
            }
        }
        for (name, cell) in target {
            let Some(recipes) = fields.get(name.as_str()) else {
                if recovery.is_automatic() && name != recovery.identity {
                    continue;
                }
                return Err(format!("recovery is missing promised property {name}").into());
            };
            // The fact of a union of bases, recovered through its branch keys.
            if matches!(self.require_result(&cell)?.value, Value::Set { .. }) {
                continue;
            }
            for (kind, source) in recipes {
                self.validate_recipe_type(recovery, &name, &cell, *kind, source)?;
            }
        }
        Ok(())
    }

    /// derive_partition proves coverage and constructs one outer CASE arm per
    /// part. Only its final NULL is unreachable. Each arm still has to meet
    /// the promise, including any nested CASE or tuple.
    fn trusted_partition(
        &self,
        source: &CellId,
        parts: usize,
        target: &Type,
        null: &Type,
    ) -> Result<bool> {
        let source = self.require_cell(source)?;
        let [_, arms @ .., CellInput::Cell(default)] = source.formula.inputs.as_slice() else {
            return Ok(false);
        };
        if !matches!(source.formula.operation, Operation::Case)
            || parts == 0
            || arms.len() != 2 * parts
            || !matches!(
                self.require_cell(default)?.formula.operation,
                Operation::Literal(Datum::Null)
            )
        {
            return Ok(false);
        }
        for arm in arms.chunks_exact(2) {
            let CellInput::Cell(value) = &arm[1] else {
                return Ok(false);
            };
            let valid = match &self.require_cell(value)?.result.r#type {
                StaticType::Literal(dtype) => dtype.subtype(target)?,
                _ => self.trusted_recovered(value, target, null, 0)?,
            };
            if !valid {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Every recipe recovers a value of the promised property's type.
    fn validate_recipe_type(
        &self,
        recovery: &Recovery,
        name: &str,
        cell: &CellId,
        kind: ReadKind,
        source: &CellId,
    ) -> Result<()> {
        let (target, actual) = (self.require_result(cell)?, self.require_result(source)?);
        let (StaticType::Metric(target), StaticType::Metric(actual)) =
            (target.r#type, actual.r#type)
        else {
            // A failed column definition reports its own cause.
            for value in [target.value, actual.value] {
                if let Value::Error(cause) = value {
                    return Err(cause.into());
                }
            }
            return Err("binding columns must be metrics".into());
        };
        // A dangling stored key of a promised exact composition breaks
        // the trusted contract (reverse-sources.md «Ключ, образ и
        // показ»): the lookup's null does not widen the property type.
        let null = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
        let valid = if kind == ReadKind::Partition {
            actual.result.subtype(&target.result)?
                || self.trusted_partition(source, recovery.parts.len(), &target.result, &null)?
        } else {
            self.trusted_recovered(source, &target.result, &null, 0)?
        };
        if !valid {
            let subject = recovery
                .recipes(name)
                .next()
                .map_or(name.to_owned(), |(_, field)| field.subject.clone());
            return Err(format!(
                "{subject}: восстановленное значение имеет тип {}, а свойство — {}",
                actual.result.presentation()?,
                target.result.presentation()?
            )
            .into());
        }
        Ok(())
    }
}
