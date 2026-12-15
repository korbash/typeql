//! Data tests by the declarations of the model (docs/data-validation.md):
//! the list of trusted statements about each published table, read only from
//! its storage records, and for each statement with a query the SQL that
//! returns its violators. Building ordinary queries does not depend on it.
use crate::semantic_plan::{identity::BuiltinKind, values::StaticType, Type};
use crate::sql::fact_predicate::{self, FactCheck, FactCheckKind};
use crate::storage::bindings::{
    declared_type, physical_columns,
    row_key::{requires_unit, unit_domain, RowKey, RowKeyRule},
    BindingKind, Contract, Representation, Storage,
};
use crate::storage::{cell_operation::Operation, CellId, Store};
use crate::CoreError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

pub(crate) mod batch;
mod crosschecks;
mod derived;
pub(crate) mod equations;
mod evidence;
#[cfg(test)]
pub(crate) mod failures;
mod history;
mod scoped;

type Result<T> = std::result::Result<T, CoreError>;

/// One trusted statement about one table and how it is tested.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct DataTest {
    /// The address: the kind, the published name of the table and the column.
    pub id: String,
    /// Stable semantic identity, independent of source positions and rendered SQL.
    pub fingerprint: String,
    pub check: String,
    /// The published name of the table, `namespace.name`.
    pub table: String,
    pub storage: TestStorage,
    /// Physical columns the statement is about.
    pub columns: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    pub premises: Vec<String>,
    /// What the statement says and what a violator is.
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<TestOrigin>,
    /// `query`, `no_evidence` or `static`.
    pub outcome: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sql: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub result_columns: Vec<crate::sql::ResultColumn>,
    /// Why the query of a statement with outcome `query` was not built.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct TestStorage {
    pub database: String,
    pub table: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct TestOrigin {
    pub path: String,
    pub line: u64,
}

/// The rows a test reads: the facts of one table.
pub(crate) struct TestRelation<'a> {
    pub binding: &'a str,
    pub representation: &'a Representation,
    pub row_key: RowKey,
    pub equations: Vec<crate::storage::bindings::equations::Equation>,
    /// Rule 7 conditions of this publication alone.
    pub conditions: Vec<CellId>,
    /// Physical columns with their declared types.
    pub columns: BTreeMap<String, Type>,
    /// Physical names of the row key.
    pub key: Vec<String>,
    /// State assertions on this publication, including those for which no
    /// independent evidence is available. Populated only for table tests.
    pub fact_checks: Vec<Arc<FactCheck>>,
}

/// The relation a test returns over the facts of its table.
pub(crate) enum TestQuery {
    /// Values of `columns` that several facts carry, with their count;
    /// NULL is ignored where `nonnull` (an injective property).
    Repeated { columns: Vec<String>, nonnull: bool },
    /// The number of facts when it is not one.
    NotOne,
    /// Rows that pass the condition on rows with a NULL key.
    NullKey { column: String },
    /// Facts with NULL in `column`: their key.
    Null { column: String },
    /// Facts whose non-null value of `column` lies outside `declared`.
    OutsideType { column: String, declared: Type },
    /// State membership only. A pair of snapshots cannot witness an edge.
    OutsideGraph {
        column: String,
        vertices: Vec<String>,
    },
    /// State of a version or conditional field, before any masking.
    Fact(Arc<FactCheck>),
}

impl FactCheck {
    /// Include the independent operands in both the semantic fingerprint
    /// and the diagnostic. A change to a condition changes the field cell
    /// even if the physical schema and the broad result type stay the same.
    pub(crate) fn checked_columns(&self) -> impl Iterator<Item = &String> {
        self.inputs.iter().chain(
            self.source
                .iter()
                .filter(move |name| !self.inputs.contains(name)),
        )
    }
}

/// Only the admitted physical states belong to a snapshot's contract.
/// Graphs include sink vertices and are ordered by the declaration map.
fn graph_vertices(table: &Representation) -> BTreeMap<&str, Vec<&str>> {
    use crate::refresh::{Fill, Mutation};
    let Fill::Changes(changes) = &table.fill else {
        return BTreeMap::new();
    };
    changes
        .mutable
        .iter()
        .filter_map(|(name, rule)| match rule {
            Mutation::Graph(graph) => {
                Some((name.as_str(), graph.keys().map(String::as_str).collect()))
            }
            Mutation::Any => None,
        })
        .collect()
}

const QUERY: &str = "query";
const NO_EVIDENCE: &str = "no_evidence";
const STATIC: &str = "static";

/// Every test of every published table and catalog, sorted by address.
pub(crate) fn data_tests(store: &Store) -> Result<Vec<DataTest>> {
    let mut tests = Vec::new();
    for (key, binding, cause) in store.bindings_with_causes(BindingKind::Table)? {
        let Contract::Representation(representation) = binding.contract else {
            continue;
        };
        match cause {
            None => table_tests(store, &key, &representation, &mut tests, None)?,
            // An invalid table is listed with its cause, as `typeql schema`
            // lists it: its tests have no query.
            Some(cause) if cause.invalidates_data_test() => return Err(cause),
            Some(cause) => tests.push(invalid_table(store, &key, &representation, cause)?),
        }
    }
    for (key, binding) in store.published_bindings(BindingKind::Catalog)? {
        let Contract::Representation(representation) = binding.contract else {
            continue;
        };
        tests.push(DataTest {
            id: format!("row_key:{}", representation.name),
            fingerprint: fingerprint(&(
                "row_key",
                &key,
                &representation.storage,
                representation.domain.cell(store)?,
            ))?,
            check: "row_key".into(),
            table: representation.name.clone(),
            storage: TestStorage {
                database: "catalog".into(),
                table: representation.name.clone(),
            },
            columns: vec![],
            subject: None,
            premises: vec![],
            description: "Строки каталога записаны в модели и проверены при сборке.".into(),
            origin: origin(store, &key)?,
            outcome: STATIC.into(),
            reason: Some("tq.catalog: данные в модели, тестов данных нет".into()),
            sql: None,
            result_columns: vec![],
            error: None,
        });
    }
    tests.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(tests)
}

/// The statement about an invalid table: its row key, without a query.
fn invalid_table(
    store: &Store,
    binding: &str,
    representation: &Representation,
    cause: CoreError,
) -> Result<DataTest> {
    let (database, table) = representation.storage.table().unwrap_or_default();
    let name = if representation.name.is_empty() {
        format!("{database}.{table}")
    } else {
        representation.name.clone()
    };
    Ok(DataTest {
        id: format!("row_key:{name}"),
        fingerprint: fingerprint(&("row_key", binding, &representation.storage))?,
        check: "row_key".into(),
        table: name,
        storage: TestStorage {
            database: database.into(),
            table: table.into(),
        },
        columns: vec![],
        subject: None,
        premises: vec![],
        description: "Таблица не принята моделью: её утверждения не построены.".into(),
        origin: origin(store, binding)?,
        outcome: QUERY.into(),
        reason: None,
        sql: None,
        result_columns: vec![],
        error: Some(cause.to_string()),
    })
}

pub(crate) fn fingerprint(inputs: &impl Serialize) -> Result<String> {
    crate::contract_fingerprint::data_test_v1(inputs)
}

/// Where the table is declared.
fn origin(store: &Store, binding: &str) -> Result<Option<TestOrigin>> {
    use crate::storage::{CellNameKey, ProjectName};
    let name = store.cell_get_name(&CellNameKey::Project(ProjectName::Binding(binding.into())))?;
    Ok(name.and_then(|name| {
        name.metadata.definition().map(|place| TestOrigin {
            path: store.canonical_file_path(&place.path),
            line: place.line,
        })
    }))
}

/// How a test reads a column.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReadAs {
    /// A scalar column with the carrier of its values (`String` for
    /// `tq.String(T)`, `Number` for `Integer`, the primitive of a literal):
    /// its membership in the declared type is checked by `x:is(T)`.
    Carrier,
    /// A column of facts, read with its declared type: its value is shown as
    /// the fact.
    Declared,
    /// A column of tuples, Unit or values of several kinds: only its
    /// presence and equality are tested, so its stored value is read as it
    /// is, never decoded.
    Opaque,
}

/// The type a test reads a column with, NULL included, and how.
pub(crate) fn untrusted_type(declared: &Type) -> Result<(Type, ReadAs)> {
    let null = Type::builtin(BuiltinKind::Null);
    let clean = declared.without_null(&null)?;
    let alternatives = match clean.logical_node() {
        Some(crate::sets::Node::Union { parts }) => parts.clone(),
        _ => vec![clean.clone()],
    };
    let tuple = tuple_or_unit(&clean);
    if !tuple && clean.nominal_roots().is_some() {
        return Ok((declared.union(&null)?, ReadAs::Declared));
    }
    let mut opaque = tuple || clean.is_empty()?;
    for alternative in &alternatives {
        opaque |= alternative.display_scalar_kind(None)?.is_none();
    }
    if opaque {
        return Ok((
            Type::builtin(BuiltinKind::String).union(&null)?,
            ReadAs::Opaque,
        ));
    }
    use crate::storage_kind::StorageKind;
    let mut widened = null.clone();
    for alternative in alternatives {
        let carrier = match alternative.storage_kind()? {
            StorageKind::String => Type::builtin(BuiltinKind::String),
            StorageKind::Number => Type::builtin(BuiltinKind::Number),
            StorageKind::Boolean => Type::builtin(BuiltinKind::Bool),
            _ => alternative,
        };
        widened = widened.union(&carrier)?;
    }
    // Values of several kinds are decoded by the read per kind (`TYPEOF`):
    // a value of a kind outside them would read as NULL.
    if crate::scalar::ScalarKind::logical(&widened)? == crate::scalar::ScalarKind::Variant {
        return Ok((
            Type::builtin(BuiltinKind::String).union(&null)?,
            ReadAs::Opaque,
        ));
    }
    Ok((widened, ReadAs::Carrier))
}

/// Whether a type has tuples or Unit among its values.
fn tuple_or_unit(dtype: &Type) -> bool {
    let alternatives = match dtype.logical_node() {
        Some(crate::sets::Node::Union { parts }) => parts.clone(),
        _ => vec![dtype.clone()],
    };
    dtype.has_product_type() || alternatives.iter().any(Type::is_unit_carrier)
}

/// What the type of a column says about a non-null value that its carrier
/// does not (membership, the check of `x:is(T)`): `Ok(true)` when there is
/// something to check, or why a value not read as a scalar is not checked.
fn value_check(store: &Store, declared: &Type) -> Result<std::result::Result<bool, String>> {
    let (widened, read) = untrusted_type(declared)?;
    let null = Type::builtin(BuiltinKind::Null);
    let clean = declared.without_null(&null)?;
    match read {
        ReadAs::Carrier => {}
        // A reference to a fact is the test `reference` (§2.2).
        ReadAs::Declared => return Ok(Ok(false)),
        ReadAs::Opaque if tuple_or_unit(&clean) => {
            return Ok(Err(format!(
                "значение типа {} (кортеж или Unit) читается как хранится, без разбора по ролям: принадлежность типу по колонке не проверяется",
                clean.presentation()?
            )))
        }
        ReadAs::Opaque => {
            return Ok(Err(format!(
                "колонка смешанного вида ({}): чтение различает вид значения по TYPEOF только среди видов типа, значение другого вида (например DOUBLE при виде Number) читается как NULL; тест типа на таком чтении терял бы нарушителей, поэтому колонка читается как хранится и принадлежность типу не проверяется",
                clean.presentation()?
            )))
        }
    }
    let check = crate::membership::symbolic(
        &widened.without_null(&null)?,
        &declared.without_null(&null)?,
        &store.sdk_types(),
        false,
    )?;
    Ok(Ok(!matches!(
        check,
        crate::membership::Check::Constant(true)
    )))
}

impl<'a> TestRelation<'a> {
    pub(crate) fn scalar_key(&self) -> Option<&String> {
        self.row_key.is_scalar().then(|| &self.key[0])
    }

    pub(crate) fn new(
        store: &Store,
        binding: &'a str,
        representation: &'a Representation,
    ) -> Result<Self> {
        let row_key = store.row_key(binding)?.ok_or("a table has a row key")?;
        let columns = physical_columns(store, representation)?
            .into_iter()
            .map(|(name, cell)| Ok((name, declared_type(store, &cell)?)))
            .collect::<Result<_>>()?;
        Self::from_columns(store, binding, representation, columns, &row_key)
    }

    fn from_columns(
        store: &Store,
        binding: &'a str,
        representation: &'a Representation,
        columns: BTreeMap<String, Type>,
        row_key: &RowKey,
    ) -> Result<Self> {
        let domain = representation.domain.cell(store)?;
        let (conditions, _) =
            crate::module_graph::derivation::row_conditions(store, representation, &domain)?;
        let key = row_key
            .parts
            .iter()
            .map(|part| part.column.clone())
            .collect::<Vec<_>>();

        Ok(Self {
            binding,
            representation,
            row_key: row_key.clone(),
            equations: representation.equations(store)?,
            conditions,
            columns,
            key,
            fact_checks: Vec::new(),
        })
    }
}

fn table_tests(
    store: &Store,
    binding: &str,
    representation: &Representation,
    tests: &mut Vec<DataTest>,
    mut batch: Option<&mut batch::Batch>,
) -> Result<()> {
    let Storage::Table {
        database,
        table,
        key: explicit,
    } = &representation.storage
    else {
        return Ok(());
    };
    let name = if representation.name.is_empty() {
        format!("{database}.{table}")
    } else {
        representation.name.clone()
    };
    let null = Type::builtin(BuiltinKind::Null);
    let row_key: RowKey = store.row_key(binding)?.ok_or("a table has a row key")?;
    let mut columns = BTreeMap::new();
    let physical = physical_columns(store, representation)?
        .into_iter()
        .collect::<BTreeMap<_, _>>();
    for (column, cell) in &physical {
        columns.insert(column.clone(), declared_type(store, cell)?);
    }
    let domain = representation.domain.cell(store)?;
    let mut relation =
        TestRelation::from_columns(store, binding, representation, columns, &row_key)?;
    relation.fact_checks = fact_predicate::checks(store, &relation)?
        .into_iter()
        .map(Arc::new)
        .collect();
    let mut stored = BTreeMap::new();
    for equation in &relation.equations {
        if let Some(column) = &equation.column {
            stored.entry(column.clone()).or_insert(equation.target);
        }
    }
    let subject_of = |column: &str| -> Result<Option<String>> {
        match stored.get(column) {
            Some(cell) => crate::module_graph::metric_name(store, cell).map(Some),
            None => Ok(None),
        }
    };
    let key = &relation.key;
    let mut row_premises = Vec::new();
    if !relation.conditions.is_empty() {
        row_premises.push(if representation.row_inverse.is_empty() {
            format!("{name}: строки выведены из фильтра хранимого множества")
        } else {
            format!("{name}: строки заданы with_inverse")
        });
    }
    // Key roles and conditions define the checked population. Column
    // declaration order, diagnostic locations and SQL aliases have no role.
    let key_roles = row_key
        .parts
        .iter()
        .map(|part| {
            (
                &part.column,
                &part.role,
                part.metric,
                physical.get(&part.column),
            )
        })
        .collect::<Vec<_>>();
    let condition_slots = if relation.conditions.is_empty() {
        None
    } else {
        Some((
            relation
                .equations
                .iter()
                .map(|eq| (&eq.label, eq.target))
                .collect::<BTreeMap<_, _>>(),
            relation
                .equations
                .iter()
                .filter_map(|eq| eq.expression.map(|id| (&eq.label, id)))
                .collect::<BTreeMap<_, _>>(),
        ))
    };
    let scope = fingerprint(&(
        binding,
        database,
        table,
        domain,
        representation.optional,
        row_key.rule.name(),
        key_roles,
        &relation.conditions,
        condition_slots,
    ))?;
    // Older checks on a reduced key could omit a legitimate NULL role.
    // Supersede only those observations, keeping other proofs reusable.
    let scope = match &row_key.fixed {
        Some(fixed) => fingerprint(&(&scope, fixed))?,
        None => scope,
    };
    let origin = origin(store, binding)?;
    let (domain_name, single_row) = match store.require_result(&domain)?.r#type {
        StaticType::Set(dtype) => (Some(dtype.presentation()?), unit_domain(&dtype)?),
        _ => (None, false),
    };
    // A statement with a query, or with the reason it has no evidence.
    let mut queries = Vec::new();
    let mut missing = Vec::new();
    let mut push = |check: &str,
                    column: Option<&str>,
                    columns: Vec<String>,
                    subject: Option<String>,
                    mut premises: Vec<String>,
                    description: String,
                    query: std::result::Result<TestQuery, String>|
     -> Result<()> {
        premises.extend(row_premises.iter().cloned());
        let id = match column {
            Some(column) => format!("{check}:{name}:{column}"),
            None => format!("{check}:{name}"),
        };
        let cells = columns
            .iter()
            .map(|name| (name, physical.get(name), stored.get(name)))
            .collect::<Vec<_>>();
        let mut test = DataTest {
            fingerprint: match &query {
                _ if matches!(check, "fact_version" | "when") => {
                    // A full binding has its own expression and can share
                    // columns with other slots. Bind every participating
                    // equation, including a constant with no physical inputs.
                    let equations = relation
                        .equations
                        .iter()
                        .filter(|eq| {
                            Some(eq.label.as_str()) == column
                                || eq.columns.is_empty()
                                || columns.iter().any(|name| eq.columns.contains(name))
                        })
                        .map(|eq| (&eq.label, (eq.target, eq.expression)))
                        .collect::<BTreeMap<_, _>>();
                    fingerprint(&(check, column, &scope, cells, equations))?
                }
                Ok(TestQuery::Repeated { columns, .. }) if columns.is_empty() => {
                    fingerprint(&(check, &scope, cells, "at_most_one"))?
                }
                Ok(TestQuery::OutsideGraph { vertices, .. }) => {
                    fingerprint(&(check, &scope, cells, vertices))?
                }
                _ => fingerprint(&(check, &scope, cells))?,
            },
            id,
            check: check.into(),
            table: name.clone(),
            storage: TestStorage {
                database: database.clone(),
                table: table.clone(),
            },
            columns,
            subject,
            premises,
            description,
            origin: origin.clone(),
            outcome: QUERY.into(),
            reason: None,
            sql: None,
            result_columns: vec![],
            error: None,
        };
        let mut parameters = vec![];
        match query {
            Err(reason) => {
                test.outcome = NO_EVIDENCE.into();
                test.reason = Some(reason);
            }
            Ok(query) => match crate::sql::data_tests::compile(
                store,
                &relation,
                &query,
                batch.as_deref().map(|b| &b.previous),
            ) {
                Ok(compiled) => {
                    if batch.is_some() {
                        queries.push((test.fingerprint.clone(), query));
                    }
                    parameters = compiled.parameters;
                    test.sql = Some(compiled.sql);
                    test.result_columns = compiled.result_columns;
                }
                Err(CoreError::UnavailableReference(reason)) => {
                    test.outcome = NO_EVIDENCE.into();
                    test.reason = Some(reason);
                }
                Err(error) => test.error = Some(error.data_test_reason()?),
            },
        }
        if check == "when" && representation.optional {
            // Retain the identity and key layout for a separate, two-input
            // check. A passing physical scan says nothing about absent rows.
            let mut template = test.clone();
            template.sql = None;
            template.result_columns.truncate(key.len());
            let field = relation
                .fact_checks
                .iter()
                .find(|f| f.kind == FactCheckKind::When && Some(f.column.as_str()) == column)
                .ok_or_else(|| CoreError::Internal("missing optional field check".into()))?;
            missing.push((field.clone(), template));
            test.description
                .push_str(" Проверяются существующие строки optional.");
        }
        if let Some(batch) = batch.as_deref_mut() {
            batch.test(test, parameters)?;
        } else {
            tests.push(test);
        }
        Ok(())
    };
    // The row key: no two facts share it; a table of one fact has one row.
    let mut premises = Vec::new();
    for premise in &row_key.premises {
        premises.push(store.premise_text(premise)?);
    }
    if explicit.is_some() {
        premises.push(format!("{name}: явный key"));
    }
    if single_row {
        // An explicit key has its own uniqueness check. Its distinct values
        // cannot justify storing two rows of the sole possible fact.
        let check = if key.is_empty() {
            "row_key"
        } else {
            "unit_cardinality"
        };
        let (description, query) = if !representation.optional && requires_unit(store, &domain)? {
            (
                "Таблица множества с одним фактом хранит ровно одну строку-факт. Нарушитель — число строк-фактов, если оно не равно одному.",
                TestQuery::NotOne,
            )
        } else {
            (
                "Для подмножества Unit допустимо не более одной строки-факта. При повторе проверка возвращает число строк-фактов.",
                TestQuery::Repeated { columns: vec![], nonnull: false },
            )
        };
        push(
            check,
            None,
            vec![],
            domain_name.clone(),
            vec![],
            description.into(),
            Ok(query),
        )?;
    }
    if row_key.rule != RowKeyRule::SingleRow {
        push(
            "row_key",
            None,
            key.clone(),
            domain_name.clone(),
            premises,
            format!(
                "Ключ строки ({}) не повторяется у строк-фактов. Нарушитель — значение ключа, которое несут две и более строки-факта, и число таких строк; кортеж с NULL-компонентом — значение.",
                row_key.rule.name()
            ),
            Ok(TestQuery::Repeated { columns: key.clone(), nonnull: false }),
        )?;
    }
    // A row whose whole scalar key is NULL gives no fact.
    if let Some(column) = relation.scalar_key() {
        push(
            "fact_key",
            None,
            vec![column.clone()],
            domain_name.clone(),
            vec![],
            "Каждая строка, прошедшая условие на строки, — факт. Нарушитель — такая строка с NULL в ключе. Семантика запросов не меняется: строка с пустым ключом по-прежнему не даёт факта, и обычный запрос её не читает; тест лишь делает эту потерю видимой. Законные строки без ключа автор исключает условием t:with_inverse.".into(),
            Ok(TestQuery::NullKey { column: column.clone() }),
        )?;
    }
    for check in &relation.fact_checks {
        let column = check.column.clone();
        let equation = relation
            .equations
            .iter()
            .find(|eq| eq.label == column)
            .ok_or_else(|| CoreError::Internal(format!("missing fact contract slot {column}")))?;
        let location = match &equation.column {
            Some(column) => format!("колонка {column}"),
            None => format!("привязка [{}]", check.source.join(", ")),
        };
        let (kind, description) = match check.kind {
            FactCheckKind::Version => (
                "fact_version",
                format!("Колонка {column} должна содержать положительную целую версию факта из объявленного типа."),
            ),
            FactCheckKind::When if check.reason.is_some() => (
                "when",
                format!("Условие when определяет допустимость значения. Проверяемая привязка — {location}."),
            ),
            FactCheckKind::When => {
                let inside = if check.required {
                    "обязательна"
                } else {
                    "может быть NULL"
                };
                (
                    "when",
                    format!("При истинном условии when {location} {inside}, а непустое значение должно принадлежать объявленному типу. При false или NULL в условии допускается только NULL."),
                )
            }
        };
        let columns = check.checked_columns().cloned().collect();
        let query = match &check.reason {
            Some(reason) => Err(reason.clone()),
            None => Ok(TestQuery::Fact(check.clone())),
        };
        push(
            kind,
            Some(&column),
            columns,
            Some(crate::module_graph::metric_name(store, &equation.target)?),
            vec![],
            description,
            query,
        )?;
    }
    let vertices = graph_vertices(representation);
    for (column, declared) in &relation.columns {
        if representation.unused.contains(column) {
            continue;
        }
        // A row with a NULL single key is no fact: `fact_key` sees it.
        if declared.disjoint(&null)? && relation.scalar_key() != Some(column) {
            push(
                "not_null",
                Some(column),
                vec![column.clone()],
                subject_of(column)?,
                vec![],
                format!(
                    "Колонка {column} объявлена без NULL ({}). Нарушитель — строка-факт с NULL в колонке: её ключ строки.",
                    declared.presentation()?
                ),
                Ok(TestQuery::Null { column: column.clone() }),
            )?;
        }
        // Graphs require exactly non-null String at publication. The usual
        // not_null check above remains independent of the vertex list.
        if let Some(allowed) = vertices.get(column.as_str()) {
            push(
                "value_type",
                Some(column),
                vec![column.clone()],
                subject_of(column)?,
                vec![],
                format!("Непустое значение колонки {column} принадлежит вершинам графа {allowed:?}. Нарушитель — ключ строки и значение вне графа."),
                Ok(TestQuery::OutsideGraph {
                    column: column.clone(),
                    vertices: allowed.iter().map(|s| (*s).to_owned()).collect(),
                }),
            )?;
            continue;
        }
        let shown = declared.without_null(&null)?.presentation()?;
        let description = format!(
            "Непустое значение колонки {column} принадлежит её типу {shown}. Нарушитель — строка-факт со значением вне типа: ключ строки и значение."
        );
        match value_check(store, declared)? {
            Ok(false) => {}
            Ok(true) => push(
                "value_type",
                Some(column),
                vec![column.clone()],
                subject_of(column)?,
                vec![],
                description,
                Ok(TestQuery::OutsideType {
                    column: column.clone(),
                    declared: declared.clone(),
                }),
            )?,
            Err(reason) => push(
                "value_type",
                Some(column),
                vec![column.clone()],
                subject_of(column)?,
                vec![],
                description,
                Err(reason),
            )?,
        }
    }
    // A declared injective property stored by a slot of one column. A
    // component of a composite row key is not unique by the key.
    for (column, cell) in &stored {
        if key.as_slice() == [column.clone()] || !relation.columns.contains_key(column) {
            continue;
        }
        let crate::semantic_plan::values::Value::Metric(plan) = store.require_result(cell)?.value
        else {
            continue;
        };
        if !plan.unique {
            continue;
        }
        let subject = subject_of(column)?;
        push(
            "unique",
            Some(column),
            vec![column.clone()],
            subject.clone(),
            subject.iter().map(|subject| format!("{subject}: inverse = true")).collect(),
            format!(
                "Свойство{} объявлено с inverse = true: его непустое значение несёт один факт. Нарушитель — значение колонки {column}, которое несут два и более факта, и их число.",
                subject.as_ref().map(|subject| format!(" {subject}")).unwrap_or_default()
            ),
            Ok(TestQuery::Repeated { columns: vec![column.clone()], nonnull: true }),
        )?;
    }
    if !missing.is_empty() {
        crosschecks::optional_conditions(store, &relation, missing, tests, batch.as_deref_mut())?;
    }
    if let Some(batch) = batch {
        crate::sql::data_tests::summaries(store, &relation, queries, batch)?;
    } else {
        history::list(store, &relation, tests)?;
    }
    Ok(())
}
