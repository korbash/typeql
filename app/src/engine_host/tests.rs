use super::*;
use std::{io::BufReader, os::unix::net::UnixStream, time::Duration};
struct Client {
    session: u64,
    engine: u64,
    input: BufReader<UnixStream>,
    output: UnixStream,
}
impl Client {
    fn new(host: &Host) -> Self {
        Self::bind(host, true)
    }
    fn bind(host: &Host, builder: bool) -> Self {
        let endpoint = host.connect().unwrap();
        let mut client = Self {
            session: endpoint.session,
            engine: 0,
            input: BufReader::new(endpoint.stream.try_clone().unwrap()),
            output: endpoint.stream,
        };
        let reply = client
                .call(json!({"operation":"transport","method":"handshake","version":VERSION,"engine_hash":typeql_core::ENGINE_HASH}));
        assert!(reply.ok);
        client.engine = host
            .bind(client.session, builder)
            .recv()
            .unwrap()
            .unwrap()
            .engine;
        client
    }
    fn call(&mut self, call: Value) -> Reply {
        self.batch(vec![call]).remove(0)
    }
    fn notify(&mut self, call: Value) {
        let packet = Call {
            notification: true,
            session: self.session,
            engine: self.engine,
            call,
        };
        engine::write(&mut self.output, &[packet]).unwrap();
    }
    fn batch(&mut self, calls: Vec<Value>) -> Vec<Reply> {
        let calls: Vec<_> = calls
            .into_iter()
            .map(|call| Call {
                notification: false,
                session: self.session,
                engine: self.engine,
                call,
            })
            .collect();
        engine::write(&mut self.output, &calls).unwrap();
        protocol::read_frame_with(&mut self.input, engine::decode)
            .unwrap()
            .unwrap()
    }
    fn command(&mut self, method: &str) {
        let reply = self.call(json!({"operation":"storage","method":method}));
        assert!(reply.ok, "{:?}", reply.error);
    }
}
fn fixture_workspace(root: PathBuf) -> Workspace {
    let library = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_owned();
    Workspace {
        root,
        library,
        entrypoint: "project".into(),
    }
}
fn fixture() -> (PathBuf, Host) {
    let root = std::env::temp_dir().join(format!("typeql-host-test-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let host = Host::start_owned(fixture_workspace(root.clone())).unwrap();
    (root, host)
}
fn save_probe(path: &std::path::Path, value: &str) -> Value {
    json!({
        "operation":"storage","method":"module_save","name":"probe","path":path,
        "output":{"kind":"Literal","value":value},
        "callables":{},"requires":[],"conservative":[]
    })
}

fn read_probe(path: &std::path::Path) -> Value {
    json!({"operation":"storage","method":"module_get","name":"probe","path":path})
}

fn probe_path(root: &std::path::Path) -> PathBuf {
    let path = root.join("probe.lua");
    std::fs::write(&path, "return true").unwrap();
    path
}

#[test]
fn repeated_binding_preserves_references_but_executor_rebind_resets_them() {
    let (root, host) = fixture();
    let first = host.connect().unwrap();
    let a = host.bind(first.session, true).recv().unwrap().unwrap();
    let b = host.bind(first.session, true).recv().unwrap().unwrap();
    assert!(a.reset);
    assert!(!b.reset);
    assert_eq!(a.engine, b.engine);
    let second = host.connect().unwrap();
    assert!(
        host.bind(second.session, true)
            .recv()
            .unwrap()
            .unwrap()
            .reset
    );
    assert!(
        host.bind(first.session, true)
            .recv()
            .unwrap()
            .unwrap()
            .reset
    );
    assert!(
        !host
            .bind(first.session, true)
            .recv()
            .unwrap()
            .unwrap()
            .reset
    );
    drop(first);
    drop(second);
    drop(host);
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn disconnected_writer_aborts_and_unblocks_another_session() {
    let (root, host) = fixture();
    let path = probe_path(&root);
    let mut first = Client::new(&host);
    let mut second = Client::new(&host);
    first.command("begin");
    assert!(first.call(read_probe(&path)).ok);
    assert!(first.call(save_probe(&path, "aborted")).ok);
    let read = read_probe(&path);
    let save = save_probe(&path, "committed");
    let (send, receive) = mpsc::channel();
    let waiter = std::thread::spawn(move || {
        second.command("begin");
        let result = second.call(read);
        assert!(second.call(save).ok);
        second.command("commit");
        send.send(result).unwrap();
    });
    assert!(receive.recv_timeout(Duration::from_millis(20)).is_err());
    drop(first);
    let received = receive.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(received.ok, "{:?}", received.error);
    assert!(received.value["output"].is_null(), "{}", received.value);
    waiter.join().unwrap();
    assert_eq!(host.stats().unwrap()["aborts"], 1);
    let mut third = Client::new(&host);
    third.command("begin");
    let saved = third.call(read_probe(&path));
    assert!(saved.ok, "{:?}", saved.error);
    assert_eq!(saved.value["output"]["value"], "committed");
    third.command("commit");
    drop((third, host));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn engine_planning_panic_aborts_rebuild_and_keeps_owner_available() {
    let (root, host) = fixture();
    let path = root.join("project.lua");
    std::fs::write(&path, "return true").unwrap();
    let files = host.saved_files().unwrap();
    files.record(&path, None).unwrap();
    let pending = files.pending().unwrap();
    assert!(!pending.is_empty());

    assert!(host.published().is_ok());
    host.rebuild_begin().unwrap();
    let failure = host
        .run_module_plan(
            ModulePath {
                name: "panic-during-module-plan".into(),
                path: crate::platform::normalized(&path),
            },
            || Ok(()),
            |_| unreachable!("module executed after planning panic"),
        )
        .unwrap_err();
    assert_eq!(failure.reason, crate::saved::FailureReason::Internal);
    assert_eq!(
        failure.message,
        "Semantic engine panicked: injected engine module planning panic"
    );
    let aborted = host.rebuild_finish(true, pending.clone()).unwrap();
    assert!(!aborted.committed);
    assert_eq!(aborted.error.unwrap().to_string(), failure.message);
    assert_eq!(files.pending().unwrap(), pending);
    assert!(host.stats().is_ok());
    assert!(host.published().is_ok());

    let workspace = fixture_workspace(root.clone());
    host.rebuild_begin().unwrap();
    host.refresh(workspace.clone()).recv().unwrap().unwrap();
    let mut worker = crate::worker::Worker::builder(host.clone());
    worker.build_model(&workspace).unwrap();
    let rebuilt = host.rebuild_finish(true, pending).unwrap();
    assert!(rebuilt.committed, "{:?}", rebuilt.error);
    assert!(files.pending().unwrap().is_empty());
    drop((worker, host));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_failed_module_notification_aborts_the_saved_rebuild() {
    let (root, host) = fixture();
    let mut client = Client::new(&host);
    let start_rebuild = || {
        host.rebuild_begin().unwrap();
        host.refresh(fixture_workspace(root.clone()))
            .recv()
            .unwrap()
            .unwrap();
    };
    start_rebuild();
    client.notify(json!({
        "operation": "transport",
        "method": "module_finished",
        "name": "missing",
        "success": true,
    }));
    client.command("stats");
    let failed = host.rebuild_finish(true, BTreeMap::new()).unwrap();
    assert!(!failed.committed);
    assert_eq!(
        failed.error.unwrap().to_string(),
        "unbalanced declaration execution"
    );
    start_rebuild();
    client.notify(json!({
        "operation": "transport",
        "method": "module_finished",
        "name": "missing",
        "success": true,
    }));
    client.command("stats"); // A transport barrier puts the failure before planning.
    let nested = client.call(read_probe(&probe_path(&root)));
    assert_eq!(
        nested.error.unwrap().message,
        "unbalanced declaration execution"
    );
    let mut executed = 0;
    let planned = host.run_module_plan(
        ModulePath {
            name: "project".into(),
            path: crate::platform::normalized(&root.join("project.lua")),
        },
        || Ok(()),
        |_| {
            executed += 1;
            Ok(ModuleCompletion::ProjectLoaded)
        },
    );
    assert_eq!(
        executed, 0,
        "the planner scheduled work after a failed notification"
    );
    assert_eq!(
        planned.unwrap_err().message,
        "unbalanced declaration execution"
    );
    assert!(
        !host
            .rebuild_finish(false, BTreeMap::new())
            .unwrap()
            .committed
    );
    let mut observer = Client::bind(&host, false);
    start_rebuild();
    observer.notify(json!({
        "operation": "transport",
        "method": "module_finished",
        "name": "missing",
        "success": true,
    }));
    observer.command("stats");
    assert!(
        host.rebuild_finish(true, BTreeMap::new())
            .unwrap()
            .committed
    );
    drop(observer);
    start_rebuild();
    assert!(
        host.rebuild_finish(true, BTreeMap::new())
            .unwrap()
            .committed
    );
    drop((client, host));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn batches_preserve_order_and_session_ownership() {
    let (root, host) = fixture();
    let path = probe_path(&root);
    let mut client = Client::new(&host);
    let replies = client.batch(vec![
        json!({"operation":"storage","method":"begin"}),
        read_probe(&path),
        save_probe(&path, "first"),
        save_probe(&path, "second"),
        json!({"operation":"storage","method":"commit"}),
    ]);
    assert!(replies.iter().all(|r| r.ok));
    assert_eq!(replies[2].value["value"], "first");
    assert_eq!(replies[3].value["value"], "second");
    client.command("begin");
    let saved = client.call(read_probe(&path));
    assert!(saved.ok, "{:?}", saved.error);
    assert_eq!(saved.value["output"]["value"], "second");
    client.command("commit");
    client.session += 100;
    let rejected = client.call(read_probe(&path));
    assert!(!rejected.ok);
    assert_eq!(rejected.error.unwrap().code, "invalid-request");
    drop((client, host));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn failed_write_is_reported_at_its_boundary_and_rolls_back_the_callback() {
    for synchronous in [true, false] {
        let (root, host) = fixture();
        let library = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .to_owned();
        let workspace = Workspace {
            root: root.clone(),
            library,
            entrypoint: "project".into(),
        };
        let script = root.join("fault.lua");
        std::fs::write(&script,r#"local N=require('typeql.native')
local tq,J=require('typeql'),require('typeql.json')
local ns=tq.namespace('fault_fixture');ns.Row=tq.dimension()
require('typeql.runtime.declarations').flush()
local invalid=SYNCHRONOUS and {operation='storage',method='module_save',name='fault_fixture',path=debug.getinfo(1,'S').source:sub(2),
  output={kind='Symbolic',value={shape='Dimension',input='@typeql:missing-fault-fixture'}},
  callables=J.object(),requires=J.array(),conservative=J.array()} or {operation='module_graph',method='invalid-fault-fixture'}
assert(pcall(SYNCHRONOUS and N.request or N.emit,invalid)==not SYNCHRONOUS,'only synchronous writes fail at the call')
assert(pcall(N.request,{operation='storage',method='input_versions'})==not SYNCHRONOUS)
local f=assert(io.open('callback-completed','w'));f:write('yes');f:close()
    "#.replace("SYNCHRONOUS", if synchronous { "true" } else { "false" })).unwrap();
        let mut probe = Client::new(&host);
        probe.command("begin");
        assert!(
            probe
                .call(json!({"operation":"storage","method":"input_versions"}))
                .ok
        );
        probe.command("abort");
        drop(probe);
        let mut command = std::process::Command::new(crate::platform::worker_binary().unwrap());
        workspace.configure(&mut command);
        command
            .arg("worker")
            .arg("--run")
            .arg(&script)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::inherit());
        let status = crate::worker::run_remote_with_host(&host, &mut command).unwrap();
        assert!(!status.success());
        assert!(root.join("callback-completed").is_file());
        let mut client = Client::new(&host);
        client.command("begin");
        assert!(
            client
                .call(json!({"operation":"storage","method":"input_versions"}))
                .ok
        );
        let published = host.published.read().unwrap();
        let exported = published
            .as_ref()
            .unwrap()
            .inspect(typeql_core::read_model::InspectTarget::Namespace {
                namespace: "fault_fixture".into(),
                name: Some("Row".into()),
            })
            .unwrap();
        let exported = serde_json::to_value(exported).unwrap();
        assert_eq!(exported, json!([]));
        drop(published);
        client.command("commit");
        drop(client);
        drop(host);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn writes_and_module_reads_require_an_explicit_begin_after_connect_and_abort() {
    let (root, host) = fixture();
    let path = probe_path(&root);
    let mut c = Client::new(&host);
    assert_eq!(
        c.call(read_probe(&path)).error.unwrap().message,
        "explicit begin required"
    );
    assert_eq!(
        c.call(save_probe(&path, "before begin"))
            .error
            .unwrap()
            .message,
        "explicit begin required"
    );
    c.command("begin");
    assert!(c.call(read_probe(&path)).ok);
    assert!(c.call(save_probe(&path, "aborted")).ok);
    c.command("abort");
    assert!(!c.call(read_probe(&path)).ok);
    assert!(!c.call(json!({"operation":"storage","method":"commit"})).ok);
    c.command("begin");
    let probe = c.call(read_probe(&path));
    assert!(probe.ok, "{:?}", probe.error);
    assert!(probe.value["output"].is_null());
    c.command("commit");
    drop((c, host));
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn oversized_reply_returns_an_error_instead_of_holding_the_session() {
    let (root, host) = fixture();
    let mut c = Client::new(&host);
    let path = root.join("large.lua");
    std::fs::write(&path, "return true").unwrap();
    c.command("begin");
    assert!(
        c.call(json!({"operation":"storage","method":"file","path":path}))
            .ok
    );
    let output = "x".repeat(6 * 1024 * 1024);
    assert!(c.call(json!({"operation":"storage","method":"module_save","name":"large",
            "path":path,"output":{"kind":"Literal","value":output},"callables":{},"requires":[],"conservative":[]})).ok);
    let request = json!({"operation":"storage","method":"module_get","name":"large","path":path});
    assert!(c.call(request.clone()).ok);
    // A batch can exceed the frame bound even though each reply fits.
    let calls = vec![request; 3];
    c.input
        .get_ref()
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let replies = c.batch(calls);
    assert!(replies
        .iter()
        .all(|r| !r.ok && r.error.as_ref().unwrap().code == "resource-limit"));
    c.command("abort");
    drop((c, host));
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn external_sigkill_rolls_back_an_uncommitted_module_result() {
    let (root, host) = fixture();
    let script = root.join("killed.lua");
    let path = probe_path(&root);
    std::fs::write(&script, r#"
local N,J=require('typeql.native'),require('typeql.json')
local read={operation='storage',method='module_get',name='probe',path=arg[1]}
assert(N.request(read).output.value=='previous')
N.request{operation='storage',method='module_save',name='probe',path=arg[1],
  output={kind='Literal',value='uncommitted'},callables=J.object(),requires=J.array(),conservative=J.array()}
assert(N.request(read).output.value=='uncommitted')
local marker=assert(io.open('probe-written','w'));marker:close();while true do end
"#).unwrap();
    // Script binding records its input inventory before opening the command.
    // Take the rollback baseline after that startup, as for the killed run.
    let startup = host.connect().unwrap();
    host.bind_script(startup.session).unwrap();
    drop(startup);
    let mut before = Client::new(&host);
    before.command("begin");
    assert!(before.call(read_probe(&path)).ok);
    assert!(before.call(save_probe(&path, "previous")).ok);
    before.command("commit");
    drop(before);
    let endpoint = host.connect().unwrap();
    let engine = host.bind_script(endpoint.session).unwrap();
    let library = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_owned();
    let workspace = Workspace {
        root: root.clone(),
        library,
        entrypoint: "project".into(),
    };
    let mut command = std::process::Command::new(crate::platform::worker_binary().unwrap());
    workspace.configure(&mut command);
    command
        .args(["worker", "--run"])
        .arg(script)
        .arg(&path)
        .env("TYPEQL_ENGINE_SESSION", endpoint.session.to_string())
        .env("TYPEQL_ENGINE_ID", engine.to_string())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    crate::worker::inherit(&mut command, &endpoint).unwrap();
    let mut child = command.spawn().unwrap();
    drop(command);
    drop(endpoint);
    // Startup validates SDK inputs and can contend with parallel builds.
    // Measure crash recovery separately from that readiness wait.
    let startup_deadline = Instant::now() + Duration::from_secs(30);
    while !root.join("probe-written").exists() {
        if child.try_wait().unwrap().is_some() || Instant::now() >= startup_deadline {
            let _ = child.kill();
            let output = child.wait_with_output().unwrap();
            panic!(
                "module save worker did not become ready: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let before = host.stats().unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    child.kill().unwrap();
    child.wait().unwrap();
    while host.stats().unwrap()["aborts"].as_u64().unwrap() == before["aborts"].as_u64().unwrap() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(2));
    }
    let mut c = Client::new(&host);
    c.command("begin");
    let probe = c.call(read_probe(&path));
    assert!(probe.ok, "{:?}", probe.error);
    assert_eq!(probe.value["output"]["value"], "previous");
    c.command("abort");
    drop((c, host));
    std::fs::remove_dir_all(root).unwrap();
}
