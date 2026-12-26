//! A project may use its own checkout as the SDK.
use super::*;

#[test]
fn shared_sdk_worker_keeps_project_edits_and_reloads_sdk_code() {
    let fixture = Fixture::new();
    let workspace = Workspace::load(&fixture.root).unwrap();
    assert_eq!(workspace.library, workspace.root);
    let project = fixture.root.join("lua/sample/project.lua");
    let unused = fixture.root.join("lua/sample/unused.lua");
    fs::write(&unused, "local broken =").unwrap();

    let host = Host::start_owned(workspace.clone()).unwrap();
    let files = host.saved_files().unwrap();
    let mut worker = Worker::builder(host.clone());
    let mut session = None;
    for kind in ["String", "Integer"] {
        fs::write(
            &project,
            format!(
                "local ns=tq.namespace('shop')\nns.Item=tq.dimension{{key=tq.Integer}}\ntq.use(ns)\n\
                 ns.Item:with_namespace(ns):declare('field',tq.{kind})\n\
                 local value=ns.Item.field\nreturn true\n"
            ),
        )
        .unwrap();
        files.record(&project, None).unwrap();
        let pending = files.pending().unwrap();
        host.rebuild_begin().unwrap();
        host.refresh(workspace.clone()).recv().unwrap().unwrap();
        worker.build_model(&workspace, &pending).unwrap();
        let result = host.rebuild_finish(true, pending).unwrap();
        assert!(result.committed, "{result:?}");
        assert_eq!(result.modules, ["lua.sample.project"]);
        let process = worker.process.as_ref().unwrap();
        assert!(!process.resources.contains_key(&project));
        assert!(!process.resources.contains_key(&unused));
        assert!(process
            .resources
            .contains_key(&workspace.syntax_helper_path()));
        assert_eq!(*session.get_or_insert(process.session), process.session);

        let at = fixture.request_at("lua/sample/project.lua", "field\nreturn");
        let syntax = syntax::hover(&at.source, at.position).unwrap().unwrap();
        let request = EditorRead::hover_or_definition(
            EditorOperation::Hover,
            &syntax,
            &at.path,
            &at.source,
            None,
        );
        let hover = read_editor(&host, request).unwrap();
        assert!(
            hover["contents"]["value"].as_str().unwrap().contains(kind),
            "{hover}"
        );
    }

    for name in ["lua/typeql/probe.lua", "lua/typeql.lua"] {
        let path = fixture.root.join(name);
        for source in [Some("return 1"), Some("return 22"), None] {
            if let Some(text) = source {
                fs::write(&path, text).unwrap();
            } else {
                fs::remove_file(&path).unwrap();
            }
            worker.warm(&workspace, &host).unwrap();
            let process = worker.process.as_ref().unwrap();
            assert_ne!(session.replace(process.session), Some(process.session));
            assert_eq!(process.resources.contains_key(&path), source.is_some());
        }
    }
}

#[test]
fn shared_sdk_entrypoint_is_not_built_as_a_project_module() {
    let fixture = Fixture::new();
    let workspace = Workspace::load(&fixture.root).unwrap();
    let entry = fixture.root.join("lua/typeql.lua");
    fs::write(&entry, "return require('typeql.init')").unwrap();
    let module = "lua/typeql_extra/model.lua";
    let project = fixture.root.join(module);
    fs::create_dir_all(project.parent().unwrap()).unwrap();
    fs::write(
        &project,
        "local ns=tq.namespace('shop')\nns.Item=tq.dimension{key=tq.Integer}\ntq.use(ns)\n\
         ns.Item:with_namespace(ns):declare('field',tq.Integer)\n\
         local value=ns.Item.field\nreturn true\n",
    )
    .unwrap();
    assert!(!workspace.is_saved_input(&entry));
    assert!(workspace.module_name(&entry).is_none());
    let stamps = workspace.source_stamps().unwrap();
    assert!(!stamps.contains_key(&entry));
    assert!(stamps.contains_key(&project));
    let mut worker = fixture.worker();
    let report = worker.runtime.as_ref().unwrap().rebuild(|| false).unwrap();
    assert_eq!(report["errors"], json!([]), "{report}");
    let modules = report["attempt"]["modules"].as_array().unwrap();
    assert!(modules.iter().any(|name| name == "lua.typeql_extra.model"));
    assert!(!modules.iter().any(|name| name == "lua.typeql"));
    let hover = fixture.hover_at(&mut worker, module, "field\nreturn");
    assert!(hover.to_string().contains("Integer"), "{hover}");

    // A project may also have an ordinary module with this name when its
    // selected SDK lives elsewhere.
    let separate = Workspace {
        root: workspace.root.clone(),
        library: workspace.root.join("external-sdk"),
    };
    assert!(separate.is_saved_input(&entry));
    assert!(separate.source_stamps().unwrap().contains_key(&entry));
    assert_eq!(separate.module_name(&entry).as_deref(), Some("lua.typeql"));
}

#[test]
fn shared_sdk_cold_build_diagnoses_a_broken_project_module() {
    let fixture = Fixture::new();
    let broken = fixture.root.join("lua/sample/broken.lua");
    fs::write(&broken, "local broken =").unwrap();
    let mut worker = fixture.worker();
    let result = diagnostic(&mut worker, &fixture.root, &broken);
    assert!(!result["items"].as_array().unwrap().is_empty(), "{result}");
    let hover = fixture.hover_at(&mut worker, "lua/sample/project.lua", "field\nreturn");
    assert!(hover.to_string().contains("String"), "{hover}");
    fs::write(&broken, "return true").unwrap();
    publish_saved_change(&worker, &broken).unwrap();
    assert_eq!(
        diagnostic(&mut worker, &fixture.root, &broken)["items"],
        json!([])
    );
}

#[test]
fn shared_sdk_script_loads_ordinary_lua_on_demand() {
    let fixture = Fixture::new();
    let workspace = Workspace::load(&fixture.root).unwrap();
    fs::create_dir_all(fixture.root.join(".typeql")).unwrap();
    fs::write(fixture.root.join("lua/sample/unused.lua"), "local broken =").unwrap();
    fs::write(fixture.root.join("lua/helper.lua"), "return 42").unwrap();
    fs::write(
        fixture.root.join(".typeql/script.lua"),
        "assert(require('helper')==42)\nprint('loaded')\n",
    )
    .unwrap();
    let output = Command::new(crate::platform::worker_binary().unwrap())
        .current_dir(&fixture.root)
        .args(["--run", ".typeql/script.lua"])
        .env("TYPEQL_SELECTED_LAUNCHER", "test")
        .env_remove("TYPEQL_ROOT")
        .env_remove("TYPEQL_LIBRARY_ROOT")
        .env_remove("TYPEQL_STORE_FILE")
        .output()
        .unwrap();
    crate::workspace_owner::stop(&workspace).unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim_end(),
        "loaded"
    );
}
