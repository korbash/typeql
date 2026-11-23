use super::*;
use crate::engine_host::tests::{fixture, fixture_workspace};

#[test]
fn sdk_navigation_revisions_keep_cached_source_positions_until_publication() {
    let root = std::env::temp_dir().join(format!("typeql-sdk-index-{}", uuid::Uuid::new_v4()));
    let library = root.join("sdk");
    let path = library.join("lua/typeql/init.lua");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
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
        },
    );
    state.sessions.insert(
        session,
        Session {
            engine: Some(id),
            builder: false,
            script: true,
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
