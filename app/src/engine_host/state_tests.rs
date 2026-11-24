use super::*;
use crate::engine_host::tests::{fixture, fixture_workspace};

#[test]
fn sdk_navigation_revisions_keep_cached_source_positions_until_publication() {
    let root = std::env::temp_dir().join(format!("typeql-sdk-index-{}", uuid::Uuid::new_v4()));
    let library = root.join("sdk");
    let path = library.join("lua/typeql/init.lua");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        library.join("sdk.json"),
        include_bytes!("../../../sdk.json"),
    )
    .unwrap();
    let source = "local M = {}\nfunction M.example() end\nreturn M\n";
    std::fs::write(&path, source).unwrap();
    let workspace = Workspace {
        library,
        ..fixture_workspace(root.clone())
    };
    let host = Host::start_owned(workspace.clone()).unwrap();
    let publish = || {
        host.rebuild_begin().unwrap();
        host.refresh(workspace.clone()).recv().unwrap().unwrap();
        assert!(
            host.rebuild_finish(true, BTreeMap::new())
                .unwrap()
                .committed
        );
        host.published_revision().unwrap().sdk
    };
    let first = publish();
    let line = |index: &SdkIndex| {
        let (callables, exports) = index.entries();
        assert_eq!(exports, ["example"]);
        assert_eq!(callables[0].name, "example");
        callables[0].line
    };
    assert_eq!(line(&first), 2);
    std::fs::write(root.join("project.lua"), "return true").unwrap();
    assert!(Arc::ptr_eq(&first, &publish()));

    std::fs::write(&path, format!("-- Added comment\n{source}")).unwrap();
    assert!(Arc::ptr_eq(&first, &host.published_revision().unwrap().sdk));
    assert_eq!(line(&first), 2);
    let second = publish();
    assert!(!Arc::ptr_eq(&first, &second));
    assert_eq!(line(&second), 3);
    assert_eq!(line(&first), 2);

    drop(host);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn private_engine_commit_keeps_the_saved_publication() {
    let (root, host) = fixture();
    drop(host);
    let workspace = fixture_workspace(root.clone());
    let mut state = State::new(workspace.clone(), None).unwrap();
    state.start_rebuild().unwrap();
    let snapshot =
        crate::inputs::Snapshot::scan(&workspace.root, Some(&workspace.library), &[], None, &[])
            .unwrap();
    state.refresh(workspace, snapshot).unwrap();
    assert!(state.end_rebuild(true, BTreeMap::new()).unwrap().committed);

    let id = 2;
    let session = 3;
    state.engines.insert(
        id,
        OwnedEngine {
            engine: Engine::memory().unwrap(),
            owner: None,
            retired: true,
            executor_session: None,
            context_generation: 0,
            script_previous_inputs: None,
        },
    );
    state.sessions.insert(
        session,
        Session {
            engine: Some(id),
            binding: None,
            builder: false,
            script: Some(ScriptEnvironment::Inherited),
            handshake: true,
            aborted: false,
            cancel: Default::default(),
        },
    );
    for request in [
        StorageRequest::Begin { script_path: None },
        StorageRequest::Commit {},
    ] {
        state
            .execute(
                session,
                id,
                Ok(IncomingRequest::Lua(LuaRequest::Storage(request))),
                false,
            )
            .unwrap();
    }
    assert_eq!(
        state
            .published
            .read()
            .unwrap()
            .as_ref()
            .unwrap()
            .model
            .revision()
            .unwrap(),
        1
    );
    drop(state);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn another_session_cannot_finish_the_rebuild_unit() {
    let (root, host) = fixture();
    drop(host);
    let workspace = fixture_workspace(root.clone());
    let mut state = State::new(workspace, None).unwrap();
    state.start_rebuild().unwrap();
    for session in [2, 3] {
        state.sessions.insert(
            session,
            Session {
                engine: Some(1),
                binding: None,
                builder: true,
                script: None,
                handshake: true,
                aborted: false,
                cancel: Default::default(),
            },
        );
    }
    for closing in [StorageRequest::Commit {}, StorageRequest::Abort {}] {
        state.engines.get_mut(&1).unwrap().owner = Some(2);
        let result = state.execute(
            3,
            1,
            Ok(IncomingRequest::Lua(LuaRequest::Storage(closing))),
            true,
        );
        assert_eq!(
            result.unwrap_err().to_string(),
            "command belongs to another session"
        );
        assert_eq!(state.engines[&1].owner, Some(2));
        assert!(!state.sessions[&3].aborted);
    }
    drop(state);
    std::fs::remove_dir_all(root).unwrap();
}
