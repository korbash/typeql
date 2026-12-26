use super::*;
use serde_json::json;

fn literal(db: &Store, value: u64) -> CellId {
    let formula = Formula {
        operation: crate::storage::cell_operation::Operation::fixture(
            "storage-fixture".into(),
            crate::storage::cell_operation::Datum::from(json!(value)),
        ),
        inputs: vec![],
    };
    db.save_cell(formula, super::test_result(json!(value)))
        .unwrap()
}
fn candidate(cell: &CellId) -> Name {
    Name {
        cell: cell.clone(),
        source: None,
        metadata: NameMetadata::fixture("fixture", None, None),
    }
}

#[test]
fn cell_work_counts_row_operations_across_reload_and_collection() -> Result<()> {
    use crate::interrupt::{WorkCounters, WorkKind::*};

    let db = Store::memory()?;
    let work = WorkCounters::default();
    let _scope = work.enter();
    let counts = || {
        [FormulaReads, ResultReads, FormulaWrites, ResultWrites].map(|kind| work.count(kind))
    };
    let id = literal(&db, 1);
    assert_eq!(literal(&db, 1), id);
    assert_eq!(counts(), [0, 0, 1, 1]);
    db.load_cells()?;
    assert!(db.formula(&id)?.is_some());
    assert!(db.result(&id)?.is_some());
    assert_eq!(counts(), [1, 1, 1, 1]);
    db.cell_collect_garbage()?;
    assert!(db.result(&id)?.is_none());
    assert_eq!(counts(), [1, 1, 2, 2]);
    Ok(())
}

#[test]
fn nested_plan_records_missing_names_for_each_reader_snapshot() -> Result<()> {
    let db = Store::memory()?;
    let publish = || -> Result<_> {
        db.commit()?;
        db.begin()?;
        Store::reader(&db.published()?)
    };
    let before = publish()?;
    let key = NameKey::object("shop", "Deals");
    let read = |store: &Store| store.cell_get_name(&key);
    let (missing, inner) = Manifest::capture(&before, || read(&before))?;
    assert!(missing.is_none());
    let inner = inner.unwrap();
    assert!(inner.valid(&before)?);
    let (_, outer) = Manifest::capture(&before, || -> Result<()> {
        assert!(!inner.valid(&before)?);
        let (value, nested) = Manifest::capture(&before, || read(&before))?;
        assert!(value.is_none() && nested.is_none());
        Ok(())
    })?;
    let outer = outer.unwrap();
    let value = candidate(&literal(&db, 1));
    db.cell_put_name(&NameKey::object("shop", "Other"), &value)?;
    let unrelated = publish()?;
    assert!(outer.valid(&unrelated)?);
    db.cell_put_name(&key, &value)?;
    let present = publish()?;
    assert!(!outer.valid(&present)?);
    assert!(outer.valid(&before)?);
    let (_, bound) = Manifest::capture(&present, || read(&present))?;
    let bound = bound.unwrap();
    db.cell_delete_name(&key)?;
    let removed = publish()?;
    assert!(outer.valid(&removed)?);
    assert!(!bound.valid(&removed)?);
    assert!(bound.valid(&present)?);
    assert!(!outer.valid(&present)?);
    Ok(())
}

fn path() -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "typeql-binary-{}-{}.redb",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

#[test]
fn conflicting_claims_survive_reopen_and_withdrawing_either_restores_the_other() -> Result<()> {
    let metric = NameKey::metric("shop", "price", CellId::fixture("Deal"));
    let object = NameKey::object("shop", "Deal");
    for (key, withdraw_first) in [(&metric, true), (&metric, false), (&object, true), (&object, false)] {
        let path = path();
        let parked = NameKey::Project(ProjectName::Parked {
            module: "b".into(),
            key: Box::new(key.clone()),
        });
        assert!(parked.subscriptions().any(|affected| &affected == key));
        let mut definitions = BTreeMap::new();
        {
            let db = Store::open(&path)?;
            // Register before there is a single reader, in reverse owner order.
            for (module, value) in [("b", 20), ("a", 10)] {
                let cell = literal(&db, value);
                definitions.insert(module, cell);
                let site = DeclarationLocation { path: format!("{module}.lua"), line: 3 };
                let metadata = NameMetadata::fixture(module, Some(site), None);
                db.cell_put_name(key, &Name { cell, source: None, metadata })?;
            }
            assert!(db.published_name(key)?.is_none());
            assert_eq!(db.cell_diagnostic_names(Some("b"))?.len(), 1);
            db.commit()?;
        }
        {
            let db = Store::open(&path)?;
            let check_conflict = || -> Result<()> {
                assert!(db.published_name(key)?.is_none());
                assert_eq!(db.cell_get_name(key)?.unwrap().cell, definitions["a"]);
                assert_eq!(db.cell_get_name(&parked)?.unwrap().cell, definitions["b"]);
                let cause = db.cell_selector_bindings(key)?[0].cell;
                assert!(db.cell_error(&cause)?.unwrap().as_str().contains("duplicate export"));
                if key.domain().is_some() {
                    let group = NameKey::MetricFamily { namespace: "shop".into(), name: "price".into() };
                    assert_eq!(db.cell_selector_bindings(&group)?[0].cell, cause);
                    assert_eq!(db.metric_validation_bindings(&group)?[0].cell, definitions["a"]);
                }
                Ok(())
            };
            check_conflict()?;
            let removed = if withdraw_first { key } else { &parked };
            let survivor = definitions[if withdraw_first { "b" } else { "a" }];
            let restore = || -> Result<()> {
                db.cell_delete_name(removed)?;
                let mut changed = BTreeSet::from([removed.clone()]);
                changed.extend(removed.subscriptions());
                db.cell_substitute(
                    BTreeMap::new(),
                    &changed,
                    |_, _| panic!("the remaining declaration has no readers"),
                    |_, _| panic!("promotion requires no evaluation"),
                )?;
                assert_eq!(db.published_name(key)?.unwrap().cell, survivor);
                assert_eq!(db.cell_selector_bindings(key)?[0].cell, survivor);
                assert!(db.cell_diagnostic_names(Some("b"))?.is_empty());
                Ok(())
            };
            restore()?;
            db.abort()?;
            db.begin()?;
            check_conflict()?;
            restore()?;
            db.commit()?;
            drop(db);
            let reopened = Store::open(&path)?;
            assert_eq!(reopened.published_name(key)?.unwrap().cell, survivor);
            assert!(reopened.cell_get_name(&parked)?.is_none());
            reopened.abort()?;
        }
        std::fs::remove_file(path).unwrap();
    }
    Ok(())
}

#[test]
fn family_objects_and_states_share_one_registration_verdict() -> Result<()> {
    let family = NameKey::Project(ProjectName::Family("shop.X".into()));
    let objects = NameKey::Project(ProjectName::FamilyObjects("shop.X".into()));
    let families = NameKey::Project(ProjectName::Families);
    for (order, removed) in [
        (["a", "z"], "a"), (["a", "z"], "z"),
        (["z", "a"], "a"), (["z", "a"], "z"),
    ] {
        let db = Store::memory()?;
        let mut expected = BTreeMap::new();
        for module in order {
            let metadata = NameMetadata::new(
                NameOwner::from_module(module),
                NameProvenance::LocalValidation(DeclarationLocation {
                    path: format!("{module}.lua"),
                    line: 2,
                }),
            );
            let base = if module == "a" { 1 } else { 3 };
            for (key, value) in [(&family, base), (&objects, base + 1)] {
                let cell = literal(&db, value);
                expected.insert((module, key), cell);
                db.cell_put_name(key, &Name { cell, source: None, metadata: metadata.clone() })?;
            }
        }
        let diagnostics = db.cell_diagnostic_names(None)?;
        assert_eq!(diagnostics.len(), 1);
        for key in [&family, &objects] {
            assert_eq!(db.cell_get_name(key)?.unwrap().metadata.owner(), "a");
            assert!(db.published_name(key)?.is_none());
            assert_eq!(db.cell_selector_bindings(key)?[0].cell, diagnostics[0].1.cell);
        }
        assert_eq!(db.cell_selector_bindings(&families)?[0].cell, diagnostics[0].1.cell);
        db.commit()?;
        db.begin()?;
        let mut changed = BTreeSet::new();
        for key in [&family, &objects] {
            let address = if removed == "a" {
                key.clone()
            } else {
                NameKey::Project(ProjectName::Parked {
                    module: removed.into(),
                    key: Box::new(key.clone()),
                })
            };
            db.cell_delete_name(&address)?;
            changed.extend(address.subscriptions());
            changed.insert(address);
        }
        db.cell_substitute(
            BTreeMap::new(),
            &changed,
            |_, _| panic!("the remaining family already has a descriptor"),
            |_, _| panic!("promotion requires no evaluation"),
        )?;
        let survivor = if removed == "a" { "z" } else { "a" };
        for key in [&family, &objects] {
            let selected = db.published_name(key)?.unwrap();
            assert_eq!(selected.metadata.owner(), survivor);
            assert_eq!(selected.cell, expected[&(survivor, key)]);
        }
        assert_eq!(db.cell_selector_bindings(&families)?[0].cell, expected[&(survivor, &family)]);
        assert!(db.cell_diagnostic_names(None)?.is_empty());
        db.abort()?;
    }
    Ok(())
}

#[test]
fn a_family_verdict_reselects_a_metric_alias_even_when_its_exact_row_is_unchanged() -> Result<()> {
    use crate::error::{SemanticError, SemanticErrorKind};
    use crate::semantic_plan::{evaluation::Evaluator, values::{Completed, StaticType, Value}};
    let db = Store::memory()?;
    let key = NameKey::metric("shop", "price", CellId::fixture("Deal"));
    let group = key.registration_group().unwrap();
    let object = NameKey::object("report", "total");
    let target = literal(&db, 1);
    db.cell_put_name(&key, &candidate(&target))?;
    let mut alias = candidate(&target);
    alias.source = Some(key.clone());
    db.cell_put_name(&object, &alias)?;
    assert_eq!(db.name_users(&group)?, vec![User::Name {
        key: object.clone(),
        declared_by: "fixture".into(),
    }]);
    let verdict = NameKey::MetricValidation {
        module: "fixture".into(),
        namespace: "shop".into(),
        name: Some("price".into()),
    };
    let cause = SemanticError::new(
        SemanticErrorKind::MetricFamily("price".into()),
        "incompatible metric domains shop.price".into(),
    );
    let error = db.save_cell(
        Formula { operation: operation::Operation::Error(cause.message.clone()), inputs: vec![] },
        Completed::new(Value::Error(cause), StaticType::Error)?,
    )?;
    let wave = || -> Result<()> {
        let mut evaluator = Evaluator::new(&db.sdk_types())?;
        db.cell_substitute(
            BTreeMap::new(),
            &BTreeSet::from([verdict.clone()]),
            |formula, _| Ok(evaluator.select_decision(formula, db.names(), db.fetch())?.formula),
            |_, _| panic!("the alias reuses the selected definition"),
        )?;
        assert_eq!(db.cell_get_name(&key)?.unwrap().cell, target);
        Ok(())
    };
    db.cell_put_name(&verdict, &candidate(&error))?;
    wave()?;
    assert!(db.published_name(&key)?.is_none());
    assert!(db.published_name(&object)?.is_none());
    assert_eq!(db.cell_get_name(&object)?.unwrap().cell, error);
    db.cell_delete_name(&verdict)?;
    wave()?;
    assert_eq!(db.published_name(&object)?.unwrap().cell, target);
    Ok(())
}

#[test]
fn name_keys_survive_the_builder_codec_in_scopes_and_conflicts() {
    use crate::semantic_plan::evaluation::{NameConflict, SelectionCondition};
    use operation::{Member, Operation};

    let namespace = NameNamespace("sales".into());
    let columns = NameNamespace("decoder".into());
    let scope = CellId::fixture("scope");
    let keys = vec![
        NameKey::object(namespace.clone(), "orders"),
        NameKey::metric(namespace.clone(), "amount", CellId::fixture("exact-domain")),
        NameKey::metric(columns.clone(), "amount", CellId::fixture("decoder-domain")),
        NameKey::Include {
            namespace: namespace.clone(),
            view: scope,
        },
        NameKey::MetricFamily {
            namespace: namespace.clone(),
            name: "amount".into(),
        },
        NameKey::NamespaceMembers {
            namespace: columns.clone(),
        },
        NameKey::FileScope("demo.lua".into()),
        NameKey::QualifiedScope,
        NameKey::Diagnostic {
            module: "demo".into(),
            name: "problem".into(),
        },
        NameKey::MetricValidation {
            module: "demo".into(),
            namespace: namespace.clone(),
            name: None,
        },
        NameKey::MetricValidation {
            module: "demo".into(),
            namespace,
            name: Some("amount".into()),
        },
        NameKey::Project(ProjectName::Namespace("sales".into())),
        NameKey::Project(ProjectName::DefaultNamespace("demo.lua".into())),
        NameKey::Project(ProjectName::Binding("decoder".into())),
        NameKey::Project(ProjectName::BindingInput {
            binding: "decoder".into(),
            slot: "selection".into(),
        }),
        NameKey::Project(ProjectName::ModuleReturn("demo".into())),
        NameKey::Project(ProjectName::CallOutput {
            call: "factory".into(),
            name: "amount".into(),
        }),
        NameKey::Project(ProjectName::Composition(scope)),
    ];
    let scopes = Operation::Scope(crate::scope::FileScope {
        imports: vec![crate::scope::Import {
            namespace: columns,
            views: Vec::new(),
        }],
    });
    let conflict = Operation::Member(Member {
        condition: Some(SelectionCondition::RejectedNameConflict {
            conflicts: vec![NameConflict {
                name: "ambiguous".into(),
                bindings: keys.clone(),
            }],
        }),
        ..Default::default()
    });
    for operation in [scopes, conflict] {
        let formula = Formula {
            operation,
            inputs: keys.iter().cloned().map(Input::Name).collect(),
        };
        let target = Formula { operation: formula.operation.clone(), inputs: vec![] };
        let address = target.id().unwrap();
        let bytes = expressions::expression(address, &formula, &[]).unwrap();
        let restored = read_expression(&bytes, |key| (*key == address).then_some(&target)).unwrap();
        assert_eq!(restored, (address, formula, vec![]));
        assert!(read_expression(&bytes, |_| None).is_err());
    }

    let exact_address = json!({"kind":"metric","value":{"namespace":"sales","name":"amount","domain":CellId::fixture("exact-domain")}});
    assert_eq!(serde_json::to_value(&keys[1]).unwrap(), exact_address);
    assert_eq!(
        serde_json::from_value::<NameKey>(exact_address).unwrap(),
        keys[1]
    );
}

#[test]
fn binary_graph_reopens_with_exact_alias_owners_and_compact_rows() {
    let path = path();
    let cell;
    let key = NameKey::metric("имя/😀", "x", CellId::fixture("exact-domain"));
    {
        let db = Store::open(&path).unwrap();
        cell = literal(&db, 1);
        db.cell_put_name(&key, &candidate(&cell)).unwrap();
        let mut alias = candidate(&cell);
        alias.source = Some(key.clone());
        alias.metadata = alias
            .metadata
            .with_owner(NameOwner::from_module("alias-owner"));
        db.cell_bind("aliases", "x", &alias).unwrap();
        db.commit().unwrap();
        let database = db.database.borrow();
        let tx = database.as_ref().unwrap().begin_read().unwrap();
        let formulas = tx.open_table(CELLS).unwrap();
        let bytes = formulas.get(&cell.0).unwrap().unwrap();
        assert_eq!(
            bytes.value()[0],
            0x92,
            "formula envelope has the typed operation and positional inputs"
        );
        assert!(formulas.get(&cell.0).unwrap().is_some());
        assert!(matches!(
            tx.open_table(TableDefinition::<&str, &[u8]>::new("cells.names")),
            Err(redb::TableError::TableDoesNotExist(_))
        ));
        let names = tx.open_table(CELL_NAMES).unwrap();
        let row = names
            .get(key.storage_key().unwrap().as_slice())
            .unwrap()
            .unwrap();
        assert_eq!(
            &row.value()[..3],
            &[0x93, 0xc4, 32],
            "candidate starts with a binary CellId"
        );
    }
    {
        let db = Store::open(&path).unwrap();
        let alias = db.cell_name("aliases", "x").unwrap().unwrap();
        assert_eq!(alias.source, Some(key.clone()));
        assert_eq!(alias.cell, cell);
        assert_eq!(db.cell_refcount(&cell).unwrap(), 2);
        assert_eq!(db.cell_users(&cell).unwrap().len(), 2);
        assert_eq!(
            db.name_users(&key).unwrap(),
            vec![User::Name {
                key: NameKey::object("aliases", "x"),
                declared_by: "alias-owner".into()
            }]
        );
        assert_eq!(
            test_value(&db.require_result(&cell).unwrap().value),
            json!(1)
        );
        assert_eq!(db.stats().write_transactions, 0);
        db.abort().unwrap();
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn saved_and_reloaded_read_sources_share_the_same_recipe() -> Result<()> {
    use crate::interrupt::{cancel_after, WorkCounters, WorkKind};
    use crate::semantic_plan::{
        identity::BuiltinKind, source,
        values::{Completed, SetPlan, Source, StaticType, Value},
        Expr, Type,
    };
    use std::sync::atomic::{AtomicBool, Ordering};

    let db = Store::memory()?;
    let dtype = Type::builtin(BuiltinKind::Number);
    let save = |label: &str, inputs, source| db.save_cell(
        Formula {
            operation: operation::Operation::fixture(label.into(), operation::Datum::Null),
            inputs,
        },
        Completed::new(
            Value::Set { plan: SetPlan::Static(dtype.clone()), source: Some(source) },
            StaticType::Set(dtype.clone()),
        )?,
    );
    let read = save("read", vec![], Source::Read { binding: "table".into() })?;
    let filtered = save("filter", vec![Input::Cell(read)], Source::Filter {
        input: Box::new(Source::Input(read)),
        predicate: Expr::Node(Box::new(crate::formula::Expression {
            meta: Default::default(),
            kind: crate::formula::ExpressionKind::Literal { value: true.into() },
        })),
        proof: None,
    })?;
    let work = WorkCounters::default();
    let _guard = work.enter();
    let get = |id| source::for_cell(&id, &mut db.fetch());
    let saved = get(filtered)?;
    let read_key = get(read)?.address().to_owned();
    assert_eq!(saved.terminal_read(), Some(("table", read_key.as_str())));
    assert_ne!(saved.address(), read_key);
    assert_eq!(work.count(WorkKind::SourceRecipes), 0);
    let flag = Arc::new(AtomicBool::new(true));
    crate::interrupt::install(flag.clone());
    let cancelled = get(filtered);
    let input = source::resolve(&Source::Input(read), &db.require_cell(&filtered)?.formula, db.fetch());
    flag.store(false, Ordering::Release);
    for result in [cancelled, input] {
        assert!(matches!(result, Err(crate::CoreError::Limit(message)) if message == crate::interrupt::CANCELLED));
    }
    let input = source::resolve(&Source::Input(read), &db.require_cell(&filtered)?.formula, db.fetch())?;
    assert_eq!(input.address(), read_key);
    assert!(source::resolve(&Source::Input(read), &db.require_cell(&read)?.formula, db.fetch()).is_err());
    db.load_cells()?;
    assert!(cancel_after(0, || get(filtered)).is_err());
    assert!(db.require_cell(&filtered)?.source.get().is_none());
    assert_eq!(get(filtered)?.address(), saved.address());
    assert_eq!(get(filtered)?.terminal_read(), Some(("table", read_key.as_str())));
    assert_eq!(get(read)?.terminal_read(), Some(("table", read_key.as_str())));
    assert_eq!(work.count(WorkKind::SourceRecipes), 2);
    Ok(())
}

#[test]
fn metric_properties_reopen_lazily_and_retry_after_interruption() -> Result<()> {
    use crate::interrupt::{cancel_after, WorkCounters, WorkKind, CANCELLED};
    use crate::semantic_plan::{
        identity::BuiltinKind, source,
        values::{Completed, MetricPlan, MetricType, Source, StaticType, Value},
        Expr, Type,
    };
    use crate::{invertibility, semantic_plan::subject};
    use std::sync::atomic::{AtomicBool, Ordering};

    let path = path();
    let db = Store::open(&path)?;
    let dtype = Type::builtin(BuiltinKind::Number);
    let id = db.save_cell(
        Formula { operation: operation::Operation::Formula { unique: true }, inputs: vec![] },
        Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source: Source::Nominal { domain: dtype.clone() },
                expression: Expr::Node(Box::new(crate::formula::Expression {
                    meta: Default::default(),
                    kind: crate::formula::ExpressionKind::Field {
                        plan: Source::Nominal { domain: dtype.clone() },
                        name: crate::model::FACT_IDENTITY.into(),
                    },
                })),
                properties: crate::metric_properties::Properties { nullable: false },
                unique: true,
            }),
            StaticType::Metric(MetricType { domain: dtype.clone(), result: dtype }),
        )?,
    )?;
    db.cell_bind("fixtures", "metric", &candidate(&id))?;
    let read = |db: &Store| -> Result<_> {
        Ok((
            source::for_cell(&id, &mut db.fetch())?.address().to_owned(),
            invertibility::invertibility(&id, &mut db.fetch())?,
            subject::term(&id, &mut db.fetch())?,
        ))
    };
    let work = WorkCounters::default();
    let counts = || [
        work.count(WorkKind::SourceRecipes),
        work.count(WorkKind::InvertibilityProofs),
        work.count(WorkKind::RecoveryTerms),
    ];
    let _guard = work.enter();
    let saved = read(&db)?;
    assert!(saved.1.is_some());
    assert_eq!(counts(), [0; 3]);
    db.commit()?;
    drop(db);

    let db = Store::open(&path)?;
    let cell = db.require_cell(&id)?;
    let prepare = || [
        source::cell_source(&cell, &mut db.fetch()).map(drop),
        invertibility::prepare(&id, &cell, &mut db.fetch()),
        subject::prepare(&id, &cell, &mut db.fetch()),
    ];
    let cancelled = || {
        let flag = Arc::new(AtomicBool::new(true));
        crate::interrupt::install(flag.clone());
        let results = prepare();
        flag.store(false, Ordering::Release);
        for result in results {
            assert!(matches!(result, Err(crate::CoreError::Limit(message)) if message == CANCELLED));
        }
    };
    cancelled();
    for result in cancel_after(0, prepare) {
        assert!(matches!(result, Err(crate::CoreError::Limit(_))));
    }
    assert!(cell.source.get().is_none());
    assert!(cell.inverse.get().is_none());
    assert!(cell.subject.get().is_none());
    assert_eq!(read(&db)?, saved);
    assert_eq!(counts(), [1; 3]);
    cancelled();
    assert_eq!(cancel_after(0, || read(&db))?, saved);
    assert_eq!(counts(), [1; 3]);
    drop(db);
    std::fs::remove_file(path).unwrap();
    Ok(())
}

#[test]
fn recovery_selectors_follow_drafts_rollback_and_cold_reopen() -> Result<()> {
    use crate::semantic_plan::{
        identity::BuiltinKind,
        values::{Completed, SetPlan, Source, StaticType, Value},
        Type,
    };
    use crate::storage::bindings::{BindingCell, BindingKind, Contract, Recovery, RecoveryRole};

    let path = path();
    let success = NameKey::Project(ProjectName::Binding("success".into()));
    let failed = NameKey::Project(ProjectName::Binding("failed".into()));
    let dtype = Type::builtin(BuiltinKind::Number);
    let population = Source::Nominal {
        domain: dtype.clone(),
    }
    .population_key()?;
    let origin = NameOwner::from_module("fixture");
    let slot = BindingCell::named("success", "target");
    let selected = Recovery {
        role: RecoveryRole::Automatic,
        target: slot.clone(),
        target_selection: slot.clone(),
        target_view: Default::default(),
        identity: "id".into(),
        fact_value: Vec::new(),
        reads: Vec::new(),
        parts: Vec::new(),
        discriminator: None,
        sources: Default::default(),
        tables: Vec::new(),
        lookups: Vec::new(),
        stored: Vec::new(),
    };
    {
        let db = Store::open(&path)?;
        let target = db.save_cell(
            Formula {
                operation: operation::Operation::fixture(
                    "recovery target".into(),
                    operation::Datum::Null,
                ),
                inputs: Vec::new(),
            },
            Completed::new(
                Value::Set {
                    plan: SetPlan::Static(dtype.clone()),
                    source: None,
                },
                StaticType::Set(dtype),
            )?,
        )?;
        let failure = literal(&db, 9);
        let cause = db.save_cell(
            Formula {
                operation: operation::Operation::Error("forwarded failure".into()),
                inputs: vec![Input::Cell(target), Input::Cell(failure)],
            },
            Completed::new(Value::Error("forwarded failure".into()), StaticType::Error)?,
        )?;
        db.physical_input("success", "target", target, origin.clone())?;
        db.cell_names_begin();
        db.cell_put_name(
            &failed,
            &Name {
                cell: cause,
                source: None,
                metadata: NameMetadata::new(
                    origin.clone(),
                    NameProvenance::PhysicalBinding {
                        kind: BindingKind::Recovery,
                        definition: None,
                    },
                ),
            },
        )?;
        db.stage_physical_binding(
            "success",
            target,
            Contract::Recovery(selected.clone()),
            origin,
            None,
        )?;
        assert_eq!(
            db.inspect_recovery(&population)?,
            Some(("success".into(), selected.clone()))
        );
        db.cell_names_finish()?;
        db.commit()?;
    }
    {
        let db = Store::open(&path)?;
        assert_eq!(
            db.inspect_recovery(&population)?,
            Some(("success".into(), selected.clone()))
        );
        db.cell_names_begin();
        db.cell_delete_name(&success)?;
        assert!(db
            .inspect_recovery(&population)
            .unwrap_err()
            .to_string()
            .contains("forwarded failure"));
        db.cell_names_finish()?;
        db.abort()?;
        assert_eq!(
            db.inspect_recovery(&population)?,
            Some(("success".into(), selected))
        );
        db.begin()?;
        let old_revision = Store::reader(&db.published()?)?;
        db.cell_names_begin();
        db.cell_put_name(&success, &db.cell_get_name(&failed)?.unwrap())?;
        assert!(db.physical_binding("success")?.is_none());
        assert!(old_revision.inspect_recovery(&population)?.is_some());
        db.cell_names_finish()?;
        db.commit()?;
    }
    {
        let db = Store::open(&path)?;
        assert!(db
            .inspect_recovery(&population)
            .unwrap_err()
            .to_string()
            .contains("forwarded failure"));
        assert!(db.physical_binding("success")?.is_none());
        db.cell_delete_name(&success)?;
        db.cell_delete_name(&failed)?;
        assert!(db.inspect_recovery(&population)?.is_none());
        db.commit()?;
    }
    {
        let db = Store::open(&path)?;
        assert!(db.inspect_recovery(&population)?.is_none());
    }
    std::fs::remove_file(path).unwrap();
    Ok(())
}

#[test]
fn namespace_and_metric_ranges_separate_prefixes_domains_and_unicode() {
    let db = Store::memory().unwrap();
    assert!("a".parse::<CellId>().is_err());
    assert!(db.result(&CellId::fixture("a")).unwrap().is_none());
    let cell = literal(&db, 1);
    let names = [
        ("", "empty-scope"),
        ("a", "x"),
        ("a", "xy"),
        ("aa", "x"),
        ("a", "x\0d"),
        ("a", "x\0dd"),
        ("a", "xy\0d"),
        ("a", "\u{10ffff}"),
        ("a\u{10ffff}", "x"),
        ("😀", "имя"),
    ];
    for (namespace, name) in names {
        db.cell_bind(namespace, name, &candidate(&cell)).unwrap();
    }
    db.commit().unwrap();
    db.begin().unwrap();
    assert_eq!(db.cell_names().unwrap().len(), names.len());
    assert_eq!(db.cell_members("").unwrap().len(), 1);
    assert_eq!(db.cell_members("a").unwrap().len(), 6);
    assert_eq!(db.cell_members("aa").unwrap().len(), 1);
    assert_eq!(db.cell_members("😀").unwrap()[0].0, "имя");
    let family = NameKey::MetricFamily {
        namespace: "a".into(),
        name: "x".into(),
    };
    assert_eq!(
        db.cell_selector_bindings(&family)
            .unwrap()
            .into_iter()
            .map(|row| row.key)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([
            NameKey::fixture("a", "x\0d"),
            NameKey::fixture("a", "x\0dd")
        ])
    );
    assert!(db.cell_name("a", "x\0missing").unwrap().is_none());
    assert!(db.cell_name("a", "x\0d").unwrap().is_some());
    db.cell_names_begin();
    db.cell_unbind("a", "x\0d").unwrap();
    db.cell_bind("a", "x\0😀", &candidate(&cell)).unwrap();
    assert_eq!(
        db.cell_selector_bindings(&family)
            .unwrap()
            .into_iter()
            .map(|row| row.key)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([
            NameKey::fixture("a", "x\0dd"),
            NameKey::fixture("a", "x\0😀")
        ])
    );
    db.abort().unwrap();
    db.begin().unwrap();
    assert!(db.cell_name("a", "x\0d").unwrap().is_some());
    assert!(db.cell_name("a", "x\0😀").unwrap().is_none());
}

#[test]
fn schema_or_engine_mismatch_preserves_old_key_types_without_decoding_rows() {
    for mismatch in ["named-79", "older", "newer", "semantics", "codec", "engine"] {
        let path = path();
        {
            let db = Store::open(&path).unwrap();
            db.abort().unwrap();
            let database = db.database.borrow();
            let tx = database.as_ref().unwrap().begin_write().unwrap();
            {
                use redb::ReadableTable;
                let mut meta = tx.open_table(META).unwrap();
                let mut project: Project =
                    decode(meta.get("project").unwrap().unwrap().value()).unwrap();
                match mismatch {
                    "named-79" => project.schema_version = 79,
                    "older" => project.schema_version = SCHEMA_VERSION - 1,
                    "newer" => project.schema_version = SCHEMA_VERSION + 1,
                    "semantics" => {
                        project.codec_hash = project.codec_hash.replace(
                            &format!("-semantics-{SEMANTICS_VERSION}"),
                            &format!("-semantics-{}", SEMANTICS_VERSION - 1),
                        );
                        assert_ne!(project.codec_hash, codec_hash());
                    }
                    "codec" => project.codec_hash = "other-storage-codec".into(),
                    _ => project.engine_hash = "other-engine".into(),
                }
                // Schema 79 persisted named fields. No old graph payload may be decoded.
                let bytes = if mismatch == "named-79" {
                    rmp_serde::to_vec_named(&project).unwrap()
                } else {
                    encode(&project).unwrap()
                };
                meta.insert("project", bytes.as_slice())
                    .unwrap();
            }
            tx.delete_table(CELLS).unwrap();
            tx.open_table(TableDefinition::<&str, &[u8]>::new("cells.formulas"))
                .unwrap()
                .insert("hex-key", b"unreadable-row".as_slice())
                .unwrap();
            tx.open_table(TableDefinition::<&str, &[u8]>::new("cells.names"))
                .unwrap()
                .insert("json-key", b"unreadable-row".as_slice())
                .unwrap();
            tx.commit().unwrap();
        }
        let error = Store::open(&path).err().unwrap().to_string();
        assert!(error.contains("new empty database"), "{error}");
        {
            let db = Database::open(&path).unwrap();
            let tx = db.begin_read().unwrap();
            let table = tx.open_table(TableDefinition::<&str, &[u8]>::new("cells.formulas")).unwrap();
            assert_eq!(table.get("hex-key").unwrap().unwrap().value(), b"unreadable-row");
        }
        std::fs::remove_file(&path).unwrap();
        let db = Store::open(&path).unwrap();
        assert!(db.cell_names().unwrap().is_empty());
        let cell = literal(&db, 1);
        db.cell_bind("rebuilt", "x", &candidate(&cell)).unwrap();
        db.commit().unwrap();
        drop(db);
        let db = Store::open(&path).unwrap();
        assert!(db.cell_name("rebuilt", "x").unwrap().is_some());
        db.abort().unwrap();
        drop(db);
        std::fs::remove_file(path).unwrap();
    }
}

#[test]
fn one_declaration_edit_has_ten_record_mutations_without_membership_copies() {
    let db = Store::memory().unwrap();
    let old = literal(&db, 1);
    let untouched = literal(&db, 10);
    db.cell_bind("fixture", "x", &candidate(&old)).unwrap();
    db.cell_bind("fixture", "y", &candidate(&untouched))
        .unwrap();
    db.commit().unwrap();
    db.start_command().unwrap();
    let new = literal(&db, 2);
    db.cell_retarget_candidate(&NameKey::object("fixture", "x"), "fixture", &old, &new)
        .unwrap();
    db.cell_collect_garbage().unwrap();
    db.commit().unwrap();
    let stats = db.stats();
    assert_eq!(stats.writes, 10, "{stats:?}");
    assert_eq!(
        stats.write_tables,
        [
            "cells.formulas",
            "cells.results",
            "cells.users",
            "cells.refcount",
            "names",
            "meta"
        ]
        .into_iter()
        .zip([2, 2, 2, 2, 1, 1])
        .map(|(table, writes)| (table.into(), writes))
        .collect()
    );
    {
        let database = db.database.borrow();
        let tx = database.as_ref().unwrap().begin_read().unwrap();
        use redb::{ReadableDatabase, TableHandle};
        assert!(tx
            .list_tables()
            .unwrap()
            .all(|table| !table.name().starts_with("multimaps.")));
    }
    db.begin().unwrap();
    assert!(db.formula(&old).unwrap().is_none());
    assert_eq!(
        db.cell_name("fixture", "y").unwrap().unwrap().cell,
        untouched
    );
    assert_eq!(db.cell_refcount(&new).unwrap(), 1);
}

#[test]
fn failed_binary_graph_rebuild_keeps_pending_and_published_names_until_retry() {
    let db = Store::memory().unwrap();
    let old = literal(&db, 1);
    db.cell_bind("fixture", "x", &candidate(&old)).unwrap();
    db.commit().unwrap();
    let path = path().with_extension("lua");
    std::fs::write(&path, "return 2\n").unwrap();
    let files = db.saved_files().unwrap();
    files.record(&path, None).unwrap();
    let pending = files.pending().unwrap();
    assert_eq!(pending.len(), 1);
    let key = NameKey::object("fixture", "x");
    db.begin().unwrap();
    let new = literal(&db, 2);
    db.cell_retarget_candidate(&key, "fixture", &old, &new)
        .unwrap();
    db.complete_saved(&pending).unwrap();
    db.cell_collect_garbage().unwrap();
    db.abort().unwrap();
    assert_eq!(files.pending().unwrap(), pending);
    assert_eq!(files.revision().unwrap(), 0);
    db.begin().unwrap();
    assert_eq!(db.cell_name("fixture", "x").unwrap().unwrap().cell, old);
    assert_eq!(db.cell_refcount(&old).unwrap(), 1);
    assert!(db.formula(&new).unwrap().is_none());
    let new = literal(&db, 2);
    db.cell_retarget_candidate(&key, "fixture", &old, &new)
        .unwrap();
    db.complete_saved(&pending).unwrap();
    db.cell_collect_garbage().unwrap();
    db.commit().unwrap();
    assert!(files.pending().unwrap().is_empty());
    assert_eq!(files.revision().unwrap(), 1);
    db.begin().unwrap();
    assert_eq!(db.cell_name("fixture", "x").unwrap().unwrap().cell, new);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn file_scope_is_one_canonical_row_and_keeps_name_subscriptions_on_reopen() {
    let path = path();
    let file = "/canonical-scope.lua";
    let scope_name = NameKey::FileScope(file.into());
    let scope;
    {
        let db = Store::open(&path).unwrap();
        let value = crate::scope::FileScope::default();
        scope = db
            .save_cell(
                Formula {
                    operation: crate::storage::cell_operation::Operation::Scope(value.clone()),
                    inputs: vec![],
                },
                crate::semantic_plan::values::Completed::new(
                    crate::semantic_plan::values::Value::Scope(value),
                    crate::semantic_plan::values::StaticType::Scope,
                )
                .unwrap(),
            )
            .unwrap();
        db.cell_put_name(&NameKey::FileScope(file.into()), &candidate(&scope))
            .unwrap();
        let reader = db
            .save_cell(
                Formula {
                    operation: crate::storage::cell_operation::Operation::fixture(
                        "test".into(),
                        crate::storage::cell_operation::Datum::Integer(0),
                    ),
                    inputs: vec![Input::Name(scope_name.clone())],
                },
                super::test_result(json!(0)),
            )
            .unwrap();
        db.cell_bind("fixture", "reader", &candidate(&reader))
            .unwrap();
        db.commit().unwrap();
        let database = db.database.borrow();
        let tx = database.as_ref().unwrap().begin_read().unwrap();
        use redb::ReadableDatabase;
        assert!(tx
            .open_table(FILE_SCOPES)
            .unwrap()
            .get(file)
            .unwrap()
            .is_some());
        assert!(tx
            .open_table(CELL_NAMES)
            .unwrap()
            .get(scope_name.storage_key().unwrap().as_slice())
            .unwrap()
            .is_none());
    }
    {
        let db = Store::open(&path).unwrap();
        assert_eq!(
            db.cell_get_name(&NameKey::FileScope(file.into()))
                .unwrap()
                .unwrap()
                .cell,
            scope
        );
        assert_eq!(
            db.cell_names()
                .unwrap()
                .iter()
                .filter(|(key, _)| matches!(key, NameKey::FileScope(_)))
                .count(),
            1
        );
        assert_eq!(db.name_users(&scope_name).unwrap().len(), 1);
        assert_eq!(db.cell_refcount(&scope).unwrap(), 1);
        db.cell_delete_name(&NameKey::FileScope(file.into()))
            .unwrap();
        db.cell_collect_garbage().unwrap();
        assert!(db.formula(&scope).unwrap().is_none());
        db.abort().unwrap();
        db.begin().unwrap();
        assert_eq!(
            db.cell_get_name(&NameKey::FileScope(file.into()))
                .unwrap()
                .unwrap()
                .cell,
            scope
        );
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn manifest_tracks_empty_ranges_unselected_contracts_and_their_inputs() -> Result<()> {
    use crate::semantic_plan::{
        identity::BuiltinKind,
        values::{Completed, SetPlan, Source, StaticType, Value},
        Type,
    };
    use crate::storage::bindings::{
        BindingCell, BindingKind, Contract, Recovery, RecoveryRole, Representation, Storage,
    };

    let db = Store::memory()?;
    let origin = NameOwner::from_module("fixture");
    let dtype = Type::builtin(BuiltinKind::Number);
    let population = Source::Nominal {
        domain: dtype.clone(),
    }
    .population_key()?;
    let capture = |reader: &Store| -> Result<_> {
        let (choice, manifest) =
            Manifest::capture(reader, || reader.inspect_recovery(&population))?;
        Ok((choice.map(|(key, _)| key), manifest.unwrap()))
    };
    let publish = || -> Result<_> {
        db.commit()?;
        db.begin()?;
        Store::reader(&db.published()?)
    };
    let before = publish()?;
    let (choice, empty) = capture(&before)?;
    assert_eq!(choice, None);
    assert!(empty.weight() > 0);
    assert!(!empty.valid(&db)?);
    let target = db.save_cell(
        Formula {
            operation: operation::Operation::fixture("target".into(), operation::Datum::Null),
            inputs: Vec::new(),
        },
        Completed::new(
            Value::Set {
                plan: SetPlan::Static(dtype.clone()),
                source: None,
            },
            StaticType::Set(dtype),
        )?,
    )?;
    let recovery = |key: &str, table: &str, role: RecoveryRole| -> Result<()> {
        let slot = db.physical_input(key, "target", target, origin.clone())?;
        db.stage_physical_binding(
            key,
            target,
            Contract::Recovery(Recovery {
                role,
                target: slot.clone(),
                target_selection: slot,
                target_view: Default::default(),
                identity: "id".into(),
                fact_value: vec![],
                reads: vec![],
                parts: vec![],
                discriminator: None,
                sources: BTreeMap::from([(table.into(), table.into())]),
                tables: vec![],
                lookups: vec![],
                stored: vec![],
            }),
            origin.clone(),
            None,
        )
    };
    let table = |key: &str, physical: &str, max_lag: Option<u64>| -> Result<()> {
        let slot = db.physical_input(key, "domain", target, origin.clone())?;
        db.stage_physical_binding(
            key,
            target,
            Contract::Representation(Representation {
                domain: slot.clone(),
                selection: slot,
                row: None,
                slots: None,
                optional: false,
                max_lag,
                fill: Default::default(),
                scope: Default::default(),
                storage: Storage::Table(crate::storage::bindings::TableStorage {
                    database: "db".into(),
                    table: physical.into(),
                    key: None,
                    json: Default::default(),
                }),
                name: key.into(),
                unused: vec![],
                row_inverse: vec![],
            }),
            origin.clone(),
            None,
        )
    };
    // Neither the empty range nor a direct read of it depends on static
    // requirements, including a requirement ordered before every candidate.
    table("selected", "a", Some(60))?;
    let required = RecoveryRole::Required {
        explicit: true,
        max_lag: Some(60),
    };
    recovery("check", "selected", required)?;
    let proof = publish()?;
    assert!(empty.valid(&proof)?);
    assert_eq!(
        proof.published_binding_keys(BindingKind::Requirement)?,
        ["check"]
    );
    assert!(proof
        .published_binding_keys(BindingKind::Recovery)?
        .is_empty());
    let (choice, checked_empty) = capture(&proof)?;
    assert!(choice.is_none());
    db.cell_delete_name(&NameKey::Project(ProjectName::Binding("check".into())))?;
    let removed = publish()?;
    assert!(checked_empty.valid(&removed)?);

    recovery("first", "selected", RecoveryRole::Automatic)?;
    let first = publish()?;
    assert!(!empty.valid(&first)?);
    assert!(empty.valid(&before)?);
    let (choice, single) = capture(&first)?;
    assert_eq!(choice.as_deref(), Some("first"));

    recovery("check", "selected", required)?;
    let checked = publish()?;
    assert!(single.valid(&checked)?);
    let (choice, checked_single) = capture(&checked)?;
    assert_eq!(choice.as_deref(), Some("first"));
    let failure = literal(&db, 12);
    let cause = db.save_cell(
        Formula {
            operation: operation::Operation::Error("failed requirement".into()),
            inputs: vec![Input::Cell(target), Input::Cell(failure)],
        },
        Completed::new(Value::Error("failed requirement".into()), StaticType::Error)?,
    )?;
    db.cell_names_begin();
    db.cell_put_name(
        &NameKey::Project(ProjectName::Binding("check".into())),
        &Name {
            cell: cause,
            source: None,
            metadata: NameMetadata::new(
                origin.clone(),
                NameProvenance::PhysicalBinding {
                    kind: BindingKind::Requirement,
                    definition: None,
                },
            ),
        },
    )?;
    assert!(db.physical_binding("check")?.is_none());
    db.cell_names_finish()?;
    let failed = publish()?;
    assert!(checked_single.valid(&failed)?);
    assert!(failed.physical_binding("check")?.is_none());
    assert!(failed.checked_physical_binding("check").is_err());

    table("alternative", "b", None)?;
    recovery("second", "alternative", RecoveryRole::Automatic)?;
    let second = publish()?;
    assert!(!single.valid(&second)?);
    let (choice, both) = capture(&second)?;
    assert_eq!(choice.as_deref(), Some("first"));

    table("alternative-unrelated", "c", None)?;
    let unrelated = publish()?;
    assert!(both.valid(&unrelated)?);
    let (_, by_key) = Manifest::capture(&unrelated, || {
        unrelated.checked_physical_binding("alternative")
    })?;
    let (_, selected) = Manifest::capture(&unrelated, || {
        unrelated.checked_physical_binding("selected")
    })?;
    table("alternative", "new_b", None)?;
    let changed = publish()?;
    assert!(!both.valid(&changed)?);
    assert!(!by_key.unwrap().valid(&changed)?);
    assert!(selected.unwrap().valid(&changed)?);
    // A freshness guarantee alone can change which alternative is eligible.
    let (_, before_lag) = capture(&changed)?;
    table("alternative", "new_b", Some(900))?;
    let fresh = publish()?;
    assert!(!before_lag.valid(&fresh)?);
    assert!(before_lag.valid(&changed)?);
    let (_, after) = capture(&fresh)?;
    db.physical_input("alternative", "domain", literal(&db, 10), origin.clone())?;
    let rebound = publish()?;
    assert!(!after.valid(&rebound)?);
    assert!(after.valid(&fresh)?);

    let input = BindingCell::named("selected", "domain");
    let (_, exact) = Manifest::capture(&rebound, || input.cell(&rebound))?;
    db.physical_input("selected", "domain", literal(&db, 11), origin)?;
    let next = publish()?;
    assert!(!exact.unwrap().valid(&next)?);
    Ok(())
}

#[test]
fn manifest_discards_failed_work_and_checks_cancellation() -> Result<()> {
    let db = Store::memory()?;
    db.commit()?;
    let reader = Store::reader(&db.published()?)?;
    assert!(Manifest::capture(&reader, || -> Result<()> {
        reader.inspect_recovery("missing")?;
        Err("failed plan".into())
    })
    .is_err());
    let compile = || Manifest::capture(&reader, || reader.inspect_recovery("missing"));
    let flag = Arc::new(std::sync::atomic::AtomicBool::new(true));
    crate::interrupt::install(flag.clone());
    let cancelled = compile();
    flag.store(false, std::sync::atomic::Ordering::Release);
    assert!(matches!(cancelled, Err(crate::CoreError::Limit(m)) if m == crate::interrupt::CANCELLED));
    let manifest = compile()?.1.unwrap();
    // Same publication needs no index walk. A fresh publication must
    // validate even if all its inputs happen to be unchanged.
    assert!(manifest.valid(&reader)?);
    let second = db.published()?;
    let next = Store::reader(&second)?;
    flag.store(true, std::sync::atomic::Ordering::Release);
    let cancelled = manifest.valid(&next);
    flag.store(false, std::sync::atomic::Ordering::Release);
    assert!(matches!(cancelled, Err(crate::CoreError::Limit(m)) if m == crate::interrupt::CANCELLED));
    assert!(manifest.valid(&next)?);
    let same = Store::reader(&second)?;
    assert!(manifest.valid(&same)?);
    flag.store(true, std::sync::atomic::Ordering::Release);
    let cancelled = manifest.valid(&same);
    flag.store(false, std::sync::atomic::Ordering::Release);
    assert!(matches!(cancelled, Err(crate::CoreError::Limit(_))));
    // Type classification can read the SDK directly through ReadCells,
    // without going through a table or an exact name.
    let mut changed = db.published()?;
    changed.roots.index.sdk_types.insert(
        "Number".into(),
        crate::semantic_plan::Type::builtin(crate::semantic_plan::identity::BuiltinKind::Bool),
    );
    let other = Store::reader(&changed)?;
    assert!(!manifest.valid(&other)?);
    // Rejection cannot replace the last successful token. A reader of
    // the original snapshot can still validate against the same manifest.
    assert!(manifest.valid(&next)?);
    assert!(manifest.valid(&reader)?);
    assert!(manifest.valid(&reader)?);
    assert!(!manifest.valid(&other)?);
    Ok(())
}

impl Store {
    fn inspect_recovery(
        &self,
        population: &str,
    ) -> Result<Option<(String, crate::storage::bindings::Recovery)>> {
        for failed in [false, true] {
            if let Some(record) = self
                .recovery_candidates(population, failed)?
                .into_iter()
                .find(|(_, recovery)| recovery.is_automatic())
            {
                return Ok(Some(record));
            }
        }
        Ok(None)
    }
}

#[test]
fn nested_diagnostic_metadata_uses_slots_and_keeps_its_public_shape() -> Result<()> {
    let location = DeclarationLocation { path: "item.lua".into(), line: 42 };
    let mut site = DiagnosticSite::from(location.clone());
    site.related.push(RelatedLocation { location, name: Some("origin".into()) });
    let metadata = NameMetadata::new(
        NameOwner::from_module("items"),
        NameProvenance::CallResult {
            declaration: Some(Box::new(NameProvenance::Diagnostic {
                site,
                subject: DiagnosticSubject::Unnamed,
            })),
        },
    );
    let entry = Name { cell: CellId::fixture("item"), source: None, metadata };
    let bytes = codec::candidate(&entry, entry.cell)?;
    for key in ["declared_by", "phase", "related", "location", "path", "line"] {
        assert!(!bytes.windows(key.len()).any(|part| part == key.as_bytes()));
    }
    let (decoded, published) = codec::read_candidate(&bytes)?;
    assert_eq!(published, entry.cell);
    assert_eq!(decoded.metadata, entry.metadata);
    assert_eq!(crate::canonical::key(&decoded.report())?, crate::canonical::key(&entry.report())?);
    Ok(())
}

fn assert_binary_ids(record: &[u8], id: CellId, count: usize) {
    let binary = [&[0xc4, 32][..], id.as_bytes()].concat();
    let matches = record
        .windows(binary.len())
        .filter(|part| *part == binary.as_slice());
    assert_eq!(matches.count(), count);
    let hex = id.to_string();
    assert!(!record.windows(hex.len()).any(|part| part == hex.as_bytes()));
}

#[test]
fn only_typed_record_ids_use_binary_messagepack() -> Result<()> {
    let id = CellId::fixture("shop.Item");
    let hex = id.to_string();
    let named = [&[0xd9, 64][..], hex.as_bytes()].concat();
    assert_eq!(crate::canonical::key(&id)?, named);
    assert_eq!(rmp_serde::to_vec(&id).unwrap(), named);
    assert_eq!(rmp_serde::from_slice::<CellId>(&named).unwrap(), id);
    assert_eq!(encode(&hex)?, named);

    use std::collections::BTreeMap;
    let text_key = BTreeMap::from([(hex.clone(), id)]);
    assert_eq!(
        decode::<BTreeMap<String, CellId>>(&encode(&text_key)?)?,
        text_key
    );

    let ids = BTreeMap::from([(id, id)]);
    let row = encode(&ids)?;
    assert_binary_ids(&row, id, 2);
    assert_eq!(decode::<BTreeMap<CellId, CellId>>(&row)?, ids);
    let json = serde_json::to_string(&ids).unwrap();
    assert_eq!(json, format!(r#"{{"{hex}":"{hex}"}}"#));
    assert_eq!(
        serde_json::from_str::<BTreeMap<CellId, CellId>>(&json).unwrap(),
        ids
    );
    assert!(decode::<CellId>(&[0xc4, 1, 0]).is_err());
    assert!(serde_json::from_str::<CellId>(&format!(r#""{}""#, "0".repeat(32))).is_err());

    for key in [
        NameKey::metric("shop", "id", id),
        NameKey::Project(ProjectName::MemberRead {
            module: "shop".into(),
            path: "item.lua".into(),
            field: 1,
            cell: id,
            member_path: None,
        }),
    ] {
        let row = key.storage_key()?;
        assert_binary_ids(&row, id, 1);
        assert_eq!(NameKey::read_storage_key(&row)?, key);
        assert!(crate::canonical::key(&key)?
            .windows(named.len())
            .any(|part| part == named.as_slice()));
    }
    Ok(())
}

#[test]
fn compact_formula_and_result_keep_input_order_roles_and_type_hash() -> Result<()> {
    use crate::formula::{Expression, ExpressionKind, Metadata, ProductField, ValueShape};
    use crate::semantic_plan::{
        identity::BuiltinKind,
        values::{Completed, SetPlan, Source, StaticType, Value},
        Expr, Type,
    };
    let left = CellId::fixture("buyer");
    let right = CellId::fixture("seller");
    let formula = Formula {
        operation: operation::Operation::Composition(vec!["buyer".into(), "seller".into(), "again".into()]),
        inputs: vec![Input::Cell(left), Input::Cell(right), Input::Cell(left)],
    };
    let bytes = codec::formula(&formula)?;
    let reloaded = codec::read_formula(&bytes)?;
    assert_eq!(formula, reloaded);
    assert_eq!(formula.id()?, reloaded.id()?);

    let roles = vec!["buyer".into(), "seller".into()];
    let source = Source::Product {
        parts: vec![(Source::Input(left), 1), (Source::Input(right), 1)],
        roles: roles.clone(),
    };
    let predicate = Expr::Node(Box::new(Expression {
        kind: ExpressionKind::NullCheck { value: Expr::Input(left) },
        meta: Metadata {
            negated: true,
            product_field: Some(ProductField { position: 1, keyed: true }),
            shape: Some(ValueShape::Roles(roles)),
            ..Default::default()
        },
    }));
    let dtype = Type::builtin(BuiltinKind::Number).product(&Type::builtin(BuiltinKind::String));
    let completed = Completed::new(
        Value::Set {
            plan: SetPlan::Static(dtype.clone()),
            source: Some(Source::Filter { input: Box::new(source), predicate, proof: None }),
        },
        StaticType::Set(dtype),
    )?;
    let empty = Cell::new(
        Formula { operation: operation::Operation::Namespace("fixture".into()), inputs: vec![] },
        Completed::new(Value::Namespace("fixture".into()), StaticType::Namespace)?,
    );
    let inputs = vec![Some(empty); 3];
    let cell = Cell::new(formula.clone(), completed.clone());
    let _ = cell.type_hash.set(completed.type_id());
    let row = codec::result(&cell, &inputs)?;
    let body = codec::body(&completed, &formula, &inputs)?;
    // References are slots: the first one with this cell. Source::Input and
    // the nested Expr::Input name the same slot.
    assert_binary_ids(&row, left, 0);
    assert_binary_ids(&row, right, 0);
    let (hash, decoded) = codec::read_result(&row, &formula, &inputs)?;
    assert_eq!((hash, decoded.type_id()), (completed.type_id(), completed.type_id()));
    assert_eq!(crate::canonical::key(&decoded)?, crate::canonical::key(&completed)?);
    assert_eq!(codec::body(&decoded, &formula, &inputs)?, body);
    // The same bytes mean other cells in another formula, and a slot that is
    // absent or holds a name is not a cell.
    let swapped = Formula {
        inputs: vec![Input::Cell(right), Input::Cell(left)],
        ..formula.clone()
    };
    let (_, other) = codec::read_result(&row, &swapped, &inputs)?;
    assert_ne!(crate::canonical::key(&other)?, crate::canonical::key(&completed)?);
    for broken in [
        vec![Input::Cell(left)],
        vec![Input::Cell(left), Input::Name(NameKey::object("shop", "Item"))],
    ] {
        let formula = Formula { inputs: broken, ..formula.clone() };
        assert!(codec::read_result(&row, &formula, &inputs).is_err());
    }
    assert!(codec::read_result(&row[..20], &formula, &inputs).is_err());
    Ok(())
}


#[test]
fn defined_and_null_filters_recover_disjointness_after_graph_reload() -> Result<()> {
    use crate::formula::{Expression, ExpressionKind, Metadata};
    use crate::semantic_plan::{
        domains::Domain, evaluation::Evaluator, identity::BuiltinKind,
        values::{Completed, MetricPlan, MetricType, SetPlan, Source, StaticType, Value},
        Expr, Type,
    };
    let db = Store::memory()?;
    let domain = Type::builtin(BuiltinKind::Number);
    let source = Source::Nominal { domain: domain.clone() };
    let result = domain.union(&Type::builtin(BuiltinKind::Null))?;
    let subject = db.save_cell(
        Formula { operation: operation::Operation::Formula { unique: false }, inputs: vec![] },
        Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source: source.clone(),
                expression: Expr::Node(Box::new(Expression {
                    meta: Metadata::default(),
                    kind: ExpressionKind::Field { plan: source.clone(), name: "amount".into() },
                })),
                properties: crate::metric_properties::Properties { nullable: true },
                unique: false,
            }),
            StaticType::Metric(MetricType { domain: domain.clone(), result }),
        )?,
    )?;
    let filter = |negated| -> Result<CellId> {
        let predicate = Expr::Node(Box::new(Expression {
            meta: Metadata { negated, ..Default::default() },
            kind: ExpressionKind::NullCheck { value: Expr::Input(subject) },
        }));
        let proof = Evaluator::filter_bound(&predicate, &mut db.fetch())?;
        assert!(proof.is_some());
        db.save_cell(
            Formula {
                operation: operation::Operation::fixture("presence".into(), negated.into()),
                inputs: vec![Input::Cell(subject)],
            },
            Completed::new(
                Value::Set {
                    plan: SetPlan::Static(domain.clone()),
                    source: Some(Source::Filter { input: Box::new(source.clone()), predicate, proof }),
                },
                StaticType::Set(domain.clone()),
            )?,
        )
    };
    let (defined, null) = (filter(true)?, filter(false)?);
    let disjoint = || {
        let left = Domain::dimension_cell(&defined, &mut db.fetch())?.unwrap();
        let right = Domain::dimension_cell(&null, &mut db.fetch())?.unwrap();
        left.disjoint(&right)
    };
    assert!(disjoint()?);
    // FilterBound is never persisted. The read must recover it from the
    // subject and polarity of the stored expression.
    db.load_cells()?;
    assert!(disjoint()?);
    Ok(())
}

#[test]
fn filter_slots_are_checked_and_keep_their_owner_through_imports() -> Result<()> {
    use crate::semantic_plan::{
        identity::{BaseIdentity, BuiltinKind, NominalDeclKey},
        values::{MetricType, SetPlan, Source, StaticType, Value},
        Expr, Type,
    };
    let dtype = Type::Base(BaseIdentity::Declared(NominalDeclKey {
        namespace: "shop".into(),
        name: "Users".into(),
    }));
    let set = |source| CellResult::new(
        Value::Set { plan: SetPlan::Static(dtype.clone()), source: Some(source) },
        StaticType::Set(dtype.clone()),
    );
    let leaf = || Formula { operation: operation::Operation::Unit, inputs: vec![] };
    let input = Cell::new(leaf(), set(Source::Nominal { domain: dtype.clone() })?);
    let metric = Cell::new(leaf(), CellResult::new(
        Value::Literal { expression: Expr::Input(CellId::fixture("unused")) },
        StaticType::Metric(MetricType { domain: dtype.clone(), result: Type::builtin(BuiltinKind::Bool) }),
    )?);
    let rows = CellId::fixture("rows");
    let test = CellId::fixture("test");
    let filter = |index| Formula {
        operation: operation::Operation::Call {
            method: operation::Method::Filter,
            arguments: vec![operation::Argument::Input(index)],
        },
        inputs: vec![Input::Cell(rows), Input::Cell(test)],
    };
    let result = |target| set(Source::Filter {
        input: Box::new(Source::Input(target)),
        predicate: Expr::Input(test),
        proof: None,
    });
    let checked = Cell::new(filter(1), result(rows)?);
    let _ = checked.type_hash.set(checked.result.type_id());
    let inputs = [Some(input.clone()), Some(metric.clone())];
    let row = codec::result(&checked, &inputs)?;
    // A partial application needs both the slot and the executable CASE.
    let guarded = |function| {
        use crate::formula::{Branch, Expression, ExpressionKind, Metadata};
        let node = |kind| Expr::Node(Box::new(Expression { meta: Metadata::default(), kind }));
        let predicate = node(ExpressionKind::Case {
            branches: vec![Branch {
                when: node(ExpressionKind::NullCheck { value: Expr::Input(rows) }),
                then_value: Expr::Apply { function, receiver: rows },
            }],
            default: node(ExpressionKind::Null {}),
        });
        set(Source::Filter { input: Box::new(Source::Input(rows)), predicate, proof: None })
    };
    let partial = Cell::new(filter(1), guarded(test)?);
    let _ = partial.type_hash.set(partial.result.type_id());
    let bytes = codec::result(&partial, &inputs)?;
    let (_, reopened) = codec::read_result(&bytes, &filter(1), &inputs)?;
    assert_eq!(codec::body(&partial.result, &filter(1), &inputs)?,
               codec::body(&reopened, &filter(1), &inputs)?);
    assert!(codec::read_result(&bytes, &filter(0), &inputs).is_err());
    assert!(codec::body(&guarded(rows)?, &filter(1), &inputs).is_err());
    assert!(codec::body(&result(test)?, &filter(1), &inputs).is_err());
    assert!(codec::read_result(&row, &filter(0), &inputs).is_err());
    assert!(codec::read_result(&row, &filter(1), &[Some(metric.clone()), Some(metric)]).is_err());
    let (hash, restored) = codec::read_result(&row, &filter(1), &inputs)?;
    let owner = Cell::new(filter(1), restored);
    let _ = owner.type_hash.set(hash);
    let selected = owner.formula.id()?;
    let reference = Cell::new(
        Formula {
            operation: operation::Operation::PreparedFields(vec![]),
            inputs: vec![Input::Cell(selected)],
        },
        set(Source::Input(selected))?,
    );
    let _ = reference.type_hash.set(hash);
    let imports = [Some(owner.clone())];
    let row = codec::result(&reference, &imports)?;
    let (_, imported) = codec::read_result(&row, &reference.formula, &imports)?;
    assert!(matches!(imported.value, Value::Set { source: Some(Source::Input(id)), .. } if id == selected));
    let Value::Set { source: Some(Source::Filter { input, predicate: Expr::Input(id), .. }), .. } = &owner.result.value else {
        panic!("lost filter in its owning result")
    };
    assert_eq!(*id, test);
    assert!(matches!(&**input, Source::Input(id) if *id == rows));
    Ok(())
}
