//! Run in isolation with --nocapture --test-threads=1 to compare RSS samples.
use super::*;
use std::fs;

fn rss_kib(pid: u32) -> Option<u64> {
    fs::read_to_string(format!("/proc/{pid}/status"))
        .ok()?
        .lines()
        .find(|line| line.starts_with("VmRSS:"))?
        .split_whitespace()
        .nth(1)?
        .parse()
        .ok()
}

#[test]
fn repeated_local_edits_retire_declaration_addresses() {
    let workspace = Workspace {
        root: std::env::temp_dir().join(format!("typeql-handles-{}", uuid::Uuid::new_v4())),
        library: Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .into(),
    };
    fs::create_dir(&workspace.root).unwrap();
    let host = Host::start_owned(workspace.clone()).unwrap();
    let mut worker = Worker::builder(host.clone());
    let files = host.saved_files().unwrap();
    let path = workspace.root.join("project.lua");
    let mut previous = None;
    for edit in 1..=300 {
        fs::write(
            &path,
            format!(
                r#"local ns=tq.namespace('test')
tq.set_default_namespace(ns)
tq.use(ns)
local Deal=tq.dimension{{key=tq.Integer}}
ns.Deal=Deal
Deal:declare('amount',tq.Integer)
Deal.adjusted=Deal.amount+{edit}
return Deal
"#
            ),
        )
        .unwrap();
        files.record(&path, None).unwrap();
        let pending = files.pending().unwrap();
        host.rebuild_begin().unwrap();
        host.refresh(workspace.clone()).recv().unwrap().unwrap();
        worker.build_model(&workspace, &pending).unwrap();
        let result = host.rebuild_finish(true, pending).unwrap();
        assert!(result.committed, "{result:?}");
        assert_eq!(result.modules, ["project"]);
        if edit != 1 && edit % 50 != 0 {
            continue;
        }
        let publication = host.published().unwrap();
        let live_cells = publication.live_cell_count();
        let errors = publication.diagnostics(None).unwrap();
        assert!(errors.is_empty(), "{errors:?}");
        let refs = host.stats().unwrap()["transport_references"]
            .as_u64()
            .unwrap();
        let response = worker
            .raw(&workspace, &host, "reference_stats", json!({}), true)
            .unwrap();
        let lua = &response["result"];
        let pid = worker.process.as_ref().unwrap().child.id();
        eprintln!(
            "edit={edit} cells={live_cells} rust_refs={refs} lua={lua} owner_rss_kib={:?} worker_rss_kib={:?}",
            rss_kib(std::process::id()), rss_kib(pid)
        );
        assert_eq!(refs, 0);
        for key in [
            "symbols",
            "chain_depths",
            "address_fields",
            "revisions",
            "modules",
            "captures",
            "capture_depths",
            "prototypes",
        ] {
            assert_eq!(lua[key], 0, "{key} after edit {edit}: {lua}");
        }
        if let Some(baseline) = previous {
            assert_eq!(live_cells, baseline);
        }
        previous = Some(live_cells);
    }
    drop(files);
    drop(worker);
    drop(host);
    fs::remove_dir_all(&workspace.root).unwrap();
}

#[test]
fn rollback_failure_and_deletion_retire_closures() {
    let workspace = Workspace {
        root: std::env::temp_dir().join(format!("typeql-handles-{}", uuid::Uuid::new_v4())),
        library: Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .into(),
    };
    fs::create_dir(&workspace.root).unwrap();
    let host = Host::start_owned(workspace.clone()).unwrap();
    let mut worker = Worker::builder(host.clone());
    let files = host.saved_files().unwrap();
    let path = workspace.root.join("provider.lua");
    let provider = r#"
local ns=tq.namespace('shop')
tq.set_default_namespace(ns)
tq.use(ns)
local Deal=tq.dimension{key=tq.Integer}
ns.Deal=Deal
Deal:declare('amount',tq.Integer)
local x=Deal.amount+1
ns.make=function(k) return x+k end
"#;
    let failure = format!("{provider}\nerror('bad module')");
    let cancel = Arc::new(AtomicBool::new(false));
    worker.set_cancellation(cancel.clone());
    let mut previous_files = None;
    for (source, commit, retained) in [
        (Some(provider), true, 1),
        (Some(failure.as_str()), true, 0),
        (Some(provider), false, 0),
        (Some(provider), true, 1),
        (None, true, 0),
    ] {
        if let Some(source) = source {
            fs::write(&path, source).unwrap();
        } else {
            fs::remove_file(&path).unwrap();
        }
        files.record(&path, None).unwrap();
        let pending = files.pending().unwrap();
        host.rebuild_begin().unwrap();
        host.refresh(workspace.clone()).recv().unwrap().unwrap();
        worker.build_model(&workspace, &pending).unwrap();
        let result = host.rebuild_finish(commit, pending).unwrap();
        assert_eq!(result.committed, commit, "{result:?}");
        assert_eq!(host.stats().unwrap()["transport_references"], 0);
        let response = worker
            .raw(&workspace, &host, "reference_stats", json!({}), true)
            .unwrap();
        let lua = &response["result"];
        assert_eq!(lua["chain_depths"], 0, "{lua}");
        assert_eq!(lua["address_fields"], 0, "{lua}");
        assert_eq!(lua["modules"], retained, "{lua}");
        assert_eq!(lua["captures"], retained, "{lua}");
        assert_eq!(lua["capture_depths"], retained, "{lua}");
        let registered = lua["source_files"].as_u64().unwrap();
        if source.is_none() {
            assert_eq!(Some(registered + 1), previous_files, "{lua}");
        }
        previous_files = Some(registered);
    }

    // Interrupt while the provider has registered a closure and sent a
    // batch of expressions, before its module execution can finish.
    fs::write(
        &path,
        format!("{provider}\nfor i=1,96 do local ignored=Deal.amount+i end\nwhile true do end"),
    )
    .unwrap();
    files.record(&path, None).unwrap();
    let pending = files.pending().unwrap();
    host.rebuild_begin().unwrap();
    host.refresh(workspace.clone()).recv().unwrap().unwrap();
    let probe = host.clone();
    let signal = cancel.clone();
    let watcher = std::thread::spawn(move || {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(30) {
            if probe.stats().unwrap()["transport_references"]
                .as_u64()
                .unwrap()
                > 0
            {
                signal.store(true, Ordering::Release);
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        signal.store(true, Ordering::Release);
        false
    });
    let result = worker.build_model(&workspace, &pending);
    let saw_live_references = watcher.join().unwrap();
    cancel.store(false, Ordering::Release);
    assert!(saw_live_references, "{result:?}");
    assert_eq!(result.unwrap_err().reason, FailureReason::Cancelled);
    assert!(!host.rebuild_finish(false, pending).unwrap().committed);
    assert_eq!(host.stats().unwrap()["transport_references"], 0);

    fs::write(&path, provider).unwrap();
    files.record(&path, None).unwrap();
    let consumer = workspace.root.join("consumer.lua");
    fs::write(
        &consumer,
        "local ns=tq.use('shop'); ns.Deal:with_namespace(ns).final=ns.make(8)",
    )
    .unwrap();
    files.record(&consumer, None).unwrap();
    let pending = files.pending().unwrap();
    host.rebuild_begin().unwrap();
    host.refresh(workspace.clone()).recv().unwrap().unwrap();
    worker.build_model(&workspace, &pending).unwrap();
    let result = host.rebuild_finish(true, pending).unwrap();
    assert!(result.committed, "{result:?}");
    let errors = host.published().unwrap().diagnostics(None).unwrap();
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(host.stats().unwrap()["transport_references"], 0);
    drop(files);
    drop(worker);
    drop(host);
    fs::remove_dir_all(&workspace.root).unwrap();
}
