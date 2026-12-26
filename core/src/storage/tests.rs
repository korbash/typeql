use super::*;
use serde_json::json;

#[test]
fn sdk_input_hash_preserves_nested_keys_and_includes_the_optional_entry() {
    use crate::inputs::{File, Snapshot};
    use std::{collections::BTreeMap, path::PathBuf};
    let root = PathBuf::from("project");
    let sdk = PathBuf::from("library");
    let input = |hash: &str| File {
        stamp: None,
        hash: None,
        semantic_hash: Some(hash.to_owned()),
    };
    let nested = sdk.join("lua/typeql/typeql.lua");
    let entry = sdk.join("lua/typeql.lua");
    let mut snapshot = Snapshot {
        root: root.clone(),
        library: Some(sdk.clone()),
        files: BTreeMap::from([
            (nested.clone(), input("nested")),
            (root.join("lua/typeql.lua"), input("project")),
            (sdk.join("lua/typeql_extra/model.lua"), input("neighbor")),
        ]),
        tree_hash: String::new(),
        layout_hash: String::new(),
        content_reads: 0,
    };
    let legacy = BTreeMap::from([("typeql.lua".to_owned(), Some("nested".to_owned()))]);
    let previous = format!(
        "{:x}",
        Sha256::digest(crate::canonical::key(&legacy).unwrap())
    );
    assert_eq!(sdk_input_hash(&snapshot), previous);
    snapshot.files.insert(
        entry.clone(),
        File {
            stamp: None,
            hash: None,
            semantic_hash: None,
        },
    );
    assert_eq!(sdk_input_hash(&snapshot), previous);
    snapshot.files.insert(entry.clone(), input("entry"));
    let both = sdk_input_hash(&snapshot);
    assert_ne!(both, previous);
    snapshot.files.insert(entry, input("new entry"));
    let changed = sdk_input_hash(&snapshot);
    assert_ne!(changed, both);
    snapshot.files.insert(nested, input("new nested"));
    assert_ne!(sdk_input_hash(&snapshot), changed);
}

#[test]
fn saved_document_keeps_the_module_path_for_diagnostic_matching() -> Result<()> {
    let store = Store::memory()?;
    let root = std::env::temp_dir();
    let name = format!("typeql-module-path-{}.lua", std::process::id());
    let file = root.join(&name);
    // An interior dot makes the file key differ even on Unix.
    let path = format!("{}/./{name}", root.to_string_lossy().replace('\\', "/"));
    let module = typeql_protocol::lua::saved_module_name(&store.canonical_file_path(&path));
    std::fs::write(&file, "return true").unwrap();
    store.module_get(&module, &path)?;
    std::fs::remove_file(file).unwrap();
    let document = store.saved_source(&path)?.unwrap();
    assert!(document.source.model);
    assert_eq!(document.path, path);
    Ok(())
}

#[test]
fn incompatible_schema_leaves_every_table_untouched() -> Result<()> {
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
    let error = store.initialize_schema().unwrap_err().to_string();
    assert!(error.contains("TYPEQL_STORE_FILE"), "{error}");
    read!(store, tx, {
        assert_eq!(tx.open_table(RETIRED).unwrap().get(1).unwrap().unwrap().value(), 2);
        let meta = tx.open_table(META).unwrap();
        let project: Project = decode(meta.get("project").unwrap().unwrap().value())?;
        assert_eq!(project.schema_version, SCHEMA_VERSION - 1);
        Ok(())
    })
    .unwrap();
    assert!(store.cell_names().unwrap().is_empty());
    Ok(())
}
#[test]
fn non_typeql_databases_are_never_claimed_or_cleared() {
    const FOREIGN: TableDefinition<u64, u64> = TableDefinition::new("other.data");
    for corrupt_meta in [false, true] {
        let path = std::env::temp_dir().join(format!(
            "typeql-foreign-{}-{corrupt_meta}.redb", std::process::id()
        ));
        {
            let db = Database::create(&path).unwrap();
            let write = db.begin_write().unwrap();
            write.open_table(FOREIGN).unwrap().insert(7, 99).unwrap();
            if corrupt_meta {
                write.open_table(META).unwrap().insert("project", b"unreadable".as_slice()).unwrap();
            }
            write.commit().unwrap();
        }
        let error = Store::shared(&path).err().unwrap().to_string();
        assert!(error.contains("new empty database"), "{error}");
        {
            let db = Database::open(&path).unwrap();
            let read = db.begin_read().unwrap();
            assert_eq!(read.open_table(FOREIGN).unwrap().get(7).unwrap().unwrap().value(), 99);
            assert_eq!(read.open_table(META).is_ok(), corrupt_meta);
        }
        std::fs::remove_file(path).unwrap();
    }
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
        let id = store
            .save_cell(
                formula.clone(),
                crate::storage::cells::test_result(serde_json::json!(1)),
            )
            .unwrap();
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
fn published_file_scope_uses_the_same_roots_as_its_names() -> Result<()> {
    let store = Store::memory()?;
    let path = "/project/report.lua";
    let before = store.published()?;
    let original = Store::reader(&before)?.canonical_file_path(path);
    *store.configuration.borrow_mut() = Some(("/project".into(), crate::ENGINE_HASH.into()));
    assert_eq!(store.canonical_file_path(path), "report.lua");
    let during = Store::reader(&store.published()?)?;
    assert_eq!(during.canonical_file_path(path), original);
    let recovered = store.recover()?;
    recovered.begin()?;
    assert_eq!(Store::reader(&recovered.published()?)?.canonical_file_path(path), original);
    store.abort()?;
    store.begin()?;
    assert_eq!(Store::reader(&store.published()?)?.canonical_file_path(path), original);
    *store.configuration.borrow_mut() = Some(("/project".into(), crate::ENGINE_HASH.into()));
    store.commit()?;
    assert_eq!(Store::reader(&store.published()?)?.canonical_file_path(path), "report.lua");
    assert_eq!(during.canonical_file_path(path), original);
    assert_eq!(Store::reader(&before)?.canonical_file_path(path), original);
    Ok(())
}

#[test]
fn rejected_configuration_and_failed_validation_keep_the_accepted_sdk() -> Result<()> {
    use crate::{CoreError, Engine, EngineInputs, Transaction};
    let root = std::env::temp_dir().join(format!(
        "typeql-writer-inputs-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let other = root.join("other");
    std::fs::create_dir_all(&other).unwrap();
    let artifact = root.join("engine.bin");
    std::fs::write(&artifact, "original").unwrap();
    let accepted = EngineInputs {
        root: root.clone(),
        artifacts: vec![artifact.clone()],
        engine_hash: crate::ENGINE_HASH.into(),
        ..Default::default()
    };
    let mut engine = Engine::memory()?;
    engine.configure(accepted.clone())?;
    let rejected = EngineInputs {
        root: other,
        artifacts: Vec::new(),
        ..accepted.clone()
    };
    assert!(matches!(
        engine.configure(rejected.clone()),
        Err(CoreError::Storage(message)) if message.contains("another project")
    ));
    std::fs::write(&artifact, "changed SDK").unwrap();
    // Neither the failed configuration nor the first failed validation
    // may replace the accepted inventory on the next command.
    for rejected in [None, Some(rejected), None] {
        engine.command(Transaction::Begin)?;
        if let Some(inputs) = rejected {
            let snapshot = crate::inputs::Snapshot::scan(&inputs.root, None, &[], None, &[])?;
            assert!(matches!(
                engine.configure_command(inputs, snapshot),
                Err(CoreError::Storage(message)) if message.contains("another project")
            ));
        }
        assert!(matches!(
            engine.command(Transaction::Commit),
            Err(CoreError::InputConflict(message)) if message.contains("SDK engine changed")
        ));
        engine.command(Transaction::Abort)?;
    }
    engine.configure(accepted)?;
    engine.command(Transaction::Begin)?;
    engine.command(Transaction::Commit)?;
    std::fs::remove_dir_all(root).unwrap();
    Ok(())
}

#[test]
fn command_rollback_and_recovery_restore_the_configured_sdk_snapshot() -> Result<()> {
    use crate::{CoreError, Engine, EngineInputs, Transaction};
    let root = std::env::temp_dir().join(format!(
        "typeql-rollback-inputs-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let artifact = root.join("engine.bin");
    for recover in [false, true] {
        std::fs::write(&artifact, "accepted").unwrap();
        let mut engine = Engine::memory()?;
        let inputs = EngineInputs {
            root: root.clone(),
            artifacts: vec![artifact.clone()],
            engine_hash: crate::ENGINE_HASH.into(),
            ..Default::default()
        };
        engine.configure(inputs.clone())?;
        engine.command(Transaction::Begin)?;
        let snapshot = crate::inputs::Snapshot::scan(&root, None, &[], None, &[])?;
        engine.configure_command(
            EngineInputs {
                artifacts: Vec::new(),
                ..inputs
            },
            snapshot,
        )?;
        if recover {
            engine.recover_command()?;
        } else {
            engine.command(Transaction::Abort)?;
        }
        std::fs::write(&artifact, "unaccepted").unwrap();
        engine.command(Transaction::Begin)?;
        assert!(matches!(
            engine.command(Transaction::Commit),
            Err(CoreError::InputConflict(message)) if message.contains("SDK engine changed")
        ));
        engine.command(Transaction::Abort)?;
    }
    std::fs::remove_dir_all(root).unwrap();
    Ok(())
}

#[test]
fn rebuild_state_ends_at_commit_and_abort_and_is_absent_from_readers() -> Result<()> {
    let store = Store::memory()?;
    let first = store.published()?;
    let pinned = Store::reader(&first)?;
    assert!(pinned.rebuilding().is_none());
    assert!(pinned.saved_files().is_err());
    assert!(pinned.recover().is_err());
    assert!(pinned.saved_names_begin("reader").is_err());
    assert!(pinned.cell_name("test", "flag")?.is_none());
    let mut previous = None;
    for commit in [true, false] {
        let wave = store.writer()?;
        store.saved_rebuild(true);
        let value = i64::from(commit);
        let id = store.save_cell(
            CellFormula {
                operation: crate::storage::cell_operation::Operation::Literal(
                    crate::storage::cell_operation::Datum::Integer(value),
                ),
                inputs: vec![],
            },
            cells::test_result(json!(value)),
        )?;
        if previous.is_some() {
            store.cell_unbind("test", "flag")?;
        }
        store.cell_bind(
            "test",
            "flag",
            &CellName {
                source: None,
                cell: id,
                metadata: NameMetadata::fixture("test", None, None),
            },
        )?;
        assert!(store.cell(&id).is_some());
        assert_eq!(store.cell_name("test", "flag")?.unwrap().cell, id);
        store.saved_names_begin("module")?;
        store.module_executing("module", "module.lua");
        store.runtime_source("module.lua".to_owned(), "return tq.Unit".to_owned());
        assert!(wave.cell_garbage.borrow().contains(&id));
        assert!(pinned.cell(&id).is_none());
        let during = Store::reader(&store.published()?)?;
        assert!(during.cell(&id).is_none());
        assert_eq!(during.cell_name("test", "flag")?.map(|name| name.cell), previous);
        assert_eq!(during.saved_name_context(), None);
        store.saved_names_end();
        if commit {
            store.cell_names_finish()?;
            store.cell_collect_garbage()?;
            assert_eq!(store.cell_refcount(&id)?, 1);
            store.commit()?;
            previous = Some(id);
        } else {
            store.abort()?;
        }
        assert!(!wave.saved.get());
        assert!(wave.name_draft.borrow().is_none());
        assert!(wave.cell_garbage.borrow().is_empty());
        assert!(wave.module_files.borrow().is_empty());
        assert!(wave.loaded_sources.borrow().is_empty());
        assert!(pinned.cell(&id).is_none());
        assert!(pinned.cell_name("test", "flag")?.is_none());
        assert!(during.cell(&id).is_none());
        store.begin()?;
        let published = Store::reader(&store.published()?)?;
        assert_eq!(published.cell(&id).is_some(), commit);
        assert!(published.cell(&previous.unwrap()).is_some());
        assert_eq!(published.cell_name("test", "flag")?.map(|name| name.cell), previous);
    }
    Ok(())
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
    let id = store
        .save_cell(
            ready.clone(),
            crate::storage::cells::test_result(serde_json::json!(1)),
        )
        .unwrap();
    store.commit().unwrap();
    store.begin().unwrap();
    assert_eq!(store.formula(&id).unwrap().unwrap(), ready);
    assert!(store.transaction.borrow().is_none());
    assert!(store.read_transaction.borrow().is_some());
    store
        .save_cell(
            CellFormula {
                operation: crate::storage::cell_operation::Operation::Literal(
                    crate::storage::cell_operation::Datum::Boolean(true),
                ),
                ..ready
            },
            crate::storage::cells::test_result(serde_json::json!(1)),
        )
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
            .save_cell(
                CellFormula {
                    operation: crate::storage::cell_operation::Operation::Literal(
                        crate::storage::cell_operation::Datum::Integer(1),
                    ),
                    inputs: vec![],
                },
                crate::storage::cells::test_result(serde_json::json!(1)),
            )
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
        store.reset_stats();
        let journal = store.saved_files().unwrap();
        std::fs::write(&path, "return 2").unwrap();
        journal.record(&path, None).unwrap();
        let pending = journal.pending().unwrap();
        let mut scanned = crate::inputs::Snapshot::scan(&root, None, &[], None, &[]).unwrap();
        // Simulate a write after the last metadata check. The accepted digest
        // still identifies version 2 when the source loader sees version 3.
        std::fs::write(&path, "return 3").unwrap();
        scanned.files.get_mut(&path).unwrap().stamp = crate::inputs::Stamp::at(&path);
        store.begin().unwrap();
        store.saved_rebuild(true);
        assert!(matches!(
            store.configure(
                crate::EngineInputs {
                    root: root.clone(),
                    engine_hash: crate::ENGINE_HASH.into(),
                    ..Default::default()
                },
                Some(scanned),
            ),
            Err(crate::CoreError::InputConflict(_))
        ));
        assert!(store.commit().is_err());
        assert_eq!(journal.pending().unwrap(), pending);
        store.begin().unwrap();
        assert!(!store.is_saved_rebuild());
        store.saved_rebuild(true);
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
fn command_rechecks_observed_content_even_when_the_file_stamp_matches() -> Result<()> {
    let root = std::env::temp_dir().join(format!(
        "typeql-command-stamp-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir(&root).unwrap();
    let path = root.join("input.lua");
    for (replacement, conflict) in [("return  1", false), ("return 2 ", true)] {
        let store = Store::memory()?;
        std::fs::write(&path, "return 1 ").unwrap();
        store.prepare(root.to_str().unwrap(), crate::ENGINE_HASH)?;
        store.observe_loaded_file(path.to_str().unwrap(), Some("return 1 "))?;
        std::fs::write(&path, replacement).unwrap();
        // Simulate two writes in one filesystem clock tick, including Unix
        // ctime. Keep the original digests and the new bytes on disk.
        {
            let mut inputs = store.inputs.borrow_mut();
            let snapshot = Rc::make_mut(inputs.snapshot.as_mut().unwrap());
            snapshot.files.get_mut(&path).unwrap().stamp = crate::inputs::Stamp::at(&path);
        }
        let result = store.commit();
        if conflict {
            assert!(matches!(result, Err(crate::CoreError::InputConflict(_))));
        } else {
            result?;
        }
    }
    std::fs::remove_dir_all(root).unwrap();
    Ok(())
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
fn changed_code_refreshes_policy_and_an_incompatible_engine_needs_a_new_cache() {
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
            .save_cell(
                CellFormula {
                    operation: crate::storage::cell_operation::Operation::Literal(
                        crate::storage::cell_operation::Datum::String("previous model".into()),
                    ),
                    inputs: vec![],
                },
                crate::storage::cells::test_result(serde_json::json!(1)),
            )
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
            .save_cell(
                CellFormula {
                    operation: crate::storage::cell_operation::Operation::Literal(
                        crate::storage::cell_operation::Datum::String("new model".into()),
                    ),
                    inputs: vec![],
                },
                crate::storage::cells::test_result(serde_json::json!(1)),
            )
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
        let error = Store::open(&database).err().unwrap().to_string();
        assert!(error.contains("incompatible TypeQL database"), "{error}");
        let store = Store::open(&directory.join("rebuilt.redb")).unwrap();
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
fn published_names_survive_rebinding_without_a_session() -> Result<()> {
    use crate::read_model::{
        DisplayRequest, DisplayTarget, ExplorerOutput, ExplorerRequest, ExpressionRead,
        ExpressionView, Reference, SavedDisplayScope,
    };
    use crate::semantic_plan::identity::BuiltinKind;
    use typeql_protocol::protocol::SavedAddress;

    let mut engine = crate::Engine::memory()?;
    engine.command(crate::Transaction::Begin)?;
    let number = put_test_type(&engine, BuiltinKind::Number);
    let path = "/virtual/published.lua";
    set_test_imports(&engine, path, &["types"]);
    let store = &engine.0.store;
    store.cell_bind("types", "Old", &number)?;
    engine.command(crate::Transaction::Commit)?;
    let old = engine.published()?;
    engine.command(crate::Transaction::Begin)?;
    engine.0.store.cell_bind("types", "New", &number)?;
    engine.0.store.cell_unbind("types", "Old")?;
    engine.command(crate::Transaction::Commit)?;
    let new = engine.published()?;
    drop(engine);

    crate::context::without_session(|| {
        for (snapshot, alias) in [(&old, "Old"), (&new, "New"), (&old, "Old")] {
            let Some(ExpressionView::Fact { r#type, .. }) = snapshot.expression(ExpressionRead {
                path: path.into(),
                expression: "7".into(),
                reference: Some(Reference::Literal(crate::datum::Datum::Integer(7))),
                declaration: None,
                sdk_callables: vec![],
                sdk_exports: vec![],
            })? else {
                panic!("expected a typed literal");
            };
            assert_eq!(r#type.name, alias);

            let request = DisplayRequest {
                selector: DisplayTarget::Name {
                    saved: SavedAddress {
                        cell: number.cell.to_string(),
                        namespace: "types".into(),
                        name: alias.into(),
                        domain: None,
                    },
                },
                scope: Some(SavedDisplayScope {
                    path: Some(path.into()),
                    ..Default::default()
                }),
                max_lag: None,
            };
            let ExplorerOutput::Dimension(view) = snapshot.explorer(ExplorerRequest::Display(request))? else {
                panic!("expected dimension display");
            };
            assert_eq!(serde_json::to_value(view).unwrap()["dimension"]["type"]["name"], alias);
        }
        Ok(())
    })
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
            .0
            .store
            .names()
            .visible_types(file)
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
        .save_cell(
            CellFormula {
                operation: crate::storage::cell_operation::Operation::fixture(
                    "input".into(),
                    crate::storage::cell_operation::Datum::Integer(1),
                ),
                inputs: vec![],
            },
            crate::storage::cells::test_result(serde_json::json!(1)),
        )
        .unwrap();
    let name = CellNameKey::object("test", "value");
    let output = store
        .save_cell(
            CellFormula {
                operation: crate::storage::cell_operation::Operation::fixture(
                    "output".into(),
                    crate::storage::cell_operation::Datum::Null,
                ),
                inputs: vec![
                    CellInput::Cell(input.clone()),
                    CellInput::Name(name.clone()),
                ],
            },
            crate::storage::cells::test_result(serde_json::json!(1)),
        )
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
    let selected = store.resolved_id(&output).unwrap();
    assert_ne!(selected, output);
    assert_eq!(store.cell_refcount(&input).unwrap(), 2);
    assert_eq!(
        store.cell_users(&input).unwrap().into_iter().collect::<BTreeSet<_>>(),
        BTreeSet::from([CellUser::Cell(output), CellUser::Cell(selected)]),
    );
    assert_eq!(store.cell_refcount(&selected).unwrap(), 1);
    assert_eq!(store.cell_users(&selected).unwrap(), [CellUser::Resolution(output)]);
    assert_eq!(store.cell_refcount(&output).unwrap(), 1);
    assert_eq!(
        store.name_users(&name).unwrap(),
        vec![CellUser::Cell(output.clone())]
    );
    store.abort().unwrap();
    store.begin().unwrap();
    assert!(store.formula(&input).unwrap().is_none());
    assert!(store.formula(&output).unwrap().is_none());
    assert!(store.formula(&selected).unwrap().is_none());
    assert!(store.cell_users(&selected).unwrap().is_empty());
    assert_eq!(store.cell_refcount(&selected).unwrap(), 0);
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
