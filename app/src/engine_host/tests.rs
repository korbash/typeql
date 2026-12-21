use super::*;
use crate::protocol;
use std::{io::BufReader, os::unix::net::UnixStream, time::Duration};
use typeql_core::Transaction;
use typeql_protocol::engine::{self, Call, VERSION};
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
        let mut client = Self::from_endpoint(host.connect().unwrap());
        client.engine = host
            .bind(client.session, builder)
            .recv()
            .unwrap()
            .unwrap()
            .engine;
        client
    }
    fn from_endpoint(endpoint: Endpoint) -> Self {
        let mut client = Self {
            session: endpoint.session,
            engine: 0,
            input: BufReader::new(endpoint.stream.try_clone().unwrap()),
            output: endpoint.stream,
        };
        let reply = client
                .call(json!({"operation":"transport","method":"handshake","version":VERSION,"engine_hash":typeql_core::ENGINE_HASH}));
        assert!(reply.ok);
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
pub(super) fn fixture_workspace(root: PathBuf) -> Workspace {
    let library = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_owned();
    Workspace {
        root,
        library,

    }
}
pub(super) fn fixture() -> (PathBuf, Host) {
    let root = std::env::temp_dir().join(format!("typeql-host-test-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let host = Host::start_owned(fixture_workspace(root.clone())).unwrap();
    (root, host)
}
fn save_probe(path: &std::path::Path, value: &str) -> Value {
    json!({
        "operation":"storage","method":"module_save","name":"probe","path":path,
        "output":{"kind":"Literal","value":value},
        "callables":{},"conservative":[]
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

fn start_probe_rebuild(host: &Host, root: &std::path::Path) {
    host.rebuild_begin().unwrap();
    host.refresh(fixture_workspace(root.to_owned()))
        .recv()
        .unwrap()
        .unwrap();
}

#[test]
fn rebuild_cli_rebuild_resets_the_same_executor_after_the_transient_command() {
    let (root, host) = fixture();
    let mut client = Client::new(&host);
    start_probe_rebuild(&host, &root);
    client.command("begin");
    client.command("commit");
    assert!(
        host.rebuild_finish(true, BTreeMap::new())
            .unwrap()
            .committed
    );

    for finish in ["commit", "abort"] {
        let cli = host.bind(client.session, false).recv().unwrap().unwrap();
        assert!(!cli.reset);
        client.command("begin");
        client.command(finish);
        if finish == "commit" {
            client.command("stats");
        }

        start_probe_rebuild(&host, &root);
        let builder = host.bind(client.session, true).recv().unwrap().unwrap();
        assert_eq!(builder.engine, cli.engine);
        assert!(builder.reset, "the connected Lua executor must discard references to the abandoned context after {finish}");
        client.command("begin");
        client.command("commit");
        assert!(
            host.rebuild_finish(true, BTreeMap::new())
                .unwrap()
                .committed
        );
    }
    drop((client, host));
    std::fs::remove_dir_all(root).unwrap();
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
fn begin_rejects_a_preserved_binding_after_another_session_used_the_context() {
    let (root, host) = fixture();
    let mut first = Client::new(&host);
    // The second binding keeps the Lua references of the first one.
    assert!(
        !host
            .bind(first.session, true)
            .recv()
            .unwrap()
            .unwrap()
            .reset
    );
    // Before the first session begins, another session replaces the context.
    let mut second = Client::new(&host);
    second.command("begin");
    second.command("commit");
    let begin = first.call(json!({"operation":"storage","method":"begin"}));
    assert!(!begin.ok);
    assert_eq!(
        begin.error.unwrap().message,
        "engine context changed after binding; bind the engine again"
    );
    // A fresh binding discards the stale references and can begin.
    assert!(
        host.bind(first.session, true)
            .recv()
            .unwrap()
            .unwrap()
            .reset
    );
    first.command("begin");
    first.command("abort");
    drop((first, second, host));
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
    let waiter = {
        let host = host.clone();
        let root = root.clone();
        std::thread::spawn(move || {
            start_probe_rebuild(&host, &root);
            second.command("begin");
            let result = second.call(read);
            assert!(second.call(save).ok);
            second.command("commit");
            assert!(
                host.rebuild_finish(true, BTreeMap::new())
                    .unwrap()
                    .committed
            );
            send.send(result).unwrap();
        })
    };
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
fn module_plan_timeout_interrupts_the_engine_before_rollback_and_allows_retry() {
    use std::sync::atomic::Ordering;

    let (root, host) = fixture();
    let path = root.join("project.lua");
    std::fs::write(&path, "return true").unwrap();
    let files = host.saved_files().unwrap();
    files.record(&path, None).unwrap();
    let pending = files.pending().unwrap();
    let revision = host.published().unwrap().revision().unwrap();
    host.rebuild_begin().unwrap();
    let failure = host
        .run_module_plan(
            vec![ModulePath {
                name: "project".into(),
                path: crate::platform::normalized(&path),
            }],
            || Err(crate::deadline::Deadline::new(crate::deadline::Budget::Rebuild).failure()),
            |_| unreachable!("module executed after deadline"),
        )
        .unwrap_err();
    assert_eq!(failure.reason, crate::saved::FailureReason::TimedOut);
    assert!(host.interrupt().load(Ordering::Acquire));
    assert!(!host.rebuild_finish(false, pending.clone()).unwrap().committed);
    // Same reset point as the owner after finishing the failed attempt.
    host.interrupt().store(false, Ordering::Release);
    assert_eq!(host.published().unwrap().revision().unwrap(), revision);
    assert_eq!(files.pending().unwrap(), pending);

    let workspace = fixture_workspace(root.clone());
    host.rebuild_begin().unwrap();
    host.refresh(workspace.clone()).recv().unwrap().unwrap();
    let mut worker = crate::worker::Worker::builder(host.clone());
    worker.build_model(&workspace, &pending).unwrap();
    assert!(host.rebuild_finish(true, pending).unwrap().committed);
    assert!(files.pending().unwrap().is_empty());
    drop(files);
    drop((worker, host));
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
    PANICS
        .lock()
        .unwrap()
        .insert(root.clone(), PanicPoint::Plan);
    let failure = host
        .run_module_plan(
            vec![ModulePath {
                name: "project".into(),
                path: crate::platform::normalized(&path),
            }],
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
    worker.build_model(&workspace, &files.pending().unwrap()).unwrap();
    let rebuilt = host.rebuild_finish(true, pending).unwrap();
    assert!(rebuilt.committed, "{:?}", rebuilt.error);
    assert!(files.pending().unwrap().is_empty());
    drop(files);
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
        vec![ModulePath {
            name: "project".into(),
            path: crate::platform::normalized(&root.join("project.lua")),
        }],
        || Ok(()),
        |_| {
            executed += 1;
            Ok(ModuleCompletion::Executed)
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
    start_probe_rebuild(&host, &root);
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
    assert!(
        host.rebuild_finish(true, BTreeMap::new())
            .unwrap()
            .committed
    );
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

        };
        let script = root.join("fault.lua");
        std::fs::write(&script,r#"local N=require('typeql.native')
local tq,J=require('typeql'),require('typeql.json')
local ns=tq.namespace('fault_fixture');ns.Row=tq.dimension{key=tq.Integer}
require('typeql.runtime.declarations').flush()
local invalid=SYNCHRONOUS and {operation='storage',method='module_save',name='fault_fixture',path=debug.getinfo(1,'S').source:sub(2),
  output={kind='Symbolic',value={shape='Dimension',input='@typeql:missing-fault-fixture'}},
  callables=J.object(),conservative=J.array()} or {operation='module_graph',method='invalid-fault-fixture'}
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
            .model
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
            "path":path,"output":{"kind":"Literal","value":output},"callables":{},"conservative":[]})).ok);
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
  output={kind='Literal',value='uncommitted'},callables=J.object(),conservative=J.array()}
assert(N.request(read).output.value=='uncommitted')
local marker=assert(io.open('probe-written','w'));marker:close();while true do end
"#).unwrap();
    // Seed the durable result using the saved rebuild that owns publication.
    start_probe_rebuild(&host, &root);
    let mut before = Client::new(&host);
    before.command("begin");
    assert!(before.call(read_probe(&path)).ok);
    assert!(before.call(save_probe(&path, "previous")).ok);
    before.command("commit");
    assert!(
        host.rebuild_finish(true, BTreeMap::new())
            .unwrap()
            .committed
    );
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

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) enum PanicPoint {
    Plan,
    RebuildBegin,
    Finish(Transaction),
    AfterDurableCommit,
}

static PANICS: Mutex<BTreeMap<PathBuf, PanicPoint>> = Mutex::new(BTreeMap::new());

pub(super) fn inject(root: &std::path::Path, point: PanicPoint) {
    let inject = {
        let mut panics = PANICS.lock().unwrap();
        if panics.get(root) == Some(&point) {
            panics.remove(root);
            true
        } else {
            false
        }
    };
    if inject {
        match point {
            PanicPoint::Plan => panic!("injected engine module planning panic"),
            _ => panic!("injected engine request panic"),
        }
    }
}

#[test]
fn engine_rebuild_begin_panic_rolls_back_and_keeps_next_request_available() {
    let (root, host) = fixture();
    PANICS
        .lock()
        .unwrap()
        .insert(root.clone(), PanicPoint::RebuildBegin);
    assert_eq!(
        host.rebuild_begin().unwrap_err(),
        "Semantic engine panicked: injected engine request panic"
    );
    assert!(host.stats().is_ok());
    host.rebuild_begin().unwrap();
    host.refresh(fixture_workspace(root.clone()))
        .recv()
        .unwrap()
        .unwrap();
    assert!(
        host.rebuild_finish(true, BTreeMap::new())
            .unwrap()
            .committed
    );
    drop(host);
    std::fs::remove_dir_all(root).unwrap();
}

fn rebuild_finish_panic(success: bool, command: Transaction) {
    let (root, host) = fixture();
    let path = root.join("project.lua");
    std::fs::write(
        &path,
        "tq.namespace('probe').added=tq.String;return true",
    )
    .unwrap();
    let files = host.saved_files().unwrap();
    files.record(&path, None).unwrap();
    let pending = files.pending().unwrap();
    let workspace = fixture_workspace(root.clone());
    let mut worker = crate::worker::Worker::builder(host.clone());
    let revision = files.revision().unwrap();
    let before = host.published().unwrap().cells().unwrap();
    let begin = |worker: &mut crate::worker::Worker| {
        host.rebuild_begin().unwrap();
        host.refresh(workspace.clone()).recv().unwrap().unwrap();
        worker.build_model(&workspace, &files.pending().unwrap()).unwrap();
    };
    begin(&mut worker);
    PANICS
        .lock()
        .unwrap()
        .insert(root.clone(), PanicPoint::Finish(command));
    let failure = host.rebuild_finish(success, pending.clone()).err().unwrap();
    assert_eq!(
        failure,
        "Semantic engine panicked: injected engine request panic"
    );
    assert_eq!(files.pending().unwrap(), pending);
    assert_eq!(files.revision().unwrap(), revision);
    assert_eq!(host.published().unwrap().cells().unwrap(), before);
    begin(&mut worker);
    assert!(host.rebuild_finish(true, pending).unwrap().committed);
    assert!(files.pending().unwrap().is_empty());
    assert!(host
        .published()
        .unwrap()
        .names()
        .unwrap()
        .iter()
        .any(|(_, name, _)| name == "added"));
    drop(files);
    drop((worker, host));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn engine_rebuild_commit_panic_rolls_back_and_keeps_next_request_available() {
    rebuild_finish_panic(true, Transaction::Commit);
}

#[test]
fn engine_rebuild_abort_panic_rolls_back_and_keeps_next_request_available() {
    rebuild_finish_panic(false, Transaction::Abort);
}

#[test]
fn engine_rebuild_waits_for_saved_script_without_resetting_its_inputs() {
    let (root, host) = fixture();
    let path = root.join("input.lua");
    std::fs::write(&path, "return 1").unwrap();
    let mut script = Client::from_endpoint(host.connect().unwrap());
    script.engine = host.bind_script(script.session).unwrap();
    assert_eq!(script.engine, 1);
    script.command("begin");
    assert!(
        script
            .call(json!({"operation":"storage","method":"file","path":path,"loaded_source":"return 1"}))
            .ok
    );
    let (answer, mut result) = oneshot::channel();
    host.sender.send(Message::RebuildBegin(answer)).unwrap();
    assert!(host.stats().is_ok());
    assert_eq!(result.try_recv(), Err(oneshot::error::TryRecvError::Empty));
    std::fs::write(&path, "return 2").unwrap();
    let commit = script.call(json!({"operation":"storage","method":"commit"}));
    assert_eq!(
        commit.error.unwrap().message,
        format!(
            "source changed during a semantic command; restart its owner ({})",
            path.display()
        )
    );
    drop(script);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let ready =
        runtime.block_on(async { tokio::time::timeout(Duration::from_secs(3), result).await });
    assert_eq!(ready.unwrap().unwrap(), Ok(()));
    host.refresh(fixture_workspace(root.clone()))
        .recv()
        .unwrap()
        .unwrap();
    assert!(
        host.rebuild_finish(true, BTreeMap::new())
            .unwrap()
            .committed
    );
    assert!(host.stats().is_ok());
    drop(host);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn engine_saved_script_validates_inputs_after_rebuild() {
    let (root, host) = fixture();
    host.rebuild_begin().unwrap();
    host.refresh(fixture_workspace(root.clone()))
        .recv()
        .unwrap()
        .unwrap();
    assert!(
        host.rebuild_finish(true, BTreeMap::new())
            .unwrap()
            .committed
    );
    let path = root.join("input.lua");
    std::fs::write(&path, "return 1").unwrap();
    let mut script = Client::from_endpoint(host.connect().unwrap());
    script.engine = host.bind_script(script.session).unwrap();
    assert_eq!(script.engine, 1);
    script.command("begin");
    assert!(
        script
            .call(json!({"operation":"storage","method":"file","path":path,"loaded_source":"return 1"}))
            .ok
    );
    std::fs::write(&path, "return 2").unwrap();
    let commit = script.call(json!({"operation":"storage","method":"commit"}));
    assert_eq!(
        commit.error.unwrap().message,
        format!(
            "source changed during a semantic command; restart its owner ({})",
            path.display()
        )
    );
    drop(script);
    assert!(host.stats().is_ok());
    drop(host);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn nested_semantic_begin_keeps_the_running_commands_input_observations() {
    let (root, host) = fixture();
    let path = root.join("input.lua");
    std::fs::write(&path, "return 1").unwrap();
    let mut client = Client::new(&host);
    client.command("begin");
    assert!(
        client
            .call(json!({"operation":"storage","method":"file","path":path,"loaded_source":"return 1"}))
            .ok
    );
    let nested = client.call(json!({"operation":"storage","method":"begin"}));
    assert_eq!(nested.error.unwrap().message, "nested semantic command");
    std::fs::write(&path, "return 2").unwrap();
    let commit = client.call(json!({"operation":"storage","method":"commit"}));
    assert_eq!(
        commit.error.unwrap().message,
        format!(
            "source changed during a semantic command; restart its owner ({})",
            path.display()
        )
    );
    client.command("begin");
    client.command("commit");
    drop((client, host));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn saved_script_commit_keeps_its_names_out_of_the_next_publication() {
    let (root, host) = fixture();
    let workspace = fixture_workspace(root.clone());
    let project = root.join("project.lua");
    let script = root.join("script.lua");
    let files = host.saved_files().unwrap();
    let mut worker = crate::worker::Worker::builder(host.clone());
    let mut rebuild = |name: &str| {
        std::fs::write(
            &project,
            format!(
                "tq.namespace('probe').{name}=tq.String;return true"
            ),
        )
        .unwrap();
        files.record(&project, None).unwrap();
        host.rebuild_begin().unwrap();
        host.refresh(workspace.clone()).recv().unwrap().unwrap();
        worker.build_model(&workspace, &files.pending().unwrap()).unwrap();
        assert!(
            host.rebuild_finish(true, files.pending().unwrap())
                .unwrap()
                .committed
        );
    };
    let names = |publication: &typeql_core::PublishedModel| {
        publication
            .names()
            .unwrap()
            .into_iter()
            .filter(|(namespace, _, _)| {
                *namespace == typeql_core::read_model::InventoryScope::Namespace("probe".into())
            })
            .map(|(_, name, _)| name)
            .collect::<Vec<_>>()
    };
    rebuild("initial");
    let before = host.published().unwrap();
    assert_eq!(names(&before), ["initial"]);
    std::fs::write(
        &script,
        "tq.namespace('probe').script_only=tq.Number",
    )
    .unwrap();
    let mut command = std::process::Command::new(crate::platform::worker_binary().unwrap());
    workspace.configure(&mut command);
    command.args(["worker", "--run"]).arg(&script);
    let status = crate::worker::run_remote_with_host(&host, &mut command).unwrap();
    assert!(status.success());
    assert_eq!(names(&host.published().unwrap()), ["initial"]);
    rebuild("edited");
    assert_eq!(names(&host.published().unwrap()), ["edited"]);
    assert_eq!(names(&before), ["initial"]);
    drop(rebuild);
    drop(files);
    drop((before, worker, host));

    let reopened = Host::start_owned(workspace).unwrap();
    assert_eq!(names(&reopened.published().unwrap()), ["edited"]);
    drop(reopened);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn saved_rebuild_reloads_the_durable_revision_after_publication_panics() {
    let (root, host) = fixture();
    let workspace = fixture_workspace(root.clone());
    let project = root.join("project.lua");
    std::fs::write(
        &project,
        "tq.namespace('probe').new=tq.String;return true",
    )
    .unwrap();
    let files = host.saved_files().unwrap();
    let previous = host.published().unwrap().revision().unwrap();
    files.record(&project, None).unwrap();
    host.rebuild_begin().unwrap();
    host.refresh(workspace.clone()).recv().unwrap().unwrap();
    let mut worker = crate::worker::Worker::builder(host.clone());
    worker.build_model(&workspace, &files.pending().unwrap()).unwrap();
    PANICS
        .lock()
        .unwrap()
        .insert(root.clone(), PanicPoint::AfterDurableCommit);
    assert_eq!(
        host.rebuild_finish(true, files.pending().unwrap())
            .unwrap_err(),
        "Semantic engine panicked: injected engine request panic"
    );
    assert!(files.pending().unwrap().is_empty());
    assert_eq!(files.revision().unwrap(), previous + 1);
    let published = host.published().unwrap();
    assert_eq!(published.revision().unwrap(), previous + 1);
    assert!(published
        .names()
        .unwrap()
        .iter()
        .any(|(_, name, _)| name == "new"));
    host.rebuild_begin().unwrap();
    host.rebuild_finish(false, BTreeMap::new()).unwrap();
    drop(files);
    drop((published, worker, host));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn completed_saved_script_does_not_block_rebuild_while_connected() {
    let (root, host) = fixture();
    let mut script = Client::from_endpoint(host.connect().unwrap());
    script.engine = host.bind_script(script.session).unwrap();
    assert_eq!(script.engine, 1);
    script.command("begin");
    script.command("commit");

    let (send, receive) = mpsc::channel();
    let waiter = {
        let host = host.clone();
        std::thread::spawn(move || send.send(host.rebuild_begin()).unwrap())
    };
    let while_connected = receive.recv_timeout(Duration::from_secs(2));
    if while_connected.is_err() {
        drop(script);
        waiter.join().unwrap();
        host.rebuild_finish(false, BTreeMap::new()).unwrap();
        panic!("the completed script reserved the saved engine");
    }
    while_connected.unwrap().unwrap();
    host.rebuild_finish(false, BTreeMap::new()).unwrap();
    waiter.join().unwrap();

    // Another command in the same script connection can acquire and release it.
    script.command("begin");
    script.command("abort");
    assert_eq!(host.stats().unwrap()["saved_script_reserved"], false);
    drop((script, host));
    std::fs::remove_dir_all(root).unwrap();
}
