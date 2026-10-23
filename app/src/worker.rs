//! Disposable Lua execution. All durable state belongs to EngineHost.
pub use crate::platform::file_uri;
use crate::{
    engine_host::{Endpoint, Host},
    model_builder::ModelBuilder,
    protocol::{read_message, write_message, Explorer},
    workspace::Workspace,
};
use serde_json::{json, Value};
#[cfg(unix)]
use std::os::{fd::AsRawFd, unix::process::CommandExt};
use std::{
    fs,
    io::BufReader,
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    time::{Duration, Instant},
};
pub const REQUEST_CANCELLED: &str = "TypeQL request cancelled";
fn timeout(operation: &str) -> Duration {
    Duration::from_secs(
        std::env::var(if operation == "explorer" || operation == "model" {
            "TYPEQL_EXPLORER_TIMEOUT_SECONDS"
        } else {
            "TYPEQL_WORKER_TIMEOUT_SECONDS"
        })
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|s| (1..=600).contains(s))
        .unwrap_or(if operation == "explorer" || operation == "model" {
            600
        } else {
            60
        }),
    )
}
struct Process {
    child: Child,
    input: ChildStdin,
    output: mpsc::Receiver<Result<Option<Value>, String>>,
    reader: Option<std::thread::JoinHandle<()>>,
    host: Host,
    session: u64,
    project: std::path::PathBuf,
    entrypoint: String,
    resources: std::collections::BTreeMap<std::path::PathBuf, Option<crate::inputs::Stamp>>,
}
impl Drop for Process {
    fn drop(&mut self) {
        #[cfg(unix)]
        unsafe {
            libc::kill(-(self.child.id() as i32), libc::SIGKILL);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.host.disconnect(self.session);
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}
impl Process {
    fn start(
        workspace: &Workspace,
        host: Host,
        restricted: bool,
        explorer: Option<&Explorer>,
        rebind: bool,
        cancellation: Option<&Arc<AtomicBool>>,
    ) -> Result<Self, String> {
        let resources = resources(workspace)?;
        let endpoint = host.connect_cancellable(|| {
            cancellation.is_some_and(|flag| flag.load(Ordering::Acquire))
        })?;
        let mut command = Command::new(crate::platform::worker_binary()?);
        workspace.configure(&mut command);
        command
            .env("TYPEQL_ENGINE_SESSION", endpoint.session.to_string())
            .env("TYPEQL_LSP_RESTRICT", if restricted { "1" } else { "0" });
        command.env_remove("TYPEQL_REBIND_READY");
        if rebind {
            command.env("TYPEQL_REBIND_READY", "1");
        }
        if let Some(explorer) = explorer {
            command.env("TYPEQL_EXPLORER_URL", &explorer.url);
        }
        inherit(&mut command, &endpoint)?;
        let mut child = command
            .arg("worker")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| format!("cannot start Lua worker: {e}"))?;
        let session = endpoint.session;
        drop(endpoint);
        let input = child.stdin.take().unwrap();
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        let (send, output) = mpsc::channel();
        let thread = std::thread::spawn(move || loop {
            let response = read_message(&mut reader);
            let ended = !matches!(response, Ok(Some(_)));
            if send.send(response).is_err() || ended {
                break;
            }
        });
        Ok(Self {
            child,
            input,
            output,
            reader: Some(thread),
            host,
            session,
            project: workspace.root.clone(),
            entrypoint: workspace.entrypoint.clone(),
            resources,
        })
    }
}
fn resources(
    workspace: &Workspace,
) -> Result<std::collections::BTreeMap<std::path::PathBuf, Option<crate::inputs::Stamp>>, String> {
    crate::inputs::stamps(
        &workspace.library.join("lua"),
        None,
        &[workspace.syntax_helper_path()],
    )
}
pub(crate) fn inherit(command: &mut Command, endpoint: &Endpoint) -> Result<(), String> {
    inherit_mode(command, endpoint, true)
}
fn inherit_mode(command: &mut Command, endpoint: &Endpoint, isolated: bool) -> Result<(), String> {
    #[cfg(unix)]
    {
        let fd = endpoint.stream.as_raw_fd();
        command.env("TYPEQL_ENGINE_FD", fd.to_string());
        if isolated {
            command.process_group(0);
        }
        let parent = std::process::id() as libc::pid_t;
        unsafe {
            command.pre_exec(move || {
                if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                #[cfg(target_os = "linux")]
                {
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if libc::getppid() != parent {
                        libc::_exit(1);
                    }
                }
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        command.env("TYPEQL_ENGINE_PIPE", &endpoint.pipe);
    }
    Ok(())
}
/// Exercise exactly the same Lua API through IPC, including the SDK specs.
/// The CLI worker shares its caller’s foreground terminal process group.
pub fn run_remote(
    workspace: &Workspace,
    command: &mut Command,
) -> Result<std::process::ExitStatus, String> {
    let host = Host::start(workspace.clone())?;
    let endpoint = host.connect()?;
    let engine = host
        .bind(endpoint.session, json!([]), true, false)
        .recv()
        .map_err(|e| e.to_string())??;
    command
        .env("TYPEQL_ENGINE_SESSION", endpoint.session.to_string())
        .env("TYPEQL_ENGINE_ID", engine.to_string());
    inherit_mode(command, &endpoint, false)?;
    let mut child = command.spawn().map_err(|e| e.to_string())?;
    let session = endpoint.session;
    drop(endpoint);
    #[cfg(unix)]
    let result = (|| -> Result<std::process::ExitStatus, String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        runtime.block_on(async {
            use tokio::signal::unix::{signal, SignalKind};
            let mut interrupt = signal(SignalKind::interrupt()).map_err(|e| e.to_string())?;
            let mut terminate = signal(SignalKind::terminate()).map_err(|e| e.to_string())?;
            loop {
                if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
                    return Ok(status);
                }
                tokio::select! {
                    _=interrupt.recv()=>{unsafe{libc::kill(child.id() as i32,libc::SIGINT);}},
                    _=terminate.recv()=>{unsafe{libc::kill(child.id() as i32,libc::SIGTERM);}},
                    _=tokio::time::sleep(Duration::from_millis(5))=>{},
                }
            }
        })
    })();
    #[cfg(not(unix))]
    let result = child.wait().map_err(|e| e.to_string());
    host.disconnect(session);
    let _ = host.stats();
    result
}
#[derive(Default)]
pub struct Worker {
    restricted: bool,
    cancellation: Option<Arc<AtomicBool>>,
    process: Option<Process>,
    runtime: Option<Arc<ModelBuilder>>,
    builder_host: Option<Host>,
    pool: Option<u64>,
}
impl Worker {
    pub(crate) fn runtime_missing(&self) -> bool {
        self.runtime.is_none()
    }
    pub(crate) fn builder(host: Host) -> Self {
        let mut worker = Self {
            builder_host: Some(host),
            ..Default::default()
        };
        worker.configure_editor_policy();
        worker
    }
    pub fn attach(&mut self, runtime: Arc<ModelBuilder>) {
        self.runtime = Some(runtime);
    }
    pub fn configure_editor_policy(&mut self) {
        self.restricted = std::env::var("TYPEQL_LSP_RESTRICT").as_deref() == Ok("1")
            && std::env::var("TYPEQL_LSP_TRUST_PROJECT").as_deref() != Ok("1");
    }
    pub fn set_cancellation(&mut self, flag: Arc<AtomicBool>) {
        self.cancellation = Some(flag);
    }
    fn cancelled(&self) -> bool {
        self.cancellation
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Acquire))
    }
    fn runtime(&mut self, workspace: &Workspace) -> Result<Arc<ModelBuilder>, String> {
        if self.runtime.is_none() {
            self.runtime = Some(ModelBuilder::shared(workspace.clone())?);
        }
        Ok(self.runtime.as_ref().unwrap().clone())
    }
    pub fn prepare(&mut self, root: &Path, explorer: Option<&Explorer>) {
        let result = (|| {
            let workspace = Workspace::load(root)?;
            let runtime = self.runtime(&workspace)?;
            self.warm(&workspace, &runtime.host, explorer, false)
        })();
        if let Err(error) = result {
            eprintln!("typeql: cannot prepare Lua worker: {error}");
        }
    }
    fn warm(
        &mut self,
        workspace: &Workspace,
        host: &Host,
        explorer: Option<&Explorer>,
        rebind: bool,
    ) -> Result<(), String> {
        if let Some(process) = &self.process {
            if process.project != workspace.root
                || process.entrypoint != workspace.entrypoint
                || resources(workspace)? != process.resources
            {
                self.process = None;
            }
        }
        if self.process.is_none() {
            self.process = Some(Process::start(
                workspace,
                host.clone(),
                self.restricted,
                explorer,
                rebind,
                self.cancellation.as_ref(),
            )?);
        }
        Ok(())
    }
    pub(crate) fn build_model(
        &mut self,
        workspace: &Workspace,
        force: bool,
    ) -> Result<Value, String> {
        let host = self.builder_host.as_ref().unwrap().clone();
        self.raw(
            workspace,
            &host,
            "model",
            json!({}),
            json!([]),
            None,
            true,
            force,
        )
    }
    pub fn evaluate(
        &mut self,
        root: &Path,
        operation: &str,
        request: Value,
        overlays: Value,
        explorer: Option<&Explorer>,
    ) -> Result<Value, String> {
        let workspace = Workspace::load(root)?;
        workspace.verify()?;
        let runtime = self.runtime(&workspace)?;
        self.warm(&workspace, &runtime.host, explorer, false)?;
        let mut open = overlays.as_array().cloned().unwrap_or_default();
        if let (Some(uri), Some(source)) = (request["uri"].as_str(), request["source"].as_str()) {
            if !open.iter().any(|input| input["uri"] == uri) {
                let source = request["syntax"]["runtime_source"]
                    .as_str()
                    .unwrap_or(source);
                open.push(json!({"uri":uri,"source":source,"probe_offsets":request["syntax"].get("probe_offsets").cloned().unwrap_or(serde_json::to_value(crate::syntax::probe_offsets(source)?).map_err(|e|e.to_string())?)}));
            }
        }
        let overlays = Value::Array(open);
        let mut rebind = false;
        for _ in 0..3 {
            if let Err(error) = runtime.wait(|| self.cancelled()) {
                if self.cancelled() {
                    self.process = None;
                    return Err(error);
                }
                let unsaved = overlays.as_array().into_iter().flatten().any(|input| {
                    input["uri"]
                        .as_str()
                        .and_then(|s| crate::platform::uri_path(s).ok())
                        .and_then(|p| fs::read_to_string(p).ok())
                        .as_deref()
                        != input["source"].as_str()
                });
                if !unsaved {
                    return if operation == "explorer" {
                        Err(error)
                    } else {
                        Ok(if operation == "completion" {
                            json!([])
                        } else {
                            Value::Null
                        })
                    };
                }
            }
            let started = Instant::now();
            let response = self.raw(
                &workspace,
                &runtime.host,
                operation,
                request.clone(),
                overlays.clone(),
                explorer,
                false,
                rebind,
            );
            if let Ok(response) = &response {
                trace(operation, response, started.elapsed());
            }
            match response {
                Ok(response) if response["ok"] == true => {
                    let result = response.get("result").cloned().unwrap_or(Value::Null);
                    if operation == "explorer" {
                        typeql_protocol::contract::explorer_response(&request, &result)?;
                    }
                    self.warm(&workspace, &runtime.host, explorer, false)?;
                    return Ok(result);
                }
                Ok(response)
                    if matches!(
                        response["code"].as_str(),
                        Some("model-pending" | "binding-pending")
                    ) =>
                {
                    rebind = response["code"] == "binding-pending";
                    continue;
                }
                Ok(response) => {
                    self.warm(&workspace, &runtime.host, explorer, false)?;
                    return Err(response["error"]
                        .as_str()
                        .unwrap_or("Lua worker failed")
                        .into());
                }
                Err(error) => {
                    if !self.cancelled() {
                        let _ = self.warm(&workspace, &runtime.host, explorer, false);
                    }
                    return Err(error);
                }
            }
        }
        Err("Workspace model is changing; retry the request".into())
    }
    #[allow(clippy::too_many_arguments)]
    fn raw(
        &mut self,
        workspace: &Workspace,
        host: &Host,
        operation: &str,
        request: Value,
        overlays: Value,
        explorer: Option<&Explorer>,
        builder: bool,
        rebind: bool,
    ) -> Result<Value, String> {
        if rebind {
            self.process = None;
        }
        self.warm(workspace, host, explorer, rebind)?;
        let mut process = self.process.take().unwrap();
        let session = process.session;
        // Replenish while this process evaluates, so cancellation leaves an
        // already loaded replacement in each request queue.
        if !builder {
            self.warm(workspace, host, explorer, false)?;
        }
        static NEXT_POOL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let pool = *self
            .pool
            .get_or_insert_with(|| NEXT_POOL.fetch_add(1, Ordering::Relaxed));
        let binding = host.bind_query(session, overlays.clone(), builder, rebind && !builder, pool);
        let result = (|| {
            let engine = loop {
                if self.cancelled() {
                    return Err(REQUEST_CANCELLED.into());
                }
                match binding.recv_timeout(Duration::from_millis(2)) {
                    Ok(result) => break result?,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(e) => return Err(e.to_string()),
                }
            };
            write_message(
                &mut process.input,
                &json!({"engine":engine,"operation":operation,"request":request,"overlays":overlays,"report_model_inputs":true}),
            )?;
            let deadline = Instant::now()
                + if self.restricted && !builder {
                    timeout(operation).min(Duration::from_secs(
                        std::env::var("TYPEQL_LSP_EVALUATION_TIMEOUT_SECONDS")
                            .ok()
                            .and_then(|s| s.parse::<u64>().ok())
                            .filter(|s| (1..=60).contains(s))
                            .unwrap_or(5),
                    ))
                } else {
                    timeout(operation)
                };
            loop {
                if self.cancelled() {
                    return Err(REQUEST_CANCELLED.into());
                }
                if Instant::now() >= deadline {
                    return Err("Lua worker timed out".into());
                }
                match process.output.recv_timeout(Duration::from_millis(2)) {
                    Ok(Ok(Some(value))) => return Ok(value),
                    Ok(Ok(None)) => return Err("Lua worker exited without a response".into()),
                    Ok(Err(e)) => return Err(e),
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(e) => return Err(e.to_string()),
                }
            }
        })();
        drop(process);
        let value = result?;
        if builder {
            trace(operation, &value, Duration::ZERO);
        }
        Ok(value)
    }
}
fn trace(operation: &str, response: &Value, elapsed: Duration) {
    if std::env::var_os("TYPEQL_STORAGE_TRACE").is_none() {
        return;
    }
    let t = &response["transport"];
    let exchange = t["exchange_ns"].as_u64().unwrap_or(0);
    let host = t["host_ns"].as_u64().unwrap_or(0);
    let wall = t["wall_ns"].as_u64().unwrap_or(elapsed.as_nanos() as u64);
    let mut counts: Vec<_> = t["methods"].as_object().into_iter().flatten().collect();
    counts.sort_by_key(|(_, v)| std::cmp::Reverse(v[0].as_u64().unwrap_or(0)));
    let top_count: Vec<_> = counts
        .iter()
        .take(10)
        .map(|(k, v)| json!({"method":k,"count":v[0],"host_ns":v[1]}))
        .collect();
    counts.sort_by_key(|(_, v)| std::cmp::Reverse(v[1].as_u64().unwrap_or(0)));
    let top_time: Vec<_> = counts
        .iter()
        .take(10)
        .map(|(k, v)| json!({"method":k,"count":v[0],"host_ns":v[1]}))
        .collect();
    eprintln!(
        "typeql-engine: {}",
        json!({"operation":operation,"model_built":response["model_built"],"calls":t["calls"],"semantic_memo_hits":t["semantic_memo_hits"],"set_memo_hits":t["set_memo_hits"],"sent_bytes":t["sent_bytes"],"received_bytes":t["received_bytes"],"host_ns":host,"transport_ns":exchange.saturating_sub(host),"lua_ns":wall.saturating_sub(exchange),"wall_ns":wall,"top_count":top_count,"top_time":top_time})
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::{self, Position};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    struct Fixture {
        root: PathBuf,
    }

    fn copy_tree(from: &Path, to: &Path) {
        fs::create_dir_all(to).unwrap();
        for entry in fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                copy_tree(&entry.path(), &to.join(entry.file_name()));
            } else {
                fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
            }
        }
    }

    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "typeql-worker-test-{}-{}",
                std::process::id(),
                SEQUENCE.fetch_add(1, Ordering::Relaxed)
            ));
            let repository = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
            copy_tree(&repository.join("lua/typeql"), &root.join("lua/typeql"));
            // Match the installed SDK helper. Hashing a large debug-symbol
            // binary on each fresh owner is unrelated to model reuse.
            fs::create_dir_all(root.join("app/target/release")).unwrap();
            fs::copy(
                repository.join(format!(
                    "app/target/release/typeql-lsp{}",
                    std::env::consts::EXE_SUFFIX
                )),
                root.join(format!(
                    "app/target/release/typeql-lsp{}",
                    std::env::consts::EXE_SUFFIX
                )),
            )
            .unwrap();
            fs::create_dir_all(root.join("lua/sample")).unwrap();
            fs::write(
                root.join("typeql.json"),
                r#"{"entrypoint":"sample.project"}"#,
            )
            .unwrap();
            fs::write(root.join("external.lua"), "return 'String'").unwrap();
            fs::write(
                root.join("lua/sample/project.lua"),
                r#"
local tq = require("typeql")
local field_type = require("external")
return function(options)
  local count = io.open("builds", "a"); count:write("x"); count:close()
  print("builder diagnostic")
  local project = tq.project()
  local model = project:dimension {
    name = options and options.name or "Fixture",
    doc = options and options.name,
    identity = tq.String,
    metrics = { field = tq.returns(tq[field_type]) },
  }

  return { project = project, base = { Model = model } }
end
"#,
            )
            .unwrap();
            Self { root }
        }

        fn builds(&self) -> usize {
            fs::read(self.root.join("builds")).unwrap().len()
        }

        fn hover(&self, worker: &mut Worker, source: &str, overlays: Value) -> Value {
            let position = Position {
                line: source.lines().count() - 1,
                character: 17,
            };
            let syntax = syntax::hover(source, position).unwrap().unwrap();
            worker.evaluate(&self.root, "hover", json!({
                "source": source, "uri": "file:///tmp/consumer.lua", "position": position, "syntax": syntax,
            }), overlays, None).unwrap()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    const SOURCE: &str = "local p = require('sample.project')()\nlocal value = p.base.Model.field\nlocal result = value\n";

    #[test]
    fn cancellation_kills_only_the_request_and_preserves_the_saved_engine() {
        let fixture = Fixture::new();
        let mut worker = Worker::default();
        fixture.hover(&mut worker, SOURCE, json!([]));
        let model = worker.runtime.as_ref().unwrap().clone();
        let before = model.host.stats().unwrap();
        let flag = Arc::new(AtomicBool::new(false));
        worker.set_cancellation(flag.clone());
        let canceller = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            flag.store(true, Ordering::Release);
            Instant::now()
        });
        let source = format!("while true do end\n{SOURCE}");
        let position = Position {
            line: 3,
            character: 17,
        };
        let result=worker.evaluate(&fixture.root,"hover",json!({"source":source,"uri":"file:///tmp/consumer.lua","position":position,"syntax":syntax::hover(&source,position).unwrap().unwrap()}),json!([]),None);
        let cancelled = canceller.join().unwrap();
        assert_eq!(result.unwrap_err(), REQUEST_CANCELLED);
        assert!(cancelled.elapsed() < Duration::from_millis(100));
        assert!(worker.process.is_some());
        worker.set_cancellation(Arc::new(AtomicBool::new(false)));
        fixture.hover(&mut worker, SOURCE, json!([]));
        assert_eq!(fixture.builds(), 1);
        assert_eq!(
            before["saved_database_opens"],
            model.host.stats().unwrap()["saved_database_opens"]
        );
    }

    #[test]
    fn reuses_transport_owner_with_fresh_request_vms_without_rebuilding_model() {
        let fixture = Fixture::new();
        let path = fixture.root.join("consumer.lua");
        fs::write(&path, SOURCE).unwrap();
        let mut worker = Worker::default();
        worker.prepare(&fixture.root, None);
        worker.runtime.as_ref().unwrap().wait(|| false).unwrap();
        let position = Position {
            line: 2,
            character: 17,
        };
        let syntax = syntax::hover(SOURCE, position).unwrap().unwrap();
        let request =
            json!({"source":SOURCE,"uri":file_uri(&path),"position":position,"syntax":syntax});
        let result = worker
            .evaluate(&fixture.root, "hover", request.clone(), json!([]), None)
            .unwrap();
        assert!(result["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("String"));
        // The transport stays alive; semantic objects belong to a closed VM.
        assert_eq!(fixture.builds(), 1);
        worker.prepare(&fixture.root, None);
        assert!(worker.process.is_some());
        let repeated = worker
            .evaluate(&fixture.root, "hover", request, json!([]), None)
            .unwrap();
        assert_eq!(result["contents"], repeated["contents"]);
        assert!(worker.process.is_some());
        assert_eq!(fixture.builds(), 1);
    }

    #[test]
    fn consumer_edits_and_unrelated_lua_changes_do_not_rebuild_the_saved_model() {
        let fixture = Fixture::new();
        let mut worker = Worker::default();
        fs::write(fixture.root.join("unused.lua"), "return 1").unwrap();
        fixture.hover(&mut worker, SOURCE, json!([]));
        assert_eq!(fixture.builds(), 1);
        fs::write(fixture.root.join("unused.lua"), "return 2").unwrap();
        fixture.hover(&mut worker, SOURCE, json!([]));
        assert_eq!(fixture.builds(), 1);
        let changed = SOURCE.replace("local result = value", "local another = value");
        fixture.hover(&mut worker, &changed, json!([]));
        assert_eq!(fixture.builds(), 1);
        let pid = worker.process.as_ref().unwrap().child.id();
        let changed = SOURCE.replace("local result = value", "local yet_another = value");
        fixture.hover(&mut worker, &changed, json!([]));
        assert_eq!(fixture.builds(), 1);
        assert_ne!(worker.process.as_ref().unwrap().child.id(), pid);
    }
    #[test]
    fn modules_loaded_before_the_model_keep_their_dependency_in_the_registry() {
        let fixture = Fixture::new();
        let mut worker = Worker::default();
        let source = format!("local preload=require('external');{SOURCE}");
        assert!(
            fixture.hover(&mut worker, &source, json!([]))["contents"]["value"]
                .as_str()
                .unwrap()
                .contains("String")
        );
        fs::write(fixture.root.join("external.lua"), "return 'Number'").unwrap();
        assert!(
            fixture.hover(&mut worker, &source, json!([]))["contents"]["value"]
                .as_str()
                .unwrap()
                .contains("Number")
        );
        assert_eq!(fixture.builds(), 2);
    }
    #[test]
    fn cached_hover_rejects_a_lock_changed_without_the_manifest() {
        let fixture = Fixture::new();
        fs::write(
            fixture.root.join("typeql.json"),
            json!({
                "entrypoint":"sample.project", "sdk": {
                    "source":"https://example.test/typeql", "version":"0.3.0",
                    "revision":"0123456789abcdef0123456789abcdef01234567"
                }
            })
            .to_string(),
        )
        .unwrap();
        let workspace = crate::workspace::Workspace::load(&fixture.root).unwrap();
        workspace.lock(false).unwrap();
        let mut worker = Worker::default();
        let original = fixture.hover(&mut worker, SOURCE, json!([]));
        fs::write(fixture.root.join("typeql.lock"), "{}").unwrap();
        let position = Position {
            line: 2,
            character: 17,
        };
        let syntax = syntax::hover(SOURCE, position).unwrap().unwrap();
        let error = worker.evaluate(&fixture.root, "hover", json!({
            "source":SOURCE, "uri":"file:///tmp/consumer.lua", "position":position, "syntax":syntax
        }), json!([]), None).unwrap_err();
        assert!(error.contains("typeql.lock does not match"), "{error}");
        assert_eq!(fixture.builds(), 1);
        workspace.lock(false).unwrap();
        let restored = fixture.hover(&mut worker, SOURCE, json!([]));
        assert_eq!(original["contents"], restored["contents"]);
    }
    #[test]
    fn reuses_project_and_invalidates_disk_dependencies_even_at_the_same_length() {
        let fixture = Fixture::new();
        let mut worker = Worker::default();
        for _ in 0..3 {
            let result = fixture.hover(&mut worker, SOURCE, json!([]));
            assert!(result["contents"]["value"]
                .as_str()
                .unwrap()
                .contains("String"));
        }
        assert_eq!(fixture.builds(), 1);
        // external.lua lies outside lua/, and both file versions have the same
        // length: invalidation must follow dependencies and file contents.
        fs::write(fixture.root.join("external.lua"), "return 'Number'").unwrap();
        let result = fixture.hover(&mut worker, SOURCE, json!([]));
        assert!(result["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("Number"));
        assert_eq!(fixture.builds(), 2);
    }

    #[test]
    fn applies_and_removes_unsaved_dependency_overlays() {
        let fixture = Fixture::new();
        let mut worker = Worker::default();
        fixture.hover(&mut worker, SOURCE, json!([]));
        let path = fixture.root.join("lua/sample/project.lua");
        let unsaved = fs::read_to_string(&path)
            .unwrap()
            .replace("tq[field_type]", "tq.Bool");
        let overlays = json!([{
            "uri": file_uri(&path), "source": unsaved,
            "probe_offsets": syntax::probe_offsets(&unsaved).unwrap(),
        }]);
        for _ in 0..2 {
            let result = fixture.hover(&mut worker, SOURCE, overlays.clone());
            assert!(result["contents"]["value"]
                .as_str()
                .unwrap()
                .contains("true"));
        }
        assert_eq!(fixture.builds(), 2);
        let result = fixture.hover(&mut worker, SOURCE, json!([]));
        assert!(result["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("String"));
        // The saved model was never overwritten by the private overlay.
        assert_eq!(fixture.builds(), 2);
    }

    #[test]
    fn opening_and_closing_saved_builders_preserves_the_graph_and_captured_scopes() {
        for directory in ["lua/sample", "sample"] {
            let fixture = Fixture::new();
            if directory == "sample" {
                fs::rename(fixture.root.join("lua/sample"), fixture.root.join("sample")).unwrap();
            }
            let mut worker = Worker::default();
            fixture.hover(&mut worker, SOURCE, json!([]));
            assert_eq!(fixture.builds(), 1);

            let path = fixture.root.join(directory).join("project.lua");
            let source = fs::read_to_string(&path).unwrap();
            let uri = file_uri(&path);
            let offset = source.find("model =").unwrap();
            let prefix = &source[..offset];
            let position = Position {
                line: prefix.bytes().filter(|byte| *byte == b'\n').count(),
                character: prefix.rsplit('\n').next().unwrap().len(),
            };
            let overlays = json!([{
                "uri": uri, "source": source,
                "probe_offsets": syntax::probe_offsets(&source).unwrap(),
            }]);
            let result = worker
                .evaluate(
                    &fixture.root,
                    "hover",
                    json!({
                        "source": source, "uri": uri, "position": position,
                        "syntax": syntax::hover(&source, position).unwrap().unwrap(),
                    }),
                    overlays,
                    None,
                )
                .unwrap();
            assert!(result["contents"]["value"]
                .as_str()
                .unwrap()
                .contains("String"));
            assert_eq!(fixture.builds(), 1);

            fixture.hover(&mut worker, SOURCE, json!([]));
            assert_eq!(fixture.builds(), 1);
        }
    }

    #[test]
    fn different_builder_hovers_reuse_captured_scopes_and_rebuild_after_an_edit() {
        let fixture = Fixture::new();
        let mut worker = Worker::default();
        let path = fixture.root.join("lua/sample/project.lua");
        let uri = file_uri(&path);
        let original = fs::read_to_string(&path).unwrap();
        for (generation, source) in [
            original.clone(),
            original.replace("tq[field_type]", "tq.Bool"),
        ]
        .iter()
        .enumerate()
        {
            let overlays = json!([{
                "uri": uri, "source": source,
                "probe_offsets": syntax::probe_offsets(source).unwrap(),
            }]);
            for token in ["model =", "field =", "model =", "field ="] {
                let offset = source.find(token).unwrap();
                let prefix = &source[..offset];
                let position = Position {
                    line: prefix.bytes().filter(|byte| *byte == b'\n').count(),
                    character: prefix.rsplit('\n').next().unwrap().len(),
                };
                let result = worker
                    .evaluate(
                        &fixture.root,
                        "hover",
                        json!({
                            "source": source, "uri": uri, "position": position,
                            "syntax": syntax::hover(source, position).unwrap().unwrap(),
                        }),
                        overlays.clone(),
                        None,
                    )
                    .unwrap();
                let markdown = result["contents"]["value"].as_str().unwrap();
                assert!(
                    markdown.contains(if generation == 0 { "String" } else { "Bool" }),
                    "{markdown}"
                );
                assert_eq!(fixture.builds(), generation + 1);
            }
        }
    }

    #[test]
    fn explicit_options_and_changed_consumer_expressions_do_not_use_the_default_project() {
        let fixture = Fixture::new();
        let mut worker = Worker::default();
        fixture.hover(&mut worker, SOURCE, json!([]));
        // Hover may abbreviate the type to its visible registry alias Model.
        // The description still proves which option reached the builder.
        for name in ["First", "Second"] {
            let source = format!("local p = require('sample.project')({{ name = '{name}' }})\nlocal value = p.base.Model\nlocal result = value\n");
            let result = fixture.hover(&mut worker, &source, json!([]));
            assert!(
                result["contents"]["value"].as_str().unwrap().contains(name),
                "{name}: {result}"
            );
        }
        assert_eq!(fixture.builds(), 3);
        fixture.hover(&mut worker, SOURCE, json!([]));
        assert_eq!(fixture.builds(), 3);
    }

    #[test]
    fn consumer_registry_mutations_do_not_leak_into_other_requests() {
        let fixture = Fixture::new();
        let mut worker = Worker::default();
        let source = "local p = require('sample.project')()\nlocal value = p.base.Model.field\np.base.Model = nil\nlocal result = value\n";
        let result = fixture.hover(&mut worker, source, json!([]));
        assert!(result["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("String"));
        let result = fixture.hover(&mut worker, SOURCE, json!([]));
        assert!(result["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("String"));
        assert_eq!(fixture.builds(), 1);
    }

    #[test]
    fn resolves_unsaved_ordinary_imports_and_repeats_hover_from_the_current_graph() {
        let fixture = Fixture::new();
        let path = fixture.root.join("lua/accounts.lua");
        let source = "local tq=require('typeql')\nlocal p=tq.project()\nlocal User=p:dimension('User')\np:metrics(User,{email=tq.returns(tq.String)})\nreturn {User=User}\n";
        fs::write(&path, source).unwrap();
        let consumer = "local accounts=require('accounts')\nlocal value=accounts.User.email\nlocal result = value\n";
        let mut worker = Worker::default();
        assert!(
            fixture.hover(&mut worker, consumer, json!([]))["contents"]["value"]
                .as_str()
                .unwrap()
                .contains("String")
        );
        let changed = source.replace("tq.String", "tq.Number");
        let overlays = json!([{"uri":file_uri(&path),"source":changed,"probe_offsets":syntax::probe_offsets(&changed).unwrap()}]);
        let first = fixture.hover(&mut worker, consumer, overlays.clone());
        assert!(first["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("Number"));
        assert_eq!(first, fixture.hover(&mut worker, consumer, overlays));
        assert!(
            fixture.hover(&mut worker, consumer, json!([]))["contents"]["value"]
                .as_str()
                .unwrap()
                .contains("String")
        );
    }

    #[test]
    fn restarts_after_a_worker_exits_and_does_not_retain_a_failed_generation() {
        let fixture = Fixture::new();
        let mut worker = Worker::default();
        let source = "os.exit(0)\nlocal value = anything\n";
        let position = Position {
            line: 1,
            character: 15,
        };
        let request = json!({ "source": source, "uri": "file:///tmp/exits.lua", "position": position,
            "syntax": syntax::hover(source, position).unwrap().unwrap() });
        assert!(worker
            .evaluate(&fixture.root, "hover", request, json!([]), None)
            .is_err());
        fixture.hover(&mut worker, SOURCE, json!([]));
        fs::write(
            fixture.root.join("external.lua"),
            "error('broken dependency')",
        )
        .unwrap();
        // The hover fallback handles evaluation errors as null, never returning
        // the previous generation's model.
        let result = fixture.hover(&mut worker, SOURCE, json!([]));
        assert!(result.is_null());
        fs::write(fixture.root.join("external.lua"), "return 'Number'").unwrap();
        let result = fixture.hover(&mut worker, SOURCE, json!([]));
        assert!(result["contents"]["value"]
            .as_str()
            .unwrap()
            .contains("Number"));
    }
    #[test]
    fn explorer_keeps_sources_when_parent_pwd_is_another_workspace() {
        let fixture = Fixture::new();
        let mut worker = Worker::default();
        let document = worker
            .evaluate(
                &fixture.root,
                "explorer",
                json!({"args":["base.Model", "--inspect"]}),
                json!([]),
                None,
            )
            .unwrap();
        let sources = document["sourceFiles"]
            .as_object()
            .expect("saved source files");
        assert!(
            sources
                .keys()
                .any(|path| path.ends_with("/lua/sample/project.lua")),
            "{document}"
        );
        assert!(document["sourceCode"]["code"].is_string(), "{document}");
    }
}
