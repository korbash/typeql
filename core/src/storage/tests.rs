use super::*;
use serde_json::json;

#[test]
fn incompatible_schema_discards_unregistered_cache_tables() -> Result<()> {
    use redb::ReadableTable;
    const RETIRED: TableDefinition<u64, u64> = TableDefinition::new("retired.cache");
    let store = Store::memory().unwrap();
    store.abort().unwrap();
    {
        let database = store.database.borrow();
        let raw = database.as_ref().unwrap().begin_write().unwrap();
        {
            let mut meta = raw.open_table(META).unwrap();
            let mut project: Project =
                decode(meta.get("project").unwrap().unwrap().value()).unwrap();
            project.schema_version = SCHEMA_VERSION - 1;
            meta.insert("project", encode(&project).unwrap().as_slice())
                .unwrap();
        }
        raw.open_table(RETIRED).unwrap().insert(1, 2).unwrap();
        raw.commit().unwrap();
    }
    store.begin().unwrap();
    store.initialize_schema().unwrap();
    read!(store, tx, {
        assert!(matches!(
            tx.open_table(RETIRED),
            Err(redb::TableError::TableDoesNotExist(_))
        ));
        Ok(())
    })
    .unwrap();
    assert!(store.cell_names().unwrap().is_empty());
    Ok(())
}
#[test]
fn fresh_shared_store_survives_first_command_abort() {
    let root = std::env::temp_dir().join(format!(
        "typeql-first-abort-{}-{:?}",
        std::process::id(),
        std::time::SystemTime::now()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("model.redb");
    let formula = CellFormula {
        operation: crate::storage::cell_operation::Operation::Literal(
            crate::storage::cell_operation::Datum::Integer(1),
        ),
        inputs: vec![],
    };
    let id = {
        let store = Store::shared(&path).unwrap();
        let id = store.cell_put(&formula).unwrap();
        store.abort().unwrap();
        id
    };
    let store = Store::shared(&path).unwrap();
    assert!(store.formula(&id).unwrap().is_none());
    store.abort().unwrap();
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn abandoned_empty_database_is_repaired_on_shared_open() {
    let root = std::env::temp_dir().join(format!(
        "typeql-empty-{}-{:?}",
        std::process::id(),
        std::time::SystemTime::now()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("model.redb");
    drop(Database::create(&path).unwrap());
    {
        let store = Store::shared(&path).unwrap();
        assert!(store.cell_names().unwrap().is_empty());
        store.abort().unwrap();
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn workspace_database_stays_open_between_commands_and_rejects_a_second_owner() {
    let root = std::env::temp_dir().join(format!("typeql-owner-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("model.redb");
    let store = Store::shared(&path).unwrap();
    store.commit().unwrap();
    store.finish_command().unwrap();
    for _ in 0..5 {
        store.start_command().unwrap();
        store.commit().unwrap();
        store.finish_command().unwrap();
    }
    assert!(Store::shared(&path).is_err());
    drop(store);
    assert!(Store::shared(&path).is_ok());
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn ready_cells_use_read_transactions_and_writes_upgrade_only_when_needed() {
    let store = Store::memory().unwrap();
    let ready = CellFormula {
        operation: crate::storage::cell_operation::Operation::Literal(
            crate::storage::cell_operation::Datum::Boolean(false),
        ),
        inputs: vec![],
    };
    let id = store.cell_put(&ready).unwrap();
    store.commit().unwrap();
    store.begin().unwrap();
    assert_eq!(store.formula(&id).unwrap().unwrap(), ready);
    assert!(store.transaction.borrow().is_none());
    assert!(store.read_transaction.borrow().is_some());
    store
        .cell_put(&CellFormula {
            operation: crate::storage::cell_operation::Operation::Literal(
                crate::storage::cell_operation::Datum::Boolean(true),
            ),
            ..ready
        })
        .unwrap();
    assert!(store.transaction.borrow().is_some());
    assert!(store.read_transaction.borrow().is_none());
    store.commit().unwrap();
}
#[test]
fn unrelated_added_modules_preserve_results_but_observed_mid_command_edits_cannot_publish() {
    let root = std::env::temp_dir().join(format!(
        "typeql-tree-{}-{:?}",
        std::process::id(),
        std::time::SystemTime::now()
    ));
    std::fs::create_dir_all(root.join("lua")).unwrap();
    std::fs::write(root.join("lua/project.lua"), "return 1").unwrap();
    let path = root.join("graph.redb");
    let id;
    {
        let store = Store::open(&path).unwrap();
        store
            .prepare(root.to_str().unwrap(), crate::ENGINE_HASH)
            .unwrap();
        id = store
            .cell_put(&CellFormula {
                operation: crate::storage::cell_operation::Operation::Literal(
                    crate::storage::cell_operation::Datum::Integer(1),
                ),
                inputs: vec![],
            })
            .unwrap();
        store.commit().unwrap();
    }
    std::fs::write(root.join("lua/new_module.lua"), "return 2").unwrap();
    {
        let store = Store::open(&path).unwrap();
        store
            .prepare(root.to_str().unwrap(), crate::ENGINE_HASH)
            .unwrap();
        assert!(store.formula(&id).unwrap().is_some());
        store
            .file(root.join("lua/new_module.lua").to_str().unwrap())
            .unwrap();
        std::fs::write(root.join("lua/new_module.lua"), "return 3").unwrap();
        assert!(store.commit().is_err());
        store.abort().unwrap();
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn saved_source_must_match_the_scanned_hash_even_if_the_stamp_matches() {
    let root = std::env::temp_dir().join(format!(
        "typeql-source-race-{}-{:?}",
        std::process::id(),
        std::time::SystemTime::now()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("model.lua");
    let name = path.to_str().unwrap();
    for existing in [true, false] {
        let store = Store::memory().unwrap();
        if existing {
            std::fs::write(&path, "return 1").unwrap();
            store.file(name).unwrap();
        }
        store.commit().unwrap();
        store.reset_request();
        let journal = store.saved_files().unwrap();
        std::fs::write(&path, "return 2").unwrap();
        journal.record(&path, None).unwrap();
        let pending = journal.pending().unwrap();
        let mut scanned = crate::inputs::Snapshot::scan(&root, None, &[], None, &[]).unwrap();
        // Simulate a write after the last metadata check. The accepted digest
        // still identifies version 2 when the source loader sees version 3.
        std::fs::write(&path, "return 3").unwrap();
        scanned.files.get_mut(&path).unwrap().stamp = crate::inputs::Stamp::at(&path);
        store.saved_rebuild.set(true);
        store.begin().unwrap();
        assert!(matches!(
            store.configure_snapshot(root.to_str().unwrap(), crate::ENGINE_HASH, scanned),
            Err(crate::CoreError::InputConflict(_))
        ));
        assert!(store.commit().is_err());
        assert_eq!(journal.pending().unwrap(), pending);
        store.begin().unwrap();
        let previous = store.source_record(name).unwrap().and_then(|row| row.source);
        assert_eq!(previous.as_deref(), existing.then_some("return 1"));
        store
            .prepare(root.to_str().unwrap(), crate::ENGINE_HASH)
            .unwrap();
        let row = store.source_record(name).unwrap().unwrap();
        assert_eq!(row.source.as_deref(), Some("return 3"));
        assert_eq!(
            row.disk_hash,
            Some(format!("{:x}", Sha256::digest(b"return 3")))
        );
        store.abort().unwrap();
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn caught_input_errors_cannot_commit_a_stale_graph() {
    let path = std::env::temp_dir().join(format!(
        "typeql-input-{}-{:?}.lua",
        std::process::id(),
        std::time::SystemTime::now()
    ));
    std::fs::write(&path, "before").unwrap();
    let store = Store::memory().unwrap();
    store.file(path.to_str().unwrap()).unwrap();
    store.commit().unwrap();
    store.begin().unwrap();
    std::fs::write(&path, "after").unwrap();
    assert!(store.file(path.to_str().unwrap()).is_err());
    assert!(store.commit().is_err());
    store.abort().unwrap();
    std::fs::remove_file(path).unwrap();
}

#[test]
fn changed_code_refreshes_policy_and_an_incompatible_engine_resets_the_cache() {
    let directory = std::env::temp_dir().join(format!(
        "typeql-input-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let input = directory.join("model.lua");
    let database = directory.join("store.redb");
    std::fs::write(&input, "return 1").unwrap();
    let policy = |store: &Store| {
        store
            .code_policy(
                &mut store
                    .source_record(input.to_str().unwrap())
                    .unwrap()
                    .unwrap(),
            )
            .unwrap()
    };
    let module_policy = |store: &Store| {
        store
            .module_get("policy-test", input.to_str().unwrap())
            .unwrap()
            .policy
            .unwrap()
            .conservative
    };
    let id;
    {
        let store = Store::open(&database).unwrap();
        store.prepare("test-root", crate::ENGINE_HASH).unwrap();
        store.file(input.to_str().unwrap()).unwrap();
        assert!(store
            .source_record(input.to_str().unwrap())
            .unwrap()
            .unwrap()
            .constructor
            .is_none());
        assert!(policy(&store).conservative.is_empty());
        id = store
            .cell_put(&CellFormula {
                operation: crate::storage::cell_operation::Operation::Literal(
                    crate::storage::cell_operation::Datum::String("previous model".into()),
                ),
                inputs: vec![],
            })
            .unwrap();
        store.commit().unwrap();
    }
    std::fs::write(&input, "module_state=1;return module_state").unwrap();
    {
        let store = Store::open(&database).unwrap();
        store.prepare("test-root", crate::ENGINE_HASH).unwrap();
        assert!(store
            .source_record(input.to_str().unwrap())
            .unwrap()
            .unwrap()
            .constructor
            .is_none());
        assert!(!policy(&store).conservative.is_empty());
        let next = store
            .cell_put(&CellFormula {
                operation: crate::storage::cell_operation::Operation::Literal(
                    crate::storage::cell_operation::Datum::String("new model".into()),
                ),
                inputs: vec![],
            })
            .unwrap();
        store.commit().unwrap();
        store.begin().unwrap();
        let mut file = store
            .source_record(input.to_str().unwrap())
            .unwrap()
            .unwrap();
        file.constructor = Some(Default::default()); // Stale eligibility from a previous algorithm.
        store
            .write(|tx| {
                tx.open_table(FILES)
                    .unwrap()
                    .insert(file.path.as_str(), encode(&file)?.as_slice())
                    .unwrap();
                Ok(())
            })
            .unwrap();
        assert!(
            !module_policy(&store).is_empty(),
            "old code-analysis records must fall back to the active source"
        );
        assert!(store
            .source_record(input.to_str().unwrap())
            .unwrap()
            .unwrap()
            .constructor
            .unwrap()
            .module_conservative
            .is_some());
        store.prepare("test-root", "engine-2").unwrap();
        assert!(
            !module_policy(&store).is_empty(),
            "module eligibility must refresh with the engine"
        );
        assert!(!policy(&store).conservative.is_empty());
        assert!(!policy(&store).module_conservative.unwrap().is_empty());
        assert_eq!(
            store.formula(&next).unwrap().unwrap().operation,
            cell_operation::Operation::Literal(cell_operation::Datum::String("new model".into()))
        );
        assert!(store.prepare("another-root", "engine-2").is_err());
        store.commit().unwrap();
    }
    {
        // Reopening under this binary discards the incompatible engine cache.
        let store = Store::open(&database).unwrap();
        assert!(store.formula(&id).unwrap().is_none());
        assert!(store
            .source_record(input.to_str().unwrap())
            .unwrap()
            .is_none());
    }
    std::fs::remove_dir_all(directory).unwrap();
}
fn put_test_type(
    engine: &crate::Engine,
    kind: crate::semantic_plan::identity::BuiltinKind,
) -> CellName {
    use crate::lua_boundary::DimensionInput;
    let cell = engine
        .with(|| {
            engine
                .0
                .module_graph
                .borrow()
                .syntax_cell(DimensionInput::Builtin { builtin: kind })
        })
        .unwrap();
    CellName {
        source: None,
        cell,
        metadata: crate::storage::NameMetadata::fixture("fixture", None, None),
    }
}

fn set_test_imports(engine: &crate::Engine, path: &str, namespaces: &[&str]) {
    use crate::lua_boundary::{DeclarationBatch, ExecutedScope, ImportFact, NameFact};
    let imports = namespaces
        .iter()
        .map(|namespace| ImportFact {
            definition: None,
            view: crate::scope::Import {
                namespace: (*namespace).into(),
                views: vec![],
            },
        })
        .collect();
    engine
        .name_facts(
            DeclarationBatch {
                records: vec![NameFact::FileScope {
                    path: path.into(),
                    scope: ExecutedScope { imports },
                }],
                builtins: vec![],
            },
            false,
        )
        .unwrap();
}

#[test]
fn aliases_and_ambiguous_imports_use_saved_names_and_survive_rollback() {
    use crate::semantic_plan::identity::BuiltinKind;
    let mut engine = crate::Engine::memory().unwrap();
    engine.command(crate::Transaction::Begin).unwrap();
    let first = put_test_type(&engine, BuiltinKind::Number);
    let second = put_test_type(&engine, BuiltinKind::String);
    let store = engine.0.store.clone();
    store.cell_bind("first", "total", &first).unwrap();
    store.cell_bind("first", "amount", &first).unwrap();
    let duplicate = store.cell_bind("first", "total", &second).unwrap_err();
    assert!(
        duplicate
            .to_string()
            .contains("duplicate export first.total"),
        "{duplicate}"
    );
    store.cell_bind("second", "total", &second).unwrap();
    let file = "/virtual/imports.lua";
    set_test_imports(&engine, file, &["first", "second"]);
    engine.command(crate::Transaction::Commit).unwrap();

    let visible = |engine: &crate::Engine, name: &str| {
        engine
            .with(|| engine.0.module_graph.borrow().visible_types(file))
            .unwrap()
            .into_iter()
            .filter(|(visible, _, _)| visible == name)
            .count()
    };
    engine.command(crate::Transaction::Begin).unwrap();
    assert_eq!(
        store.cell_name("second", "total").unwrap().unwrap().cell,
        second.cell
    );
    assert_eq!(visible(&engine, "total"), 0);
    assert_eq!(visible(&engine, "amount"), 1);
    assert_eq!(
        store.cell_name("first", "total").unwrap().unwrap().cell,
        first.cell
    );
    assert_eq!(
        store.cell_name("first", "amount").unwrap().unwrap().cell,
        first.cell
    );
    store.cell_bind("first", "discarded", &second).unwrap();
    store.cell_unbind("second", "total").unwrap();
    assert_eq!(visible(&engine, "total"), 1);
    engine.command(crate::Transaction::Abort).unwrap();

    engine.command(crate::Transaction::Begin).unwrap();
    assert!(store.cell_name("first", "discarded").unwrap().is_none());
    assert_eq!(
        store.cell_name("second", "total").unwrap().unwrap().cell,
        second.cell
    );
    assert_eq!(visible(&engine, "total"), 0);
    assert_eq!(
        store.cell_name("first", "amount").unwrap().unwrap().cell,
        first.cell
    );
    engine.command(crate::Transaction::Commit).unwrap();
}

#[test]
fn changed_file_imports_preserve_explicit_local_bindings() {
    use crate::semantic_plan::{identity::BuiltinKind, values::Value as CellValue};
    let mut engine = crate::Engine::memory().unwrap();
    engine.command(crate::Transaction::Begin).unwrap();
    let local = put_test_type(&engine, BuiltinKind::String);
    let imported = put_test_type(&engine, BuiltinKind::Number);
    let store = engine.0.store.clone();
    store.cell_bind("local", "Row", &local).unwrap();
    store.cell_bind("imported", "Row", &imported).unwrap();
    let file = "/virtual/local.lua";
    let scope_name = store.canonical_file_path(file);
    set_test_imports(&engine, file, &[]);
    let before = store
        .cell_get_name(&CellNameKey::FileScope(scope_name.clone()))
        .unwrap()
        .unwrap()
        .cell;
    assert_eq!(engine.namespace_names("local", vec![]).unwrap(), ["Row"]);

    set_test_imports(&engine, file, &["imported"]);
    let after = store
        .cell_get_name(&CellNameKey::FileScope(scope_name.clone()))
        .unwrap()
        .unwrap()
        .cell;
    assert_ne!(after, before);
    let CellValue::Scope(scope) = store.require_result(&after).unwrap().value else {
        panic!("expected saved file scope");
    };
    assert_eq!(
        scope.imports,
        [crate::scope::Import {
            namespace: "imported".into(),
            views: vec![]
        }]
    );
    assert_eq!(engine.namespace_names("local", vec![]).unwrap(), ["Row"]);
    assert_eq!(
        store.cell_name("local", "Row").unwrap().unwrap().cell,
        local.cell
    );
    engine.command(crate::Transaction::Commit).unwrap();
}

#[test]
fn rollback_removes_formulas_names_users_and_refcounts() {
    let store = Store::memory().unwrap();
    store.commit().unwrap();
    store.begin().unwrap();
    let input = store
        .cell_put(&CellFormula {
            operation: crate::storage::cell_operation::Operation::fixture(
                "input".into(),
                crate::storage::cell_operation::Datum::Integer(1),
            ),
            inputs: vec![],
        })
        .unwrap();
    let name = CellNameKey::object("test", "value");
    let output = store
        .cell_put(&CellFormula {
            operation: crate::storage::cell_operation::Operation::fixture(
                "output".into(),
                crate::storage::cell_operation::Datum::Null,
            ),
            inputs: vec![
                CellInput::Cell(input.clone()),
                CellInput::Name(name.clone()),
            ],
        })
        .unwrap();
    store
        .cell_bind(
            "test",
            "value",
            &CellName {
                source: None,
                cell: output.clone(),
                metadata: NameMetadata::fixture("test", None, None),
            },
        )
        .unwrap();
    assert_eq!(store.cell_refcount(&input).unwrap(), 1);
    assert_eq!(store.cell_refcount(&output).unwrap(), 1);
    assert_eq!(
        store.name_users(&name).unwrap(),
        vec![CellUser::Cell(output.clone())]
    );
    store.abort().unwrap();
    store.begin().unwrap();
    assert!(store.formula(&input).unwrap().is_none());
    assert!(store.formula(&output).unwrap().is_none());
    assert!(store.cell_name("test", "value").unwrap().is_none());
    assert!(store.cell_users(&input).unwrap().is_empty());
    assert!(store.name_users(&name).unwrap().is_empty());
    assert_eq!(store.cell_refcount(&input).unwrap(), 0);
    assert_eq!(store.cell_refcount(&output).unwrap(), 0);
}

#[test]
fn flattened_metadata_preserves_the_existing_transport_field_precedence() {
    #[derive(Serialize, Deserialize, Debug, PartialEq)]
    struct Metadata {
        kind: String,
    }
    #[derive(Serialize, Deserialize, Debug, PartialEq)]
    struct Payload {
        #[serde(flatten)]
        metadata: Metadata,
        other: String,
    }
    let value = Payload {
        metadata: Metadata {
            kind: "metric".into(),
        },
        other: "kept".into(),
    };
    assert_eq!(decode::<Payload>(&encode(&value).unwrap()).unwrap(), value);
    #[derive(Serialize)]
    struct Duplicate {
        kind: String,
        #[serde(flatten)]
        extra: std::collections::BTreeMap<String, serde_json::Value>,
    }
    let duplicate = Duplicate {
        kind: "initial".into(),
        extra: std::collections::BTreeMap::from([("kind".into(), json!("selected"))]),
    };
    assert_eq!(
        decode::<serde_json::Value>(&encode(&duplicate).unwrap()).unwrap()["kind"],
        "selected"
    );
}
