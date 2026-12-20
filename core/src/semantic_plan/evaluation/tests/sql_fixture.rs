use super::*;
use crate::semantic_plan::identity::BuiltinKind;
use crate::storage::{
    bindings::{BindingCell, Contract, Recovery, RecoveryRole, Representation, Storage},
    CellName, NameMetadata, NameOwner, NameProvenance, Store,
};

/// The storage a test binds a domain to: a table or literal rows with their
/// columns.
#[derive(serde::Deserialize)]
pub(super) struct Relation {
    identity: Option<String>,
    display: Option<String>,
    #[serde(flatten)]
    plan: Plan,
    #[serde(default)]
    schema: Vec<crate::model::Column>,
}

#[derive(serde::Deserialize)]
#[serde(tag = "tag", rename_all = "snake_case")]
enum Plan {
    Table {
        table: String,
    },
    Values {
        #[serde(default)]
        rows: Vec<BTreeMap<String, crate::datum::Datum>>,
    },
}

fn save(store: &Store, formula: &CellFormula, value: &Completed) -> Result<CellId> {
    let id = store.cell_put(formula)?;
    store.cell_complete(&id, value)?;
    Ok(id)
}

pub(super) fn stage(store: &Store, id: &CellId, cells: &Cells) -> Result<()> {
    if store.formula(id)?.is_none() {
        let (formula, value) = &cells[id];
        for input in &formula.inputs {
            if let CellInput::Cell(input) = input {
                stage(store, input, cells)?;
            }
        }
        save(store, formula, value)?;
    }
    Ok(())
}

fn synthetic(
    store: &Store,
    key: &str,
    value: Value,
    dtype: StaticType,
    inputs: Vec<CellInput>,
) -> Result<CellId> {
    let formula = CellFormula {
        operation: Operation::fixture("sql fixture".into(), Datum::String(key.into())),
        inputs,
    };
    save(store, &formula, &Completed::new(value, dtype)?)
}

fn selection(store: &Store, key: &str, fields: &BTreeMap<String, CellId>) -> Result<CellId> {
    synthetic(
        store,
        key,
        Value::Composition {
            members: fields
                .iter()
                .map(|(name, id)| (name.clone(), *id))
                .collect(),
            constraints: vec![],
        },
        StaticType::Composition(vec![]),
        fields.values().copied().map(CellInput::Cell).collect(),
    )
}

fn named(store: &Store, key: &str, slot: &str, cell: CellId) -> Result<BindingCell> {
    let binding = BindingCell::named(key, slot);
    store.cell_put_name(
        &binding.0,
        &CellName {
            cell,
            source: None,
            metadata: NameMetadata::new(
                NameOwner::from_module("sql_fixture"),
                NameProvenance::Composition,
            ),
        },
    )?;
    Ok(binding)
}

fn decoded_field(
    store: &Store,
    key: &str,
    column: &str,
    read: CellId,
    value: &Completed,
) -> Result<CellId> {
    let Value::Metric(metric) = &value.value else {
        unreachable!()
    };
    let source = Source::Input(read);
    let mut metric = metric.clone();
    metric.source = source.clone();
    metric.expression = Expr::Node(Box::new(Expression {
        meta: Metadata::default(),
        kind: ExpressionKind::Field {
            plan: source,
            name: column.into(),
        },
    }));
    synthetic(
        store,
        key,
        Value::Metric(metric),
        value.r#type.clone(),
        vec![CellInput::Cell(read)],
    )
}

pub(super) fn bind(
    store: &Store,
    cells: &Cells,
    domain: &Type,
    target: CellId,
    binding: Relation,
) -> Result<()> {
    let key = format!("fixture:{}", domain.hash()?);
    let read_key = format!("{key}:read");
    let scope = crate::scope::FileScope { imports: vec![] };
    let owner = NameOwner::from_module("sql_fixture");
    let read = synthetic(
        store,
        &read_key,
        Value::Set {
            plan: SetPlan::Static(domain.clone()),
            source: Some(Source::Read {
                binding: read_key.clone(),
            }),
        },
        StaticType::Set(domain.clone()),
        vec![],
    )?;
    let mut target_fields = BTreeMap::new();
    for (id, (formula, value)) in cells {
        let (Value::Metric(metric), StaticType::Metric(dtype)) = (&value.value, &value.r#type)
        else {
            continue;
        };
        let Expr::Node(expression) = &metric.expression else {
            continue;
        };
        let ExpressionKind::Field { name, .. } = &expression.kind else {
            continue;
        };
        let source = crate::semantic_plan::source::resolve(
            &metric.source,
            formula,
            |id: &CellId| Ok(cells[id].clone()),
        )?;
        if source.nominal_domain() == Some(domain)
            && dtype.domain == *domain
        {
            stage(store, id, cells)?;
            target_fields.insert(name.clone(), *id);
        }
    }
    // A physical read has an internal row separator. Recovery uses a selected
    // invertible metric so null fixture fields remain data, including NULL rows.
    let declared_identity = target_fields.iter().find_map(|(name, id)| {
        matches!(
            cells[id].0.operation,
            Operation::SourceField {
                fixture_identity: true,
                ..
            }
        )
        .then(|| name.clone())
    });
    let identity = declared_identity
        .as_deref()
        .or(binding.identity.as_deref())
        .filter(|name| {
            !binding
                .schema
                .iter()
                .any(|field| field.name == *name && field.nullable)
        })
        .unwrap_or("fixture_id");
    let identity_cell = target_fields.get(identity).copied().filter(|id| {
        matches!(&cells[id].1.value, Value::Metric(metric) if metric.unique && !metric.properties.nullable)
    });
    if identity_cell.is_none() {
        let source = Source::Input(target);
        let result = if matches!(binding.plan, Plan::Values { .. })
            && binding.schema.iter().any(|field| {
                field.name == identity && domain.storage_kind().is_ok_and(|kind| kind == field.kind)
            }) {
            domain.clone()
        } else {
            Type::builtin(BuiltinKind::Number)
        };
        let dtype = MetricType {
            domain: domain.clone(),
            result,
        };
        let metric = MetricPlan {
            shape: crate::model::MetricShape::Scalar,
            source: source.clone(),
            expression: Expr::Node(Box::new(Expression {
                meta: Metadata::default(),
                kind: ExpressionKind::Field {
                    plan: source,
                    name: identity.into(),
                },
            })),
            properties: Properties { nullable: false },
            unique: true,
        };
        let cell = synthetic(
            store,
            &format!("{key}:identity"),
            Value::Metric(metric),
            StaticType::Metric(dtype),
            vec![CellInput::Cell(target)],
        )?;
        target_fields.insert(identity.into(), cell);
    }
    if matches!(binding.plan, Plan::Values { .. }) {
        for field in &binding.schema {
            if target_fields.contains_key(&field.name) {
                continue;
            }
            let source = Source::Input(target);
            let dtype = MetricType {
                domain: domain.clone(),
                result: domain.clone(),
            };
            let metric = MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source: source.clone(),
                expression: Expr::Node(Box::new(Expression {
                    meta: Metadata::default(),
                    kind: ExpressionKind::Field {
                        plan: source,
                        name: field.name.clone(),
                    },
                })),
                properties: Properties {
                    nullable: field.nullable,
                },
                unique: false,
            };
            let cell = synthetic(
                store,
                &format!("{key}:field:{}", field.name),
                Value::Metric(metric),
                StaticType::Metric(dtype),
                vec![CellInput::Cell(target)],
            )?;
            target_fields.insert(field.name.clone(), cell);
        }
    }
    if let Some(name) = &binding.display {
        let body = target_fields[name];
        let formula = CellFormula {
            operation: Operation::DisplayFormula,
            inputs: vec![CellInput::Cell(target), CellInput::Cell(body)],
        };
        let label = Evaluator::new(&store.sdk_types())?.evaluate(&formula, store.fetch())?;
        let cell = save(store, &formula, &label)?;
        let key = store
            .cell_dimension_domain(&target)?
            .expect("fixture display dimension")
            .key()?;
        store.cell_put_name(
            &crate::storage::CellNameKey::Project(crate::storage::ProjectName::DisplayValue(key)),
            &CellName {
                cell,
                source: None,
                metadata: NameMetadata::new(owner.clone(), NameProvenance::Composition),
            },
        )?;
    }
    let mut decoded = BTreeMap::new();
    let mut represented = BTreeMap::new();
    for (name, cell) in &target_fields {
        let actual = binding.schema.iter().find(|field| field.name == *name);
        let column = actual
            .and_then(|field| field.physical.as_ref())
            .map_or(name.as_str(), String::as_str);
        let value = store.require_result(cell)?;
        let id = decoded_field(store, &format!("{read_key}:{name}"), column, read, &value)?;
        represented.insert(column.to_owned(), id);
        decoded.insert(name.clone(), id);
    }
    let storage = match binding.plan {
        Plan::Table { table } => {
            let (database, table) = table.split_once('.').unwrap();
            Storage::Table(crate::storage::bindings::TableStorage {
                database: database.into(),
                table: table.into(),
                key: None,
                json: Default::default(),
            })
        }
        Plan::Values { rows } => {
            let rows = rows
                .into_iter()
                .enumerate()
                .map(|(index, row)| {
                    let mut output = BTreeMap::new();
                    for (name, value) in row {
                        use crate::datum::Datum;
                        use crate::datum::Datum as L;
                        let value = match value {
                            Datum::Null => L::Null,
                            Datum::String(value) => L::String(value),
                            Datum::Boolean(value) => L::Boolean(value),
                            Datum::Integer(_) | Datum::Unsigned(_) | Datum::Number(_) => {
                                L::Number(value.as_f64().unwrap())
                            }
                            other => panic!("unsupported test fixture cell {other}"),
                        };
                        output.insert(name, value);
                    }
                    output
                        .entry(identity.to_owned())
                        .or_insert(crate::datum::Datum::Unsigned(index as u64 + 1));
                    output
                })
                .collect();
            Storage::Finite { rows }
        }
    };
    let target_selection = selection(store, &format!("{key}:target"), &target_fields)?;
    let mut fields = Vec::new();
    for (name, cell) in &decoded {
        fields.push(crate::storage::bindings::FieldDerivation {
            field: name.clone(),
            subject: name.clone(),
            rule: "direct read".into(),
            source: Some("rows".into()),
            columns: vec![],
            premises: vec![],
            keys: vec![],
            cell: Some(named(store, &key, &format!("field:{name}"), *cell)?),
        });
    }
    let represented_selection = selection(store, &format!("{read_key}:represented"), &represented)?;
    store.stage_physical_binding(
        &read_key,
        target,
        Contract::Representation(Representation {
            domain: named(store, &read_key, "domain", target)?,
            selection: named(store, &read_key, "selection", represented_selection)?,
            row: None,
            slots: None,
            optional: false,
            max_lag: None,
            fill: Default::default(),
            scope: scope.clone(),
            storage,
            name: "fixture.rows".into(),
            unused: vec![],
            row_inverse: vec![],
        }),
        owner.clone(),
        None,
    )?;
    store.stage_physical_binding(
        &key,
        target,
        Contract::Recovery(Recovery {
            role: RecoveryRole::Automatic,
            target: named(store, &key, "target", target)?,
            target_selection: named(store, &key, "target_selection", target_selection)?,
            target_view: scope.clone(),
            identity: identity.into(),
            fact_value: vec![],
            reads: vec![crate::storage::bindings::RecoveryRead {
                source: "rows".into(),
                binding: read_key.clone(),
                kind: crate::storage::bindings::ReadKind::Whole,
                population: named(store, &key, "population", read)?,
                fields,
            }],
            sources: [("rows".into(), read_key)].into(),
            tables: vec![],
            lookups: vec![],
            parts: vec![],
            discriminator: None,
            stored: vec![],
        }),
        owner,
        None,
    )
}

pub(super) fn dimension(
    cells: &Cells,
    entry: &CellId,
    name: &str,
    mut binding: impl FnMut(&CellId, &Type) -> Relation,
) -> Result<crate::sql::CompiledQuery> {
    let store = Store::memory()?;
    stage(&store, entry, cells)?;
    let mut domains = BTreeMap::new();
    for (id, (formula, value)) in cells {
        if store.formula(id)?.is_none() {
            continue;
        }
        match &value.value {
            Value::Set {
                source: Some(Source::Nominal { domain }),
                ..
            }
            | Value::Metric(MetricPlan {
                source: Source::Nominal { domain },
                ..
            }) => {
                if *domain != Type::builtin(BuiltinKind::Unit) {
                    domains.entry(domain.hash()?).or_insert((id, domain));
                }
            }
            Value::Set {
                plan: SetPlan::Static(domain),
                source: None,
            } if matches!(&formula.operation, Operation::Fixture(crate::storage::test_support::FixtureOperation(kind, _)) if kind == "finite binding") =>
            {
                domains.entry(domain.hash()?).or_insert((id, domain));
            }
            _ => (),
        }
    }
    for (id, domain) in domains.into_values() {
        let target = if matches!(&cells[id].1.value, Value::Set { .. }) {
            *id
        } else {
            synthetic(
                &store,
                &format!("target:{id}"),
                Value::Set {
                    plan: SetPlan::Static(domain.clone()),
                    source: Some(Source::Nominal {
                        domain: domain.clone(),
                    }),
                },
                StaticType::Set(domain.clone()),
                vec![],
            )?
        };
        bind(&store, cells, domain, target, binding(id, domain))?;
    }
    let (formula, value) = &cells[entry];
    match (&value.value, &value.r#type) {
        (Value::Set { .. }, _) => crate::sql::planner::compile_metrics(&store, entry, vec![]),
        (Value::Metric(plan), StaticType::Metric(dtype)) => {
            let domain = if matches!(plan.source, Source::Unit) {
                Type::builtin(BuiltinKind::Unit)
            } else {
                dtype.domain.clone()
            };
            let population = synthetic(
                &store,
                &format!("population:{entry}"),
                Value::Set {
                    plan: SetPlan::Static(domain.clone()),
                    source: Some(plan.source.clone()),
                },
                StaticType::Set(domain),
                formula.inputs.clone(),
            )?;
            crate::sql::planner::compile_metrics(&store, &population, vec![(name.into(), *entry)])
        }
        _ => panic!("expected a dimension or metric for SQL"),
    }
}

#[test]
fn live_projection_shares_the_carried_key_across_scopes_and_tracks_explicit_display() -> Result<()> {
    use crate::interrupt::{WorkCounters, WorkKind};
    use crate::read_model::{DisplayRequest, DisplayTarget, SavedDisplayScope};
    use crate::storage::{CellNameKey, ProjectName};

    let (types, item) = setup();
    let mut cells = Cells::new();
    let root = domain(&mut cells, &item);
    application::field(
        &mut cells,
        &root,
        &item,
        &types["Number"],
        "serial",
        true,
        false,
    );
    let label = application::field(
        &mut cells,
        &root,
        &item,
        &types["String"],
        "label",
        false,
        false,
    );
    let db = Store::memory()?;
    stage(&db, &root, &cells)?;
    bind(
        &db,
        &cells,
        &item,
        root,
        serde_json::from_value(json!({
            "tag": "table", "table": "demo.items", "identity": "serial"
        }))
        .unwrap(),
    )?;
    let publish = |key, cell| {
        db.cell_put_name(
            &key,
            &CellName {
                cell,
                source: None,
                metadata: NameMetadata::fixture("fixture", None, None),
            },
        )
    };
    let scope = crate::scope::FileScope {
        imports: vec![crate::scope::Import {
            namespace: "demo".into(),
            views: vec![],
        }],
    };
    let view = db.save_cell(
        CellFormula {
            operation: Operation::Scope(scope.clone()),
            inputs: vec![],
        },
        Completed::new(Value::Scope(scope), StaticType::Scope)?,
    )?;
    publish(CellNameKey::FileScope("report.lua".into()), view)?;
    publish(CellNameKey::object("demo", "Item"), root)?;
    // Even a stale visible display name cannot change the reference key.
    publish(CellNameKey::metric("demo", "id", root), label)?;
    db.commit()?;
    let first = db.published()?;
    let plans = crate::sql::planner::PlanCache::default();
    let query = |snapshot: &crate::storage::PublishedRevision, path: &str| -> Result<_> {
        let store = Store::reader(snapshot)?;
        let reader = crate::Engine::for_store(store.clone());
        reader.with(|| {
            // Return the same nominal dimension without visible columns
            // from readers that import different metrics.
            let request = DisplayRequest {
                max_lag: None,
                selector: DisplayTarget::Name {
                    saved: typeql_protocol::protocol::SavedAddress {
                        cell: root.to_string(),
                        namespace: "demo".into(),
                        name: "Item".into(),
                        domain: None,
                    },
                },
                scope: Some(SavedDisplayScope {
                    path: Some(path.into()),
                    namespace: Some("empty".into()),
                    views: None,
                }),
            };
            let output = crate::dimension_display::compile(&store, &plans, request, None)?;
            assert_eq!(output.inspection.columns.len(), 1);
            assert_eq!(output.inspection.columns[0].name, "_value");
            Ok(output.query)
        })
    };
    let initial = query(&first, "report.lua")?;
    assert!(initial.sql.contains("serial"), "{}", initial.sql);
    assert!(!initial.sql.contains("label"));
    let counters = WorkCounters::default();
    let _guard = counters.enter();
    assert_eq!(query(&first, "report.lua")?.sql, initial.sql);
    assert_eq!(counters.count(WorkKind::TemporaryEvaluations), 0);
    assert_eq!(counters.count(WorkKind::TemporaryRetainedHits), 0);
    assert_eq!(counters.count(WorkKind::SqlPlanHits), 1);
    assert_eq!(query(&first, "hidden.lua")?.sql, initial.sql);
    assert_eq!(counters.count(WorkKind::SqlPlanHits), 2);

    db.begin()?;
    let formula = CellFormula {
        operation: Operation::DisplayFormula,
        inputs: vec![CellInput::Cell(root), CellInput::Cell(label)],
    };
    let display = db.save_cell(
        formula.clone(),
        Evaluator::new(&types)?.evaluate(&formula, db.fetch())?,
    )?;
    let key = db.cell_dimension_domain(&root)?.unwrap().key()?;
    publish(
        CellNameKey::Project(ProjectName::DisplayValue(key)),
        display,
    )?;
    db.commit()?;
    let next = db.published()?;
    let changed = query(&next, "hidden.lua")?;
    assert_ne!(initial.sql, changed.sql);
    assert!(changed.sql.contains("label"));
    assert_eq!(query(&next, "hidden.lua")?.sql, changed.sql);
    assert_eq!(query(&first, "report.lua")?.sql, initial.sql);
    assert_eq!(counters.count(WorkKind::TemporaryEvaluations), 0);
    assert_eq!(counters.count(WorkKind::SqlPlanHits), 4);
    Ok(())
}
