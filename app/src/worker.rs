use crate::inputs::{Snapshot, Stamp};
use crate::protocol::{read_message, write_message, Explorer};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::{BufReader, Write};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};

pub use crate::platform::file_uri;
pub const REQUEST_CANCELLED: &str = "TypeQL request cancelled";

fn request_timeout(operation: &str) -> std::time::Duration {
    std::time::Duration::from_secs(
        std::env::var(if operation == "explorer" {
            "TYPEQL_EXPLORER_TIMEOUT_SECONDS"
        } else {
            "TYPEQL_WORKER_TIMEOUT_SECONDS"
        })
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|seconds| (1..=600).contains(seconds))
        .unwrap_or(if operation == "explorer" { 600 } else { 60 }),
    )
}

struct Process {
    child: Child,
    input: ChildStdin,
    output: std::sync::mpsc::Receiver<Result<Option<Value>, String>>,
    _inputs: Option<InputManifest>,
    _snapshot: Option<SnapshotJob>,
    completed_requests: usize,
}

// A unique, private rendezvous file lets the child load its SDK while the
// parent scans inputs. Publish atomically; the child must await success before
// touching saved semantic rows. Drop joins the scanner before removing files.
struct SnapshotJob {
    path: PathBuf,
    thread: Option<std::thread::JoinHandle<()>>,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
}
impl SnapshotJob {
    fn start(
        workspace: &crate::workspace::Workspace,
        expected: &BTreeMap<PathBuf, Option<Stamp>>,
    ) -> Result<Self, String> {
        let directory = workspace.root.join(".typeql");
        fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
        let path = directory.join(format!("input-snapshot-{}.json", uuid::Uuid::new_v4()));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        options.open(&path).map_err(|e| e.to_string())?;
        let target = path.clone();
        let workspace = workspace.clone();
        let expected = expected.clone();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let cancellation = cancel.clone();
        let thread = std::thread::spawn(move || {
            let mut extra = vec![
                workspace.library.join(crate::platform::NATIVE_MODULE),
                workspace.syntax_helper_path(),
                workspace.root.join("typeql.json"),
                workspace.root.join("typeql.local.json"),
                workspace.root.join("typeql.lock"),
            ];
            extra.extend(expected.keys().cloned());
            let result = Snapshot::scan_cancellable(
                &workspace.root,
                Some(&workspace.library),
                &extra,
                None,
                &[],
                Some(&cancellation),
            )
            .and_then(|snapshot| {
                if expected.iter().any(|(path, stamp)| {
                    snapshot.files.get(path).map(|file| &file.stamp) != Some(stamp)
                }) {
                    return Err("source changed while starting its semantic owner".into());
                }
                Ok(snapshot)
            });
            let publish = || -> Result<(), String> {
                let temporary = target.with_extension("pending");
                let mut options = fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.mode(0o600);
                }
                let mut file = options.open(&temporary).map_err(|e| e.to_string())?;
                serde_json::to_writer(&mut file, &result).map_err(|e| e.to_string())?;
                file.flush().map_err(|e| e.to_string())?;
                fs::rename(temporary, &target).map_err(|e| e.to_string())
            };
            if let Err(error) = publish() {
                // A failed handoff is an error, never permission to skip validation.
                let _ = fs::write(
                    &target,
                    serde_json::to_vec(&Result::<Snapshot, String>::Err(error)).unwrap(),
                );
            }
        });
        Ok(Self {
            path,
            thread: Some(thread),
            cancel,
        })
    }
}
impl Drop for SnapshotJob {
    fn drop(&mut self) {
        self.cancel
            .store(true, std::sync::atomic::Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = fs::remove_file(&self.path);
        let _ = fs::remove_file(self.path.with_extension("pending"));
    }
}

// Source buffers can exceed execve's per-environment-variable limit. Keep the
// durable store's startup manifest in a private file for this worker's lifetime.
struct InputManifest(PathBuf);
impl InputManifest {
    fn update(&self, inputs: &Value) -> Result<(), String> {
        let pending = self.0.with_extension("pending");
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&pending).map_err(|e| e.to_string())?;
        serde_json::to_writer(&mut file, inputs).map_err(|e| e.to_string())?;
        file.flush().map_err(|e| e.to_string())?;
        drop(file);
        fs::rename(pending, &self.0).map_err(|e| e.to_string())
    }
    fn new(root: &Path, inputs: &Value) -> Result<Self, String> {
        let directory = root.join(".typeql");
        fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
        let manifest = Self(directory.join(format!("worker-inputs-{}.json", uuid::Uuid::new_v4())));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&manifest.0).map_err(|e| e.to_string())?;
        serde_json::to_writer(&mut file, inputs).map_err(|e| e.to_string())?;
        file.flush().map_err(|e| e.to_string())?;
        Ok(manifest)
    }
}
impl Drop for InputManifest {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        let _ = fs::remove_file(self.0.with_extension("pending"));
    }
}

// Unsaved buffers never replace the shared saved model. Seed a private on-disk
// owner from a committed, unlocked base; deleting it cannot affect other clients.
struct OverlayStore(PathBuf);
impl OverlayStore {
    fn new(root: &Path, base: &Path) -> Result<Self, String> {
        let directory = root.join(".typeql/overlays");
        fs::create_dir_all(&directory).map_err(|e| e.to_string())?;
        let store = Self(directory.join(format!("{}.redb", uuid::Uuid::new_v4())));
        if let Some(parent) = base.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let _lock = crate::owner_lock::acquire(base)?;
        if base.is_file() {
            fs::copy(base, &store.0).map_err(|e| e.to_string())?;
        }
        Ok(store)
    }
}
impl Drop for OverlayStore {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        let mut lock = self.0.as_os_str().to_owned();
        lock.push(".lock");
        let _ = fs::remove_file(PathBuf::from(lock));
        let mut waiters = self.0.as_os_str().to_owned();
        waiters.push(".waiters");
        let _ = fs::remove_dir_all(PathBuf::from(waiters));
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        // The worker owns its process group, including scope-index helpers and
        // project subprocesses. Timeout/shutdown must not leave them running.
        #[cfg(unix)]
        unsafe {
            libc::kill(-(self.child.id() as i32), libc::SIGKILL);
        }

        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// A single cached workspace generation. Restarting on dependency/overlay
// changes also clears Lua's package.loaded, failed builds and captured scopes.
#[derive(Default)]
pub struct Worker {
    restricted: bool,
    cancellation: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    preparing: bool,
    process: Option<Process>,
    files: BTreeMap<PathBuf, Option<Stamp>>,
    dependencies: Vec<PathBuf>,
    overlays: Value,
    overlay_store: Option<OverlayStore>,
    model_inputs: HashSet<PathBuf>,
}

impl Worker {
    pub fn configure_editor_policy(&mut self) {
        self.restricted = std::env::var("TYPEQL_LSP_RESTRICT").as_deref() == Ok("1")
            && std::env::var("TYPEQL_LSP_TRUST_PROJECT").as_deref() != Ok("1");
    }
    pub fn set_cancellation(&mut self, flag: std::sync::Arc<std::sync::atomic::AtomicBool>) {
        self.cancellation = Some(flag);
    }
    fn cancelled(&self) -> bool {
        self.cancellation
            .as_ref()
            .is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire))
    }
    /// Start after project initialization, without blocking the protocol loop.
    /// This only prepares SDK modules/validation, never the model factory.
    pub fn prepare(&mut self, root: &Path, explorer: Option<&Explorer>) {
        if self.preparing || self.process.is_some() {
            return;
        }
        // Spawn from the stable protocol thread: Linux PDEATHSIG is tied to
        // the creating thread. Hashing and the child run concurrently; no wait
        // for validation, database ownership or a protocol response happens here.
        let result = self
            .start_generation(root, &json!({}), json!([]), explorer, false)
            .and_then(|()| {
                write_message(
                    &mut self.process.as_mut().unwrap().input,
                    &json!({"operation":"prepare","request":{},"overlays":[]}),
                )
            });
        match result {
            Ok(()) => self.preparing = true,
            Err(error) => {
                self.process = None;
                eprintln!("typeql-lsp: cannot prepare SDK: {error}");
            }
        }
    }
    fn finish_prepare(&mut self, root: &Path) {
        if self.preparing {
            self.preparing = false;
            let wait = std::time::Instant::now();
            if let Err(error) =
                self.receive_response(root, "prepare", false, request_timeout("prepare"))
            {
                self.process = None;
                eprintln!("typeql-lsp: preparation failed; retrying on request: {error}");
            }
            if let Some(process) = self.process.as_mut() {
                process.completed_requests = 0;
            }
            if std::env::var_os("TYPEQL_STORAGE_TRACE").is_some() {
                eprintln!(
                    "typeql-preparation: request_wait_ms={:.3}",
                    wait.elapsed().as_secs_f64() * 1000.
                );
            }
        }
    }
    fn overlays(
        &mut self,
        _root: &Path,
        _files: &BTreeMap<PathBuf, Option<Stamp>>,
        open: Value,
    ) -> Result<Value, String> {
        // Saved lexical scopes are in objects. Retain only open buffers here;
        // the common loader instruments saved modules when actually loaded.
        let mut overlays = BTreeMap::new();
        for overlay in open.as_array().into_iter().flatten() {
            if let Some(uri) = overlay["uri"].as_str() {
                overlays.insert(uri.to_owned(), overlay.clone());
            }
        }
        Ok(Value::Array(overlays.into_values().collect()))
    }

    fn files(&self, root: &Path) -> Result<BTreeMap<PathBuf, Option<Stamp>>, String> {
        let workspace = crate::workspace::Workspace::load(root)?;
        let mut extra = self.dependencies.clone();
        extra.extend([
            workspace.syntax_helper_path(),
            workspace.library.join(crate::platform::NATIVE_MODULE),
            workspace.library.join("sdk.json"),
        ]);
        extra.extend(
            ["typeql.json", "typeql.local.json", "typeql.lock"].map(|name| root.join(name)),
        );
        // Keep the parent's owner-generation policy: model namespaces and
        // actual runtime dependencies. The native scanner validates the full
        // project inventory, including previously unseen resolution candidates.
        let mut files = crate::inputs::stamps(&root.join("lua"), Some(&workspace.library), &extra)?;
        let module = workspace.entrypoint.replace('.', "/");
        'entrypoint: for prefix in [root.join("lua"), root.to_owned()] {
            for path in [
                prefix.join(format!("{module}.lua")),
                prefix.join(&module).join("init.lua"),
            ] {
                if path.is_file() {
                    files.insert(path.clone(), Stamp::at(&path));
                    if let Some(parent) = path.parent().filter(|parent| *parent != root) {
                        files.extend(crate::inputs::stamps(parent, None, &[])?);
                    }
                    break 'entrypoint;
                }
            }
        }
        Ok(files)
    }

    pub fn evaluate(
        &mut self,
        root: &Path,
        operation: &str,
        request: Value,
        overlays: Value,
        explorer: Option<&Explorer>,
    ) -> Result<Value, String> {
        self.finish_prepare(root);
        let mut rebind = false;
        for _ in 0..3 {
            if self.cancelled() {
                return Err(REQUEST_CANCELLED.into());
            }
            let result = self.evaluate_generation(
                root,
                operation,
                request.clone(),
                overlays.clone(),
                explorer,
                rebind,
            );
            if result
                .as_ref()
                .is_err_and(|error| error == crate::tool_bridge::RESTART_REQUIRED)
            {
                self.process = None;
                continue;
            }
            if result
                .as_ref()
                .is_err_and(|error| error == crate::tool_bridge::REBIND_REQUIRED)
                && !rebind
            {
                self.process = None;
                rebind = true;
                continue;
            }
            // Never publish a description built while its input files were changing.
            if self.files(root)? == self.files {
                return result;
            }
            self.process = None;
        }
        Err("Workspace files are changing; retry the request".into())
    }

    fn evaluate_generation(
        &mut self,
        root: &Path,
        operation: &str,
        request: Value,
        overlays: Value,
        explorer: Option<&Explorer>,
        rebind: bool,
    ) -> Result<Value, String> {
        self.start_generation(root, &request, overlays, explorer, rebind)?;
        let process = self.process.as_mut().unwrap();
        // Every command owns a fresh Lua VM and can rebuild an invalidated
        // registry or a missing callable result, even on a retained transport.
        let timeout = request_timeout(operation);
        // The optional restricted policy uses a parent-owned wall-clock budget.
        // Lua protected calls cannot catch a timeout and keep the worker alive.
        let timeout = if self.restricted {
            let seconds = std::env::var("TYPEQL_LSP_EVALUATION_TIMEOUT_SECONDS")
                .ok()
                .and_then(|value| value.parse::<u64>().ok())
                .filter(|seconds| (1..=60).contains(seconds))
                .unwrap_or(5);
            timeout.min(std::time::Duration::from_secs(seconds))
        } else {
            timeout
        };
        if let Err(error) = write_message(
            &mut process.input,
            &json!({"operation":operation,"request":request,"overlays":self.overlays,"report_model_inputs":self.model_inputs.is_empty()}),
        ) {
            self.process = None;
            return Err(error);
        }
        let value = self.receive_response(root, operation, rebind, timeout)?;
        if operation == "explorer" {
            typeql_protocol::contract::explorer_response(&request, &value)?;
        }
        Ok(value)
    }

    fn start_generation(
        &mut self,
        root: &Path,
        request: &Value,
        overlays: Value,
        explorer: Option<&Explorer>,
        rebind: bool,
    ) -> Result<(), String> {
        let files = self.files(root)?;
        // Direct SDK callers, as well as stdio, must register the active buffer.
        // Otherwise a later command could mistake its unsaved text for a disk edit.
        let mut open = overlays.as_array().cloned().unwrap_or_default();
        if let (Some(uri), Some(source)) = (request["uri"].as_str(), request["source"].as_str()) {
            if !open.iter().any(|input| input["uri"] == uri) {
                let source = request["syntax"]["runtime_source"]
                    .as_str()
                    .unwrap_or(source);
                let offsets = match request["syntax"].get("probe_offsets") {
                    Some(offsets) => offsets.clone(),
                    None => serde_json::to_value(crate::syntax::probe_offsets(source)?)
                        .map_err(|e| e.to_string())?,
                };
                open.push(json!({"uri":uri,"source":source,"probe_offsets":offsets}));
            }
        }
        let overlays = Value::Array(open);
        let overlays = self.overlays(root, &files, overlays)?;
        if self.files != files || self.overlays != overlays {
            let restored_model_input =
                self.overlays
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|previous| {
                        let Some(uri) = previous["uri"].as_str() else {
                            return false;
                        };
                        let Ok(path) = crate::platform::uri_path(uri) else {
                            return false;
                        };
                        if !self.model_inputs.contains(&path) {
                            return false;
                        }
                        let disk = fs::read_to_string(path).ok();
                        if disk.as_deref() == previous["source"].as_str() {
                            return false;
                        }
                        overlays
                            .as_array()
                            .into_iter()
                            .flatten()
                            .find(|current| current["uri"] == uri)
                            .is_none_or(|current| disk.as_deref() == current["source"].as_str())
                    });
            let reusable = self.process.is_some()
                && !restored_model_input
                && self.files == files
                && self.overlay_store.is_some()
                && overlays.as_array().is_some_and(|inputs| {
                    inputs.iter().any(|input| {
                        input["uri"]
                            .as_str()
                            .and_then(|uri| crate::platform::uri_path(uri).ok())
                            .and_then(|path| fs::read_to_string(path).ok())
                            .as_deref()
                            != input["source"].as_str()
                    })
                });
            // A prewarmed owner has not processed an editor request. Saved
            // buffers still match disk and can use that prepared generation.
            let prepared = self
                .process
                .as_ref()
                .is_some_and(|p| p.completed_requests == 0)
                && self.files == files
                && self.overlays == json!([])
                && overlays.as_array().is_some_and(|inputs| {
                    inputs.iter().all(|input| {
                        input["uri"]
                            .as_str()
                            .and_then(|uri| crate::platform::uri_path(uri).ok())
                            .and_then(|path| fs::read_to_string(path).ok())
                            .as_deref()
                            == input["source"].as_str()
                    })
                });
            if !prepared && !reusable {
                self.process = None;
            }
            if !reusable {
                self.overlay_store = None;
            }
            self.files = files;
            self.overlays = overlays;
            if reusable {
                let inputs=self.overlays.as_array().into_iter().flatten().filter_map(|input|{
                    let path=crate::platform::uri_path(input["uri"].as_str()?).ok()?;
                    Some(json!({"path":crate::platform::normalized(&path),"source":input["source"]}))
                }).collect::<Vec<_>>();
                self.process
                    .as_ref()
                    .and_then(|process| process._inputs.as_ref())
                    .ok_or("missing live overlay input manifest")?
                    .update(&json!(inputs))?;
            }
        }
        if self.process.is_none() {
            let mut command = Command::new(crate::platform::lua()?);
            if let Some(explorer) = explorer {
                command.env("TYPEQL_EXPLORER_URL", &explorer.url);
            }
            #[cfg(unix)]
            {
                command.process_group(0);
            }
            #[cfg(target_os = "linux")]
            unsafe {
                // A hard-killed stdio parent cannot run Drop. Do not leave its
                // independently grouped Lua worker alive after editor shutdown.
                let parent = std::process::id() as libc::pid_t;
                command.pre_exec(move || {
                    if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if libc::getppid() != parent {
                        libc::_exit(1);
                    }
                    Ok(())
                });
            }
            let workspace = crate::workspace::Workspace::load(root)?;
            workspace.verify()?;
            workspace.configure(&mut command);
            command.env(
                "TYPEQL_LSP_RESTRICT",
                if self.restricted { "1" } else { "0" },
            );
            let snapshot = if workspace.store_path() != Path::new(":memory:") {
                let job = SnapshotJob::start(&workspace, &self.files)?;
                command.env("TYPEQL_INPUT_SNAPSHOT_FILE", &job.path);
                Some(job)
            } else {
                None
            };
            if rebind {
                command.env("TYPEQL_REBIND_READY", "1");
            }
            let inputs: Vec<_> = self
                .overlays
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|input| {
                    let path = crate::platform::uri_path(input["uri"].as_str()?).ok()?;
                    Some(
                        json!({"path":crate::platform::normalized(&path),"source":input["source"]}),
                    )
                })
                .collect();
            command.env_remove("TYPEQL_STORE_INPUTS");
            command.env_remove("TYPEQL_STORE_INPUTS_FILE");
            let inputs = if workspace.store_path() != Path::new(":memory:") {
                let unsaved = inputs.iter().any(|input| {
                    let path = input["path"].as_str().unwrap();
                    fs::read_to_string(path).ok().as_deref() != input["source"].as_str()
                });
                if unsaved && self.overlay_store.is_none() {
                    // Publish the saved model independently first. A model built
                    // while editing a new consumer buffer must still survive
                    // shutting down this LSP and discarding its private overlay.
                    let mut saved = Self {
                        restricted: self.restricted,
                        ..Default::default()
                    };
                    if let Some(flag) = &self.cancellation {
                        saved.set_cancellation(flag.clone());
                    }
                    // A saved source can be broken while an unsaved overlay fixes
                    // it. Preparation is best effort; the actual request validates
                    // its private snapshot and handles model errors normally.
                    let _ = saved.evaluate(root, "model", json!({}), json!([]), explorer);
                    drop(saved);
                    if self.cancelled() {
                        return Err(REQUEST_CANCELLED.into());
                    }
                    self.overlay_store = Some(OverlayStore::new(root, &workspace.store_path())?);
                }
                if let Some(store) = &self.overlay_store {
                    command.env("TYPEQL_STORE_FILE", &store.0);
                }
                let inputs = InputManifest::new(root, &json!(inputs))?;
                command.env("TYPEQL_STORE_INPUTS_FILE", &inputs.0);
                Some(inputs)
            } else {
                None
            };
            let mut child = command
                .arg(workspace.library.join("lua/typeql/runtime/lsp_worker.lua"))
                .arg("--stdio")
                .current_dir(root)
                .env("PWD", root)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .spawn()
                .map_err(|failure| format!("cannot start Lua worker: {failure}"))?;
            let input = child.stdin.take().unwrap();
            let mut reader = BufReader::new(child.stdout.take().unwrap());
            let (sender, output) = std::sync::mpsc::channel();
            std::thread::spawn(move || loop {
                let response = read_message(&mut reader);
                let ended = !matches!(response, Ok(Some(_)));
                if sender.send(response).is_err() || ended {
                    break;
                }
            });
            self.process = Some(Process {
                child,
                input,
                output,
                _inputs: inputs,
                _snapshot: snapshot,
                completed_requests: 0,
            });
        }
        Ok(())
    }

    fn receive_response(
        &mut self,
        root: &Path,
        operation: &str,
        rebind: bool,
        timeout: std::time::Duration,
    ) -> Result<Value, String> {
        let deadline = std::time::Instant::now() + timeout;
        let mut cancelled_at = None;
        let response = loop {
            if self.cancelled() {
                let since = cancelled_at.get_or_insert_with(std::time::Instant::now);
                if since.elapsed() >= std::time::Duration::from_secs(2) {
                    break Err(REQUEST_CANCELLED.to_string());
                }
            }
            let remaining = deadline.saturating_duration_since(std::time::Instant::now());
            if remaining.is_zero() {
                break Err("Lua worker timed out".to_string());
            }
            match self
                .process
                .as_ref()
                .unwrap()
                .output
                .recv_timeout(remaining.min(std::time::Duration::from_millis(20)))
            {
                Ok(response) => break response,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(_) => break Err("Lua worker exited without a response".to_string()),
            }
        }
        .and_then(|response| {
            response.ok_or_else(|| "Lua worker exited without a response".to_string())
        });
        let response = match response {
            Ok(response) => response,
            Err(failure) => {
                self.process = None;
                return Err(failure);
            }
        };
        let process = self.process.as_mut().unwrap();
        if let Some(dependencies) = response.get("dependencies").and_then(Value::as_array) {
            for dependency in dependencies.iter().filter_map(Value::as_str) {
                let path = root.join(dependency);
                if !self.dependencies.contains(&path) {
                    self.files
                        .entry(path.clone())
                        .or_insert_with(|| Stamp::at(&path));
                    self.dependencies.push(path);
                }
            }
        }
        if let Some(inputs) = response.get("model_inputs").and_then(Value::as_array) {
            self.model_inputs = inputs
                .iter()
                .filter_map(Value::as_str)
                .map(PathBuf::from)
                .collect();
        }
        if response.get("ok").and_then(Value::as_bool) != Some(true) {
            // Lua declaration handles cannot survive a rolled-back command.
            // Drop the owner together with the aborted semantic transaction.
            self.process = None;
            if response["code"] == "rebind" {
                return Err(crate::tool_bridge::REBIND_REQUIRED.into());
            }
            if response["code"] == "restart" {
                return Err(crate::tool_bridge::RESTART_REQUIRED.into());
            }
            return Err(response
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("Lua worker failed")
                .to_string());
        }
        let result = response.get("result").cloned().unwrap_or(Value::Null);
        process.completed_requests += 1;
        if std::env::var_os("TYPEQL_STORAGE_TRACE").is_some() {
            eprintln!(
                "typeql-storage: operation={operation} model_built={} rebind={rebind} object_reads={} decoded_bytes={} object_writes={} write_transactions={} commits={}",
                response["model_built"] == true,response["storage"]["object_reads"],response["storage"]["decoded_bytes"],response["storage"]["object_writes"],response["storage"]["write_transactions"],response["storage"]["commits"]
            );
        }
        // The transport and native database owner can stay idle. Semantic facades
        // and lexical environments were destroyed with the disposable request VM.
        if rebind || response["release_owner"] == true {
            self.process = None;
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::{self, Position};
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
    fn short_cancelled_evaluations_keep_the_worker_and_saved_model() {
        let fixture = Fixture::new();
        let mut worker = Worker::default();
        let source = format!(
            "local until_time=os.clock()+0.4; while os.clock()<until_time do end\n{SOURCE}"
        );
        fixture.hover(&mut worker, &source, json!([]));
        let pid = worker.process.as_ref().unwrap().child.id();
        let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        worker.set_cancellation(flag.clone());
        let canceller = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(150));
            flag.store(true, std::sync::atomic::Ordering::Release);
        });
        fixture.hover(&mut worker, &source, json!([]));
        canceller.join().unwrap();
        assert_eq!(worker.process.as_ref().unwrap().child.id(), pid);
        worker.set_cancellation(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
            false,
        )));
        fixture.hover(&mut worker, &source, json!([]));
        assert_eq!(worker.process.as_ref().unwrap().child.id(), pid);
        assert_eq!(fixture.builds(), 1);
    }

    #[test]
    fn reuses_transport_owner_with_fresh_request_vms_without_rebuilding_model() {
        let fixture = Fixture::new();
        let path = fixture.root.join("consumer.lua");
        fs::write(&path, SOURCE).unwrap();
        let mut worker = Worker::default();
        worker.prepare(&fixture.root, None);
        worker.finish_prepare(&fixture.root);
        assert!(!fixture.root.join("builds").exists());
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
        worker.finish_prepare(&fixture.root);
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
        assert_eq!(worker.process.as_ref().unwrap().child.id(), pid);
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
