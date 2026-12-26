//! The workspace owns one saved model. Notifications record hashes; requests build.
use crate::saved::RequestFailure;
use crate::{
    engine_host::Host,
    saved::{self, CliRequest, SavedReply, SavedRequest},
    worker::Worker,
    workspace::{SourceStamps, Workspace},
};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex, OnceLock, Weak,
    },
    thread::JoinHandle,
};
use typeql_core::refresh::HistoryDelivery;
use typeql_protocol::refresh::{Batch, RefreshPlan};

fn changed_sources(
    previous: &SourceStamps,
    current: &SourceStamps,
    trust_matching_stamps: bool,
) -> Vec<PathBuf> {
    previous
        .iter()
        .filter_map(|(path, stamp)| {
            (!trust_matching_stamps || stamp.is_none() || current.get(path) != Some(stamp))
                .then_some(path)
        })
        .chain(current.keys().filter(|path| !previous.contains_key(*path)))
        .cloned()
        .collect()
}

// Older watchers recorded arbitrary project JSON in the file inventory.
// Ignore those rows on rediscovery, preserving the engine's own SDK inputs.
fn tracked_inputs(workspace: &Workspace, paths: Vec<String>) -> impl Iterator<Item = PathBuf> + '_ {
    paths
        .into_iter()
        .map(PathBuf::from)
        .filter(|path| workspace.accepts_saved_document(path))
}

#[derive(Default)]
struct Status {
    generation: u64,
    recording_saves: usize,
    changed_sources: BTreeSet<PathBuf>,
    demanded: u64,
    completed: u64,
    running: Option<(u64, u64)>,
    rebuild_answers: BTreeMap<u64, Arc<OnceLock<Result<(), RequestFailure>>>>,
    /// Requests waiting for each rebuild attempt. When every waiter of the
    /// running attempt is cancelled, its Lua execution is interrupted.
    rebuild_waiters: BTreeMap<u64, usize>,
    builds: u64,
    report: Value,
    operations: VecDeque<SavedOperation>,
    active_operation: Option<Arc<AtomicBool>>,
    #[cfg(test)]
    before_view_checks: Option<Box<dyn FnOnce() + Send>>,
}
impl Status {
    fn rebuild_ticket(&self) -> u64 {
        // The last waiter may have interrupted Lua before the writer has
        // finished rolling back. A new request must wait for the next
        // attempt, never inherit the previous request's cancellation.
        let interrupted = self.active_operation.as_ref()
            .is_some_and(|flag| flag.load(Ordering::Acquire));
        match self.running {
            Some((attempt, generation)) if generation >= self.generation && !interrupted => attempt,
            _ => self.completed + 1 + u64::from(self.running.is_some()),
        }
    }
}

type Answer = Arc<Mutex<Option<Result<SavedReply, RequestFailure>>>>;
enum QueuedRequest {
    Saved(SavedRequest),
    CheckReport,
}
/// Queries are answered on the builder thread after the rebuild they waited
/// for (architecture §6.4): one queue per workspace, one Lua executor.
struct SavedOperation {
    request: QueuedRequest,
    cancel: Arc<AtomicBool>,
    answer: Answer,
}
struct Shared {
    status: Mutex<Status>,
    // The active build's input snapshot. The journal may wait for a database
    // writer. Request waiters only acquire status.
    pending: Mutex<Arc<BTreeMap<String, Option<String>>>>,
    wake: Condvar,
    stop: Arc<AtomicBool>,
    /// Parses this model caused, on whichever thread performed its operation.
    parse_work: typeql_protocol::lua::ParseWork,
    #[cfg(test)]
    panic_in_module: Arc<AtomicBool>,
    #[cfg(test)]
    panic_before_rebuild: AtomicBool,
    #[cfg(test)]
    recording: Mutex<Option<std::sync::mpsc::Sender<Vec<PathBuf>>>>,
}

impl Shared {
    fn record_saved(
        &self,
        files: &typeql_core::SavedFiles,
        paths: &[PathBuf],
    ) -> Result<(), RequestFailure> {
        self.recording_saves(|| self.journal_saved(files, paths))
    }

    fn recording_saves(
        &self,
        record: impl FnOnce() -> Result<(), RequestFailure>,
    ) -> Result<(), RequestFailure> {
        let _parse_work = self.parse_work.enter();
        {
            let mut status = self.status.lock().unwrap();
            status.generation += 1;
            status.recording_saves += 1;
        }
        let result = record();
        let mut status = self.status.lock().unwrap();
        status.recording_saves -= 1;
        self.wake.notify_all();
        result
    }

    fn journal_saved(
        &self,
        files: &typeql_core::SavedFiles,
        paths: &[PathBuf],
    ) -> Result<(), RequestFailure> {
        #[cfg(test)]
        if let Some(started) = self.recording.lock().unwrap().take() {
            started.send(paths.to_vec()).unwrap();
        }
        loop {
            let snapshot = self.pending.lock().unwrap().clone();
            saved::catch_request_panic("Record saved files", || {
                files.record_all(paths.iter().map(|path| {
                    (
                        path.as_path(),
                        snapshot.get(path.to_string_lossy().as_ref()),
                    )
                }))
            })??;
            let active = self.pending.lock().unwrap();
            // If a build captured or finished while the journal was writing,
            // check again against its new snapshot and the committed hashes.
            if Arc::ptr_eq(&snapshot, &active) {
                return Ok(());
            }
        }
    }

    fn capture_pending(
        &self,
        files: &typeql_core::SavedFiles,
    ) -> Result<BTreeMap<String, Option<String>>, RequestFailure> {
        let mut active = self.pending.lock().unwrap();
        let pending = saved::catch_request_panic("Read pending saves", || files.pending())??;
        *active = Arc::new(pending.clone());
        Ok(pending)
    }

    fn finish_pending(&self, files: &typeql_core::SavedFiles, failed: bool) {
        if failed {
            if let Err(error) = saved::catch_request_panic("Reconcile saved files", || {
                files
                    .clear_redundant_pending()
                    .map_err(RequestFailure::from)
            })
            .and_then(|result| result)
            {
                eprintln!("typeql: cannot reconcile rolled-back saves: {error}");
            }
        }
        *self.pending.lock().unwrap() = Arc::default();
    }
}

pub struct ModelBuilder {
    pub host: Host,
    workspace: Workspace,
    shared: Arc<Shared>,
    source_stamps: Mutex<SourceStamps>,
    thread: Mutex<Option<JoinHandle<()>>>,
    watcher: Mutex<Option<notify::RecommendedWatcher>>,
    remote: Option<crate::workspace_owner::Client>,
}
static PROJECTS: OnceLock<Mutex<HashMap<PathBuf, Weak<ModelBuilder>>>> = OnceLock::new();
impl ModelBuilder {
    pub fn shared(workspace: Workspace) -> Result<Arc<Self>, String> {
        let projects = PROJECTS.get_or_init(Default::default);
        let existing = projects
            .lock()
            .unwrap()
            .get(&workspace.root)
            .and_then(Weak::upgrade);
        if let Some(model) = existing.filter(|model| model.is_alive()) {
            return Ok(model);
        }
        let remote = crate::workspace_owner::Client::connect(&workspace)?;
        let host = Host::remote(remote.clone());
        let model = Arc::new(Self {
            shared: Arc::new(Shared {
                status: Default::default(),
                pending: Default::default(),
                wake: Condvar::new(),
                stop: Arc::new(AtomicBool::new(false)),
                parse_work: host.parse_work().clone(),
                #[cfg(test)]
                panic_in_module: Default::default(),
                #[cfg(test)]
                panic_before_rebuild: Default::default(),
                #[cfg(test)]
                recording: Default::default(),
            }),
            host,
            workspace,
            source_stamps: Mutex::default(),
            thread: Mutex::new(None),
            watcher: Mutex::new(None),
            remote: Some(remote),
        });
        let mut projects = projects.lock().unwrap();
        // Owner startup is serialized across processes by the per-workspace lock.
        if let Some(existing) = projects
            .get(&model.workspace.root)
            .and_then(Weak::upgrade)
            .filter(|model| model.is_alive())
        {
            return Ok(existing);
        }
        projects.insert(model.workspace.root.clone(), Arc::downgrade(&model));
        Ok(model)
    }
    pub(crate) fn owned(workspace: Workspace) -> Result<Arc<Self>, String> {
        Self::owned_with_watcher(workspace, true)
    }
    pub(crate) fn owned_with_watcher(
        workspace: Workspace,
        watch: bool,
    ) -> Result<Arc<Self>, String> {
        use notify::Watcher;
        workspace.verify()?;
        let host = Host::start_owned(workspace.clone())?;
        let shared = Arc::new(Shared {
            status: Mutex::new(Status {
                generation: 1,
                ..Default::default()
            }),
            pending: Default::default(),
            wake: Condvar::new(),
            stop: Arc::new(AtomicBool::new(false)),
            parse_work: host.parse_work().clone(),
            #[cfg(test)]
            panic_in_module: Default::default(),
            #[cfg(test)]
            panic_before_rebuild: Default::default(),
            #[cfg(test)]
            recording: Default::default(),
        });
        let _parse_work = shared.parse_work.enter();
        // Startup only compares saved bytes. The semantic scanner runs at a request barrier.
        let files = host.saved_files().ok_or("Missing saved file controller")?;
        let sources = workspace.source_stamps()?;
        let mut paths: BTreeSet<_> = sources.keys().cloned().collect();
        paths.extend(tracked_inputs(
            &workspace,
            files.paths().map_err(|e| e.to_string())?,
        ));
        files
            .record_all(paths.iter().map(|path| (path.as_path(), None)))
            .map_err(|e| e.to_string())?;
        drop(files);
        let watch_shared = shared.clone();
        let watch_journal = host.saved_file_journal().unwrap().clone();
        let watched = workspace.clone();
        let watcher = if watch {
            let mut watcher =
                notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                    let Ok(event) = event else { return };
                    if matches!(event.kind, notify::EventKind::Access(_)) {
                        return;
                    }
                    let paths: BTreeSet<_> = event
                        .paths
                        .into_iter()
                        .filter(|path| watched.is_saved_input(path))
                        .collect();
                    if !paths.is_empty() && !watch_shared.stop.load(Ordering::Acquire) {
                        let Some(files) = watch_journal.read() else {
                            return;
                        };
                        if let Err(error) = watch_shared
                            .record_saved(&files, &paths.into_iter().collect::<Vec<_>>())
                        {
                            eprintln!("typeql: cannot record saved file: {error}");
                        }
                    }
                })
                .map_err(|e| e.to_string())?;
            watcher
                .watch(&workspace.root, notify::RecursiveMode::Recursive)
                .map_err(|e| e.to_string())?;
            Some(watcher)
        } else {
            None
        };
        let project = workspace.clone();
        let worker_host = host.clone();
        let run = shared.clone();
        let probe_work = typeql_core::interrupt::WorkCounters::current();
        let thread = std::thread::Builder::new()
            .name("typeql-model-builder".into())
            .stack_size(typeql_core::ENGINE_STACK_BYTES)
            .spawn(move || {
                let _probe_work = probe_work.as_ref().map(|work| work.enter());
                manage(project, worker_host, run)
            })
            .map_err(|e| e.to_string())?;
        Ok(Arc::new(Self {
            host,
            workspace,
            shared,
            source_stamps: Mutex::new(sources),
            thread: Mutex::new(Some(thread)),
            watcher: Mutex::new(watcher),
            remote: None,
        }))
    }
    #[cfg(test)]
    pub(crate) fn with_status_lock<T>(&self, run: impl FnOnce() -> T) -> T {
        let _status = self.shared.status.lock().unwrap();
        run()
    }
    pub(crate) fn register_owner(self: &Arc<Self>) {
        PROJECTS
            .get_or_init(Default::default)
            .lock()
            .unwrap()
            .insert(self.workspace.root.clone(), Arc::downgrade(self));
    }
    fn scan_saved_sources(&self) -> Result<SourceStamps, RequestFailure> {
        self.workspace
            .source_stamps()
            .map_err(|error| RequestFailure::new(saved::FailureReason::InputsChanged, error))
    }

    fn observe_saved_sources(&self) -> Result<(), RequestFailure> {
        let mut previous = self.source_stamps.lock().unwrap();
        let current = self.scan_saved_sources()?;
        // The request barrier compares metadata only (§6.3). A failed stat
        // cannot confirm that a listed file is still the accepted version.
        let changed = changed_sources(&previous, &current, true);
        if !changed.is_empty() {
            // A request made after a save must select the next attempt even
            // if the watcher has not observed that save yet.
            let mut status = self.shared.status.lock().unwrap();
            status.generation += 1;
            status.changed_sources.extend(changed);
            *previous = current;
        }
        Ok(())
    }

    pub fn wait(&self, cancel: impl Fn() -> bool) -> Result<(), RequestFailure> {
        if let Some(remote) = &self.remote {
            return remote.wait(cancel);
        }
        if saved::catch_request_panic("Owner request", &cancel)?
            || self.shared.stop.load(Ordering::Acquire)
        {
            return Err(RequestFailure::cancelled());
        }
        self.observe_saved_sources()?;
        let mut status = self.shared.status.lock().unwrap();
        let ticket = status.rebuild_ticket();
        let answer = status.rebuild_answers.entry(ticket).or_default().clone();
        status.demanded = status.demanded.max(ticket);
        *status.rebuild_waiters.entry(ticket).or_default() += 1;
        self.shared.wake.notify_all();
        let result = loop {
            let cancelled = saved::catch_request_panic("Owner request", &cancel);
            if !matches!(cancelled, Ok(false)) || self.shared.stop.load(Ordering::Acquire) {
                break cancelled.and(Err(RequestFailure::cancelled()));
            }
            if let Some(result) = answer.get() {
                break result.clone();
            }
            status = self.shared.wake.wait(status).unwrap();
        };
        let waiters = status.rebuild_waiters.entry(ticket).or_default();
        *waiters -= 1;
        if *waiters == 0 {
            status.rebuild_waiters.remove(&ticket);
            if result.is_err() && answer.get().is_none() {
                // Nobody waits for this rebuild any more: interrupt its Lua.
                if let (Some((running, _)), Some(flag)) = (status.running, &status.active_operation)
                {
                    if running == ticket {
                        flag.store(true, Ordering::Release);
                    }
                }
            }
        }
        result
    }
    #[cfg(test)]
    pub(crate) fn history_delivery_jobs(
        &self,
        preview: &RefreshPlan,
        generation: &str,
        batch: &Batch,
    ) -> Result<Vec<typeql_protocol::refresh::Job>, String> {
        self.history_delivery(preview, generation, batch)
            .map(|delivery| delivery.jobs)
    }

    /// Validate one protected raw delivery against the same saved build
    /// that supplied the adapter's static plan. No history receipt is issued.
    pub(crate) fn history_delivery(
        &self,
        preview: &RefreshPlan,
        generation: &str,
        batch: &Batch,
    ) -> Result<HistoryDelivery, String> {
        let request = SavedRequest::HistoryDelivery {
            preview: Box::new(preview.clone()),
            generation: generation.into(),
            batch: batch.clone(),
        };
        let SavedReply::HistoryDelivery(delivery) = self.execute_saved(request, || false)? else {
            return Err("unexpected saved history delivery response".into());
        };
        Ok(delivery)
    }

    pub(crate) fn execute_saved(
        &self,
        request: SavedRequest,
        cancel: impl Fn() -> bool,
    ) -> Result<SavedReply, RequestFailure> {
        if let Some(remote) = &self.remote {
            let send = |request: &SavedRequest| -> Result<SavedReply, RequestFailure> {
                let reply = remote.call_until(
                    request.workspace_method(),
                    saved::wire(request)?,
                    &cancel,
                )?;
                request.decode_reply(reply)
            };
            // On a mismatch the owner requests the original before planning.
            // Retry once with the same file contents even if the file changed.
            let mut request = request;
            if let Some(original) = request.original_manifest() {
                if let saved::OriginalManifest::Full(manifest) = original {
                    let key = saved::manifest_digest(manifest)?;
                    let full = std::mem::replace(original, saved::OriginalManifest::Digest(key));
                    let reply = send(&request)?;
                    if !matches!(reply, SavedReply::OriginalManifestRequired) {
                        return Ok(reply);
                    }
                    *request.original_manifest().expect("same cost request") = full;
                }
            }
            return send(&request);
        }
        if !matches!(request, SavedRequest::Lua(CliRequest::Close { .. })) {
            if let SavedRequest::Diagnostic { path } = &request {
                self.did_save(Path::new(path))?;
            }
            self.wait(|| cancel())?;
        }
        self.enqueue(QueuedRequest::Saved(request), cancel)
    }
    fn enqueue(
        &self,
        request: QueuedRequest,
        cancel: impl Fn() -> bool,
    ) -> Result<SavedReply, RequestFailure> {
        let answer = Answer::default();
        let flag = Arc::new(AtomicBool::new(false));
        let mut status = self.shared.status.lock().unwrap();
        if saved::catch_request_panic("Owner request", &cancel)?
            || self.shared.stop.load(Ordering::Acquire)
        {
            return Err(RequestFailure::cancelled());
        }
        status.operations.push_back(SavedOperation {
            request,
            cancel: flag.clone(),
            answer: answer.clone(),
        });
        self.shared.wake.notify_all();
        loop {
            if let Some(value) = answer.lock().unwrap().take() {
                return value;
            }
            if saved::catch_request_panic("Owner request", &cancel)?
                || self.shared.stop.load(Ordering::Acquire)
            {
                flag.store(true, Ordering::Release);
                return Err(RequestFailure::cancelled());
            }
            status = self.shared.wake.wait(status).unwrap();
        }
    }
    /// Wake local waiters so they re-check their cancellation predicate. Every
    /// source of cancellation calls this after setting its flag.
    pub fn interrupt(&self) {
        let _status = self.shared.status.lock().unwrap();
        self.shared.wake.notify_all();
    }
    pub fn rebuild(&self, cancel: impl Fn() -> bool) -> Result<Value, RequestFailure> {
        if let Some(remote) = &self.remote {
            return remote.call_until("rebuild", Value::Null, cancel);
        }
        self.wait(cancel)?;
        let _parse_work = self.shared.parse_work.enter();
        let files = self
            .host
            .saved_files()
            .ok_or("Saved model is unavailable")?;
        let model = self.host.published()?;
        let mut report = Self::publication_report(&self.shared, &files, &model)?;
        report["errors"] = saved::wire(model.diagnostics(None)?)?;
        Ok(report)
    }
    pub(crate) fn check(&self, cancel: impl Fn() -> bool) -> Result<Value, RequestFailure> {
        if let Some(remote) = &self.remote {
            return remote.call_until("check", Value::Null, cancel);
        }
        self.wait(&cancel)?;
        Ok(self.enqueue(QueuedRequest::CheckReport, cancel)?.wire()?)
    }
    pub(crate) fn rebuild_errors(
        &self,
        cancel: impl Fn() -> bool,
    ) -> Result<Value, RequestFailure> {
        if let Some(remote) = &self.remote {
            return remote.call_until("rebuild_errors", Value::Null, cancel);
        }
        self.wait(cancel)?;
        self.diagnostics()
    }
    fn diagnostics(&self) -> Result<Value, RequestFailure> {
        // Keep this publication scoped to the open model during shutdown.
        let _files = self
            .host
            .saved_files()
            .ok_or("Saved model is unavailable")?;
        Ok(saved::wire(
            self.host
                .published()?
                .diagnostics(None)
                .map_err(RequestFailure::from)?,
        )?)
    }
    pub fn report(&self) -> Result<Value, String> {
        if let Some(remote) = &self.remote {
            return remote.call("report", Value::Null);
        }
        let _parse_work = self.shared.parse_work.enter();
        let files = self
            .host
            .saved_files()
            .ok_or("Saved model is unavailable")?;
        Self::publication_report(&self.shared, &files, &self.host.published()?)
    }
    fn publication_report(
        shared: &Shared,
        files: &typeql_core::SavedFiles,
        published: &typeql_core::PublishedModel,
    ) -> Result<Value, String> {
        let (building, builds, attempt) = {
            let status = shared.status.lock().unwrap();
            (
                status.running.is_some(),
                status.builds,
                status.report.clone(),
            )
        };
        let names = published.names().map_err(|error| error.to_string())?;
        let names = names
            .iter()
            .map(|(namespace, name, binding)| (namespace, name, binding.report()))
            .collect::<Vec<_>>();
        Ok(
            json!({"revision":published.revision().map_err(|e|e.to_string())?,"pending":files.pending().map_err(|e|e.to_string())?,"building":building,"builds":builds,"attempt":attempt,"parse_work":shared.parse_work.count(),"cells":published.cells().map_err(|error|error.to_string())?,"names":names}),
        )
    }
    pub fn did_save(&self, path: &Path) -> Result<(), RequestFailure> {
        self.record_saved(vec![path.to_path_buf()])
    }
    /// Record reported paths, discovered changes and tracked non-model inputs.
    /// This only records saved bytes for a subsequent request.
    pub fn did_change_files(&self, paths: Vec<PathBuf>) -> Result<(), RequestFailure> {
        if let Some(remote) = &self.remote {
            remote.call_until("saved", json!({"paths":paths,"discover":true}), || false)?;
            return Ok(());
        }
        // Only Unix Stamp includes the file identity and ctime. Where a
        // same-size edit with restored mtime can go unnoticed, retain the
        // full byte comparison on a watched-files notification.
        self.rediscover(paths, cfg!(unix))
    }

    fn rediscover(
        &self,
        paths: Vec<PathBuf>,
        has_file_identity: bool,
    ) -> Result<(), RequestFailure> {
        let mut paths: BTreeSet<_> = paths
            .into_iter()
            .filter(|path| self.workspace.accepts_saved_document(path))
            .collect();
        let files = self
            .host
            .saved_files()
            .ok_or("missing saved file controller")?;
        let tracked = tracked_inputs(&self.workspace, files.paths()?);
        let mut previous = self.source_stamps.lock().unwrap();
        let current = self.scan_saved_sources()?;
        let changed = changed_sources(&previous, &current, has_file_identity);
        paths.extend(tracked.filter(|path| !current.contains_key(path)));
        paths.extend(changed.iter().cloned());
        if paths.is_empty() {
            return Ok(());
        }
        self.shared.recording_saves(|| {
            // Make the new inventory visible only once requests will wait for
            // this save. Don't hold the inventory lock while waiting for redb.
            *previous = current;
            drop(previous);
            let paths = paths.into_iter().collect::<Vec<_>>();
            let result = self.shared.journal_saved(&files, &paths);
            if result.is_err() {
                self.shared
                    .status
                    .lock()
                    .unwrap()
                    .changed_sources
                    .extend(changed);
            }
            result
        })
    }
    pub(crate) fn record_saved(&self, mut paths: Vec<PathBuf>) -> Result<(), RequestFailure> {
        paths.retain(|path| self.workspace.accepts_saved_document(path));
        if paths.is_empty() {
            return Ok(());
        }
        if let Some(remote) = &self.remote {
            remote.call_until("saved", json!({"paths":paths}), || false)?;
            return Ok(());
        }
        let files = self
            .host
            .saved_files()
            .ok_or("missing saved file controller")?;
        self.shared.record_saved(&files, &paths)
    }
    pub fn shutdown(&self) {
        if self.remote.is_some() {
            return;
        }
        let mut thread = self.thread.lock().unwrap();
        self.shared.stop.store(true, Ordering::Release);
        if let Some(cancel) = &self.shared.status.lock().unwrap().active_operation {
            cancel.store(true, Ordering::Release);
        }
        self.shared.wake.notify_all();
        self.watcher.lock().unwrap().take();
        if let Some(thread) = thread.take() {
            let _ = thread.join();
        }
        self.host.shutdown();
    }
    pub fn builds(&self) -> u64 {
        self.shared.status.lock().unwrap().builds
    }
    pub fn is_alive(&self) -> bool {
        !self.shared.stop.load(Ordering::Acquire)
            && self.remote.as_ref().is_none_or(|r| r.is_alive())
    }
    pub fn input_version(&self) -> Result<String, String> {
        if let Some(remote) = &self.remote {
            return remote
                .call("inputs", Value::Null)?
                .as_str()
                .map(str::to_owned)
                .ok_or("Invalid saved inputs".into());
        }
        let _parse_work = self.shared.parse_work.enter();
        let files = self
            .host
            .saved_files()
            .ok_or("Saved model is unavailable")?;
        Ok(json!([
            files.revision().map_err(|e| e.to_string())?,
            files.pending().map_err(|e| e.to_string())?
        ])
        .to_string())
    }
}
impl Drop for ModelBuilder {
    fn drop(&mut self) {
        self.shutdown();
    }
}
/// The check of every returned view runs after the saved wave, and one view
/// can take long. The journal names the view being prepared and the time of
/// the whole pass, so a silent check is not mistaken for a stopped owner.
pub(crate) fn checked_views(
    root: &Path,
    model: &typeql_core::PublishedModel,
) -> Result<Vec<typeql_core::CellDiagnostic>, RequestFailure> {
    /// Writes `views.end` however the pass ends, a panic included: the view
    /// it stopped at is the one that was started and not finished.
    struct Pass<'a> {
        root: &'a Path,
        start: std::time::Instant,
        views: u64,
        current: Option<String>,
        error: Option<String>,
        completed: bool,
    }
    impl Drop for Pass<'_> {
        fn drop(&mut self) {
            let mut details = json!({
                "views":self.views,
                "elapsed_ms":self.start.elapsed().as_millis() as u64,
                "completed":self.completed,
            });
            if !self.completed {
                details["stopped_at"] = json!(self.current);
                details["error"] = json!(self.error.as_deref().unwrap_or("the check panicked"));
            }
            crate::journal::event(self.root, "views.end", details);
        }
    }
    crate::journal::event(root, "views.begin", json!({}));
    let mut pass = Pass {
        root,
        start: std::time::Instant::now(),
        views: 0,
        current: None,
        error: None,
        completed: false,
    };
    let result = model.checked_diagnostics_observed(None, &mut |view| match view {
        typeql_core::ViewCheck::Start(module) => {
            pass.current = Some(module.to_owned());
            crate::journal::event(root, "view.check", json!({"module":module}));
        }
        typeql_core::ViewCheck::End { module, elapsed_ms, completed } => {
            if completed {
                pass.views += 1;
                pass.current = None;
            }
            crate::journal::event(
                root,
                "view.end",
                json!({"module":module,"elapsed_ms":elapsed_ms,"completed":completed}),
            );
        }
    });
    match &result {
        Ok(_) => pass.completed = true,
        Err(error) => pass.error = Some(error.to_string()),
    }
    drop(pass);
    Ok(result?)
}

fn manage(workspace: Workspace, host: Host, shared: Arc<Shared>) {
    let _parse_work = shared.parse_work.enter();
    let builder = || {
        let mut worker = Worker::builder(host.clone());
        #[cfg(test)]
        {
            worker.panic_in_module = shared.panic_in_module.clone();
        }
        worker.set_cancellation(shared.stop.clone());
        worker
    };
    let mut worker = builder();
    let files = host.saved_files().expect("owned builder has saved files");
    loop {
        let (attempt, mut changed_sources) = {
            let mut status = shared.status.lock().unwrap();
            while (status.demanded <= status.completed || status.recording_saves != 0)
                && status.operations.is_empty()
                && !shared.stop.load(Ordering::Acquire)
            {
                status = shared.wake.wait(status).unwrap();
            }
            if shared.stop.load(Ordering::Acquire) {
                break;
            }
            if status.demanded <= status.completed || status.recording_saves != 0 {
                let task = status.operations.pop_front().unwrap();
                status.active_operation = Some(task.cancel.clone());
                drop(status);
                if !task.cancel.load(Ordering::Acquire) {
                    let result = match saved::catch_request_panic("Saved request", || {
                        worker.set_cancellation(task.cancel.clone());
                        match task.request {
                            QueuedRequest::Saved(request) => {
                                worker.query_saved(&workspace, request)
                            }
                            QueuedRequest::CheckReport => {
                                // Keep the report and view checks on the same publication.
                                let model = host.published()?;
                                let mut report =
                                    ModelBuilder::publication_report(&shared, &files, &model)?;
                                #[cfg(test)]
                                {
                                    let hook =
                                        shared.status.lock().unwrap().before_view_checks.take();
                                    if let Some(hook) = hook {
                                        hook();
                                    }
                                }
                                report["errors"] = saved::wire(checked_views(&workspace.root, &model)?)?;
                                Ok(SavedReply::Checked(report))
                            }
                        }
                    }) {
                        Ok(result) => result,
                        Err(error) => {
                            worker = builder();
                            Err(error)
                        }
                    };
                    *task.answer.lock().unwrap() = Some(result);
                }
                worker.set_cancellation(shared.stop.clone());
                let mut status = shared.status.lock().unwrap();
                status.active_operation = None;
                shared.wake.notify_all();
                continue;
            }
            let attempt = status.completed + 1;
            let generation = status.generation;
            status.running = Some((attempt, generation));
            // The same flag interrupts Lua and the semantic work in Rust.
            let interrupt = host.interrupt();
            interrupt.store(false, Ordering::Release);
            status.active_operation = Some(interrupt.clone());
            worker.set_cancellation(interrupt);
            let changed_sources = std::mem::take(&mut status.changed_sources)
                .into_iter()
                .collect::<Vec<_>>();
            (attempt, changed_sources)
        };
        let parsed = shared.parse_work.count();
        let mut revision = 0;
        let mut did_build = false;
        let mut attempted_storage = crate::engine_host::RebuildOutcome::default();
        let mut transaction = None;
        let result = saved::catch_request_panic("Model builder", || {
            revision = host.published()?.revision()?;
            #[cfg(test)]
            if shared.panic_before_rebuild.swap(false, Ordering::AcqRel) {
                panic!("injected builder request panic");
            }
            if !changed_sources.is_empty() {
                shared.journal_saved(&files, &changed_sources)?;
                changed_sources.clear();
            }
            let pending = shared.capture_pending(&files)?;
            saved::catch_request_panic("Saved rebuild", || {
                if pending.is_empty() {
                    return Ok(
                        json!({"status":"noop","revision":revision,"modules":[],"modules_executed":0,"new_cells":0,"writes":0,"write_tables":{},"deleted_cells":0,"memo_hits":0,"parsed":0}),
                    );
                }
                did_build = true;
                let current = Workspace::load(&workspace.root)?;
                current.verify()?;
                let deadline = crate::deadline::Deadline::new(crate::deadline::Budget::Rebuild);
                let check = || {
                    if shared.stop.load(Ordering::Acquire) {
                        return Err(RequestFailure::cancelled());
                    }
                    if deadline.expired() {
                        return Err(deadline.failure());
                    }
                    Ok(())
                };
                host.rebuild_begin_until(check)?;
                transaction = Some(pending.clone());
                check()?;
                host.refresh(current.clone())
                    .recv()
                    .map_err(|e| e.to_string())??;
                let built = worker.build_model(&current, &pending);
                let successful = built.is_ok();
                let storage = host.rebuild_finish(successful, pending);
                transaction = None;
                let storage = storage?;
                attempted_storage = storage.clone();
                let response = built?;
                if !storage.committed {
                    return Err(storage.error.map_or_else(
                        || "Saved rebuild aborted before publication".into(),
                        RequestFailure::from,
                    ));
                }
                Ok(
                    json!({"status":"success","revision":files.revision().map_err(|e|e.to_string())?,"modules":storage.modules,"modules_executed":storage.modules.len(),"new_cells":storage.storage.cells_created,"writes":storage.storage.writes,"write_tables":storage.storage.write_tables,"deleted_cells":storage.storage.cells_deleted,"memo_hits":storage.memo_hits,"parsed":shared.parse_work.count()-parsed,"constructor_calls":response.constructor_calls}),
                )
            })?
        }).and_then(|result| result);
        if let Some(pending) = transaction {
            match host.rebuild_finish(false, pending) {
                Ok(storage) => attempted_storage = storage,
                Err(error) => eprintln!("typeql: cannot abort interrupted rebuild: {error}"),
            }
        }
        shared.finish_pending(&files, result.is_err());
        let completion = result.as_ref().map(|_| ()).map_err(Clone::clone);
        let report = match result {
            Ok(report) => report,
            Err(error) => {
                worker = builder();
                json!({"status":"failed","error":error.message,"reason":error.reason,"revision":revision,"modules":attempted_storage.modules,"modules_executed":attempted_storage.modules.len(),"new_cells":attempted_storage.storage.cells_created,"writes":attempted_storage.storage.writes,"write_tables":attempted_storage.storage.write_tables,"deleted_cells":attempted_storage.storage.cells_deleted,"memo_hits":attempted_storage.memo_hits,"parsed":shared.parse_work.count()-parsed})
            }
        };
        worker.set_cancellation(shared.stop.clone());
        let mut status = shared.status.lock().unwrap();
        status.changed_sources.extend(changed_sources);
        status.running = None;
        status.active_operation = None;
        host.interrupt().store(false, Ordering::Release);
        status.completed = attempt;
        if did_build && completion.is_ok() {
            status.builds += 1;
        }
        status.report = report;
        if let Some(answer) = status.rebuild_answers.remove(&attempt) {
            let _ = answer.set(completion);
        }
        shared.wake.notify_all();
    }
}

#[cfg(test)]
mod callable_rebuild_tests;

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    pub(crate) struct Fixture {
        pub(crate) root: PathBuf,
        pub(crate) model: Arc<ModelBuilder>,
    }
    impl Fixture {
        pub(crate) fn new() -> Self {
            Self::with_watcher(true)
        }
        fn with_watcher(watch: bool) -> Self {
            let root =
                std::env::temp_dir().join(format!("typeql-saved-builder-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&root).unwrap();
            let library = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
            std::fs::write(
                root.join("typeql.json"),
                json!({"library":library}).to_string(),
            )
            .unwrap();
            std::fs::write(
                root.join("project.lua"),
                "tq.namespace('fixture');return true",
            )
            .unwrap();
            let model =
                ModelBuilder::owned_with_watcher(Workspace::load(&root).unwrap(), watch).unwrap();
            Self { root, model }
        }
    }
    #[test]
    fn builder_request_panic_preserves_pending_and_next_request_rebuilds() {
        let fixture = Fixture::new();
        let pending = fixture.model.report().unwrap()["pending"].clone();
        assert!(!pending.as_object().unwrap().is_empty());
        fixture
            .model
            .shared
            .panic_before_rebuild
            .store(true, Ordering::Release);
        let failure = fixture.model.rebuild(|| false).unwrap_err();
        assert_eq!(failure.reason, saved::FailureReason::Internal);
        assert_eq!(
            failure.message,
            "Model builder panicked: injected builder request panic"
        );
        assert_eq!(fixture.model.report().unwrap()["pending"], pending);
        let recovered = fixture.model.rebuild(|| false).unwrap();
        assert_eq!(recovered["attempt"]["status"], "success");
        assert!(recovered["pending"].as_object().unwrap().is_empty());
    }

    #[test]
    fn a_retry_during_cancelled_rebuild_rollback_gets_the_next_ticket() {
        let interrupt = Arc::new(AtomicBool::new(false));
        let mut status = Status {
            completed: 3,
            running: Some((4, 2)),
            generation: 2,
            active_operation: Some(interrupt.clone()),
            ..Default::default()
        };
        assert_eq!(status.rebuild_ticket(), 4);
        interrupt.store(true, Ordering::Release);
        assert_eq!(status.rebuild_ticket(), 5);
        status.running = None;
        status.completed = 4;
        status.active_operation = None;
        assert_eq!(status.rebuild_ticket(), 5);
    }

    #[test]
    fn check_uses_one_request_barrier_for_the_report_and_diagnostics() {
        let fixture = Fixture::with_watcher(false);
        let model = &fixture.model;
        let before = model.check(|| false).unwrap();
        assert_eq!(before["errors"], json!([]));
        assert_eq!(model.shared.status.lock().unwrap().completed, 1);

        std::fs::write(fixture.root.join("project.lua"), "error('new failure')").unwrap();
        let checked = model.check(|| false).unwrap();
        assert_ne!(before["revision"], checked["revision"]);
        assert!(checked["errors"].to_string().contains("new failure"));
        assert_eq!(checked["attempt"]["revision"], checked["revision"]);
        let status = model.shared.status.lock().unwrap();
        assert_eq!(status.completed, 2);
        assert_eq!(status.report, checked["attempt"]);
    }

    #[test]
    fn a_save_during_check_is_published_for_the_next_request() {
        use std::{sync::mpsc, time::Duration};
        let fixture = Fixture::with_watcher(false);
        let model = &fixture.model;
        let before = model.rebuild(|| false).unwrap();
        let (pinned, ready) = mpsc::channel();
        let (resume, released) = mpsc::channel();
        model.shared.status.lock().unwrap().before_view_checks = Some(Box::new(move || {
            pinned.send(()).unwrap();
            released.recv_timeout(Duration::from_secs(30)).unwrap();
        }));
        let check = || {
            let model = model.clone();
            std::thread::spawn(move || model.check(|| false).unwrap())
        };
        let first = check();
        ready.recv_timeout(Duration::from_secs(10)).unwrap();
        std::fs::write(fixture.root.join("project.lua"), "error('second revision')").unwrap();
        model.did_change_files(Vec::new()).unwrap();
        let pending = model.report().unwrap();
        assert_eq!(pending["revision"], before["revision"]);
        assert!(!pending["pending"].as_object().unwrap().is_empty());

        let second = check();
        let (status, _) = model
            .shared
            .wake
            .wait_timeout_while(
                model.shared.status.lock().unwrap(),
                Duration::from_secs(10),
                |status| status.demanded <= status.completed,
            )
            .unwrap();
        assert!(status.demanded > status.completed);
        drop(status);
        resume.send(()).unwrap();
        let first = first.join().unwrap();
        let second = second.join().unwrap();
        assert_eq!(first["revision"], before["revision"]);
        assert_eq!(first["errors"], json!([]));
        assert_ne!(second["revision"], before["revision"]);
        assert!(second["errors"].to_string().contains("second revision"));
        assert_eq!(second["attempt"]["revision"], second["revision"]);
        assert!(second["pending"].as_object().unwrap().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn incomplete_discovery_blocks_requests_without_recording_deletions() {
        let fixture = Fixture::with_watcher(false);
        let model = &fixture.model;
        let before = model.check(|| false).unwrap();
        let stamps = model.source_stamps.lock().unwrap().clone();
        let hidden = fixture.root.with_extension("hidden");
        std::fs::rename(&fixture.root, &hidden).unwrap();
        let request = model.check(|| false);
        let notification = model.did_change_files(Vec::new());
        std::fs::rename(&hidden, &fixture.root).unwrap();

        for error in [request.unwrap_err(), notification.unwrap_err()] {
            assert_eq!(error.reason, saved::FailureReason::InputsChanged);
            assert!(error.message.contains("incomplete saved source scan"));
        }
        assert_eq!(*model.source_stamps.lock().unwrap(), stamps);
        let recovered = model.check(|| false).unwrap();
        assert_eq!(recovered["revision"], before["revision"]);
        assert!(recovered["pending"].as_object().unwrap().is_empty());
        std::fs::write(fixture.root.join("project.lua"), "error('new revision')").unwrap();
        let changed = model.check(|| false).unwrap();
        assert!(changed["errors"].to_string().contains("new revision"));
    }

    #[cfg(unix)]
    #[test]
    fn saved_inventory_observes_replacements_without_rereading_unchanged_files() {
        use typeql_core::interrupt::{WorkCounters, WorkKind};

        let work = WorkCounters::default();
        let _scope = work.enter();
        let fixture = Fixture::with_watcher(false);
        let model = &fixture.model;
        let reads = || {
            (
                work.count(WorkKind::SavedHashReads),
                work.count(WorkKind::SavedSourceReads),
            )
        };
        let path = fixture.root.join("project.lua");
        std::fs::write(&path, "error('before')").unwrap();
        let before = model.check(|| false).unwrap();
        assert!(before["errors"].to_string().contains("before"));
        let prior = reads();
        model.check(|| false).unwrap();
        assert_eq!(reads(), prior);

        let replacement = fixture.root.join("next.tmp");
        std::fs::write(&replacement, "error('after!')").unwrap();
        std::fs::File::open(&replacement)
            .unwrap()
            .set_modified(std::fs::metadata(&path).unwrap().modified().unwrap())
            .unwrap();
        std::fs::rename(replacement, &path).unwrap();
        let after = model.check(|| false).unwrap();
        assert!(after["errors"].to_string().contains("after!"));
        assert_eq!(reads(), (prior.0 + 1, prior.1 + 1));
    }

    #[test]
    fn unknown_stamps_cannot_establish_unchanged_sources() {
        let path = PathBuf::from("unknown.lua");
        let unknown = SourceStamps::from([(path.clone(), None)]);
        assert_eq!(changed_sources(&unknown, &unknown, true), [path]);
    }

    #[test]
    fn watched_changes_rediscover_edits_hidden_by_weak_metadata() {
        use std::fs;
        let fixture = Fixture::with_watcher(false);
        let model = &fixture.model;
        let path = fixture.root.join("unreported.lua");
        let reported = fixture.root.join("project.lua");
        fs::write(&path, "error('before')").unwrap();
        let before = model.check(|| false).unwrap();
        assert!(before["errors"].to_string().contains("before"));
        let stamp = fs::metadata(&path).unwrap();
        fs::write(&path, "error('after!')").unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(stamp.modified().unwrap())
            .unwrap();
        let edited = fs::metadata(&path).unwrap();
        assert_eq!(stamp.len(), edited.len());
        assert_eq!(stamp.modified().unwrap(), edited.modified().unwrap());
        if cfg!(unix) {
            // Simulate the same metadata collision on hosts that also track ctime.
            *model.source_stamps.lock().unwrap() = model.workspace.source_stamps().unwrap();
            model.rediscover(vec![reported], false).unwrap();
        } else {
            model.did_change_files(vec![reported]).unwrap();
        }
        let pending = model.report().unwrap();
        assert!(pending["pending"].get(path.to_str().unwrap()).is_some());
        let after = model.check(|| false).unwrap();
        assert_ne!(before["revision"], after["revision"]);
        assert!(after["errors"].to_string().contains("after!"));
        assert!(!after["errors"].to_string().contains("before"));
    }

    #[cfg(unix)]
    #[test]
    fn watched_changes_hash_only_reported_or_changed_modules() {
        let fixture = Fixture::with_watcher(false);
        let model = &fixture.model;
        let path = |name| fixture.root.join(name);
        for name in ["reported.lua", "changed.lua", "removed.lua"] {
            std::fs::write(path(name), "return true").unwrap();
        }
        model.wait(|| false).unwrap();
        let before = model.report().unwrap();
        std::fs::remove_file(path("removed.lua")).unwrap();
        std::fs::write(path("changed.lua"), "return tq.Unit").unwrap();
        std::fs::write(path("added.lua"), "return true").unwrap();

        let (send, received) = std::sync::mpsc::channel();
        *model.shared.recording.lock().unwrap() = Some(send);
        model.did_change_files(vec![path("reported.lua")]).unwrap();
        let recorded = received
            .try_recv()
            .unwrap()
            .into_iter()
            .filter(|file| model.workspace.module_name(file).is_some())
            .collect::<BTreeSet<_>>();
        assert_eq!(
            recorded,
            BTreeSet::from([
                path("added.lua"),
                path("changed.lua"),
                path("removed.lua"),
                path("reported.lua")
            ])
        );
        let pending = model.report().unwrap();
        assert_eq!(pending["revision"], before["revision"]);
        assert_eq!(pending["parse_work"], before["parse_work"]);
        for name in ["added.lua", "changed.lua", "removed.lua"] {
            assert!(pending["pending"]
                .get(path(name).to_str().unwrap())
                .is_some());
        }

        let (send, received) = std::sync::mpsc::channel();
        *model.shared.recording.lock().unwrap() = Some(send);
        let built = model.rebuild(|| false).unwrap();
        assert!(
            received.try_recv().is_err(),
            "journaled the same save twice"
        );
        assert_eq!(built["errors"], json!([]));
        assert!(built["pending"].as_object().unwrap().is_empty());
        assert_ne!(built["revision"], before["revision"]);
    }

    #[test]
    fn failed_rediscovery_still_retries_unreported_changes() {
        let fixture = Fixture::with_watcher(false);
        let model = &fixture.model;
        model.wait(|| false).unwrap();
        std::fs::write(fixture.root.join("other.lua"), "return true").unwrap();
        let invalid = fixture.root.join("invalid\0file");
        assert!(model.did_change_files(vec![invalid]).is_err());
        let built = model.rebuild(|| false).unwrap();
        assert_eq!(built["attempt"]["modules"], json!(["other"]));
        assert!(built["pending"].as_object().unwrap().is_empty());
    }

    #[test]
    fn report_notifications_and_rediscovery_preserve_revision() {
        let fixture = Fixture::with_watcher(false);
        let model = &fixture.model;
        let before = model.rebuild(|| false).unwrap();
        let path = fixture.root.join("result.json");
        std::fs::write(&path, "{}").unwrap();
        model.did_save(&path).unwrap();
        model.did_change_files(vec![path.clone()]).unwrap();
        assert_eq!(
            model.rebuild(|| false).unwrap()["revision"],
            before["revision"]
        );

        // Simulate a pending notification left by the former watcher.
        model
            .host
            .saved_files()
            .unwrap()
            .record(&path, None)
            .unwrap();
        let recovered = model.rebuild(|| false).unwrap();
        assert!(recovered["pending"].as_object().unwrap().is_empty());
        std::fs::write(&path, "[]").unwrap();
        model.did_change_files(Vec::new()).unwrap();
        assert_eq!(
            model.rebuild(|| false).unwrap()["revision"],
            recovered["revision"]
        );
    }

    #[test]
    fn missing_saved_file_does_not_rebuild_when_pending_is_empty() {
        let fixture = Fixture::new();
        let path = fixture.root.join("project.lua");
        std::fs::remove_file(&path).unwrap();
        fixture.model.did_save(&path).unwrap();
        assert!(fixture.model.report().unwrap()["pending"]
            .as_object()
            .unwrap()
            .is_empty());
        for _ in 0..2 {
            let report = fixture.model.rebuild(|| false).unwrap();
            assert_eq!(report["attempt"]["status"], "noop");
            assert_eq!(report["builds"], 0);
        }
    }

    #[test]
    fn directory_moves_across_the_module_boundary_need_no_notification() {
        let fixture = Fixture::with_watcher(false);
        let hidden = fixture.root.join("node_modules");
        let visible = fixture.root.join("nested");
        std::fs::create_dir_all(hidden.join("child")).unwrap();
        std::fs::write(hidden.join("child/probe.lua"), "error('moved module')").unwrap();
        let errors = || fixture.model.check(|| false).unwrap()["errors"].clone();
        assert_eq!(errors(), json!([]));
        std::fs::rename(&hidden, &visible).unwrap();
        assert!(errors().to_string().contains("moved module"));
        std::fs::rename(&visible, &hidden).unwrap();
        assert_eq!(errors(), json!([]));
        std::fs::rename(&hidden, &visible).unwrap();
        assert!(errors().to_string().contains("moved module"));
    }

    #[test]
    fn recreated_saved_file_is_discovered_without_a_notification() {
        let fixture = Fixture::with_watcher(false);
        let path = fixture.root.join("project.lua");
        let files = fixture.model.host.saved_files().unwrap();
        std::fs::remove_file(&path).unwrap();
        fixture.model.did_save(&path).unwrap();
        std::fs::write(&path, "return true").unwrap();
        assert!(!files.is_tracked(&path).unwrap());
        assert_eq!(
            fixture.model.rebuild(|| false).unwrap()["attempt"]["status"],
            "success"
        );
        assert!(files.is_tracked(&path).unwrap());
        fixture.model.did_save(&path).unwrap();
        assert_eq!(
            fixture.model.rebuild(|| false).unwrap()["attempt"]["status"],
            "noop"
        );
    }

    #[test]
    fn module_build_panic_rolls_back_and_the_next_request_publishes_the_edit() {
        let fixture = Fixture::new();
        let before = fixture.model.rebuild(|| false).unwrap();
        let path = fixture.root.join("project.lua");
        std::fs::write(
            &path,
            "tq.namespace('fixture').edited=tq.String;return true",
        )
        .unwrap();
        fixture.model.did_save(&path).unwrap();
        fixture
            .model
            .shared
            .panic_in_module
            .store(true, Ordering::Release);
        let failure = fixture.model.rebuild(|| false).unwrap_err();
        assert_eq!(failure.reason, saved::FailureReason::Internal);
        assert_eq!(
            failure.message,
            "Saved rebuild panicked: injected panic after executing project"
        );
        let failed = fixture.model.report().unwrap();
        assert_eq!(failed["revision"], before["revision"]);
        assert_eq!(failed["names"], before["names"]);
        assert_eq!(failed["cells"], before["cells"]);
        assert_eq!(failed["building"], false);
        assert!(!failed["pending"].as_object().unwrap().is_empty());

        let repaired = fixture.model.rebuild(|| false).unwrap();
        assert!(repaired["revision"].as_u64() > before["revision"].as_u64());
        assert!(repaired["names"]
            .as_array()
            .unwrap()
            .iter()
            .any(|name| { name[0] == "fixture" && name[1] == "edited" }));
        assert!(repaired["pending"].as_object().unwrap().is_empty());
    }
    #[test]
    fn module_error_preserves_literal_runtime_error_and_traceback_text() {
        let fixture = Fixture::new();
        let path = fixture.root.join("project.lua");
        std::fs::write(
            &path,
            "error([[runtime error: legitimate\nstack traceback:\nliteral text]])",
        )
        .unwrap();
        fixture.model.did_save(&path).unwrap();
        let report = fixture.model.rebuild(|| false).unwrap();
        assert!(
            report["errors"].as_array().unwrap().iter().any(|error| {
                error["message"] == "runtime error: legitimate\nstack traceback:\nliteral text"
            }),
            "{report}"
        );
    }

    #[test]
    fn rethrown_lua_error_keeps_its_cell_after_its_source_line_moves() {
        use typeql_core::read_model::{InspectTarget, Inspection};
        let fixture = Fixture::new();
        let path = fixture.root.join("project.lua");
        let source = "local ok, failure = pcall(function()\n  error('rebroadcast cause')\nend)\nassert(not ok)\nerror(failure, 0)\n";
        let error_at = |source: &str| {
            std::fs::write(&path, source).unwrap();
            fixture.model.did_save(&path).unwrap();
            let report = fixture.model.rebuild(|| false).unwrap();
            assert_eq!(report["attempt"]["modules_executed"], 1);
            let Inspection::Names(names) = fixture
                .model
                .host
                .published()
                .unwrap()
                .inspect(InspectTarget::Diagnostics {
                    module: "project".into(),
                })
                .unwrap()
            else {
                panic!("expected saved module diagnostic names");
            };
            let [failure]: [_; 1] = names
                .into_values()
                .flatten()
                .collect::<Vec<_>>()
                .try_into()
                .unwrap_or_else(|failures: Vec<_>| {
                    panic!("expected one diagnostic, got {}", failures.len())
                });
            (
                failure.cell,
                failure.message,
                saved::wire(failure.location).unwrap(),
            )
        };

        let (first, first_message, first_location) = error_at(source);
        let (second, second_message, second_location) =
            error_at(&format!("local moved = true\n\n{source}"));
        assert_eq!(first, second);
        assert_eq!(first_message.as_deref(), Some("rebroadcast cause"));
        assert_eq!(second_message, first_message);
        assert_eq!(first_location["line"], 2);
        assert_eq!(second_location["line"], 4);
        assert_eq!(second_location["path"], crate::platform::normalized(&path));
    }

    #[test]
    #[cfg(unix)]
    fn wait_can_cancel_while_a_saved_notification_waits_for_the_rebuild_writer() {
        use std::{fs::OpenOptions, process::Command, sync::mpsc, time::Duration};
        let fixture = Fixture::new();
        fixture.model.watcher.lock().unwrap().take();
        fixture.model.host.rebuild_begin().unwrap();
        let fifo = fixture.root.join("held-writer");
        assert!(Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success());
        let write_transaction = {
            let host = fixture.model.host.clone();
            let fifo = fifo.clone();
            std::thread::spawn(move || host.saved_files().unwrap().record(&fifo, None))
        };
        // Opening this endpoint proves the first recorder holds the redb writer.
        let held = OpenOptions::new().write(true).open(&fifo).unwrap();
        std::fs::remove_file(&fifo).unwrap();
        let (recording, started) = mpsc::channel();
        *fixture.model.shared.recording.lock().unwrap() = Some(recording);
        let recorder = {
            let model = fixture.model.clone();
            let path = fixture.root.join("project.lua");
            std::thread::spawn(move || model.did_save(&path))
        };
        started.recv_timeout(Duration::from_secs(2)).unwrap();

        let (answer, received) = mpsc::channel();
        let waiter = {
            let model = fixture.model.clone();
            std::thread::spawn(move || answer.send(model.wait(|| true)).unwrap())
        };
        let cancelled = received.recv_timeout(Duration::from_secs(2));
        drop(held);
        write_transaction.join().unwrap().unwrap();
        fixture
            .model
            .host
            .rebuild_finish(false, BTreeMap::new())
            .unwrap();
        recorder.join().unwrap().unwrap();
        waiter.join().unwrap();
        let failure = cancelled
            .expect("wait blocked behind the save recorder")
            .unwrap_err();
        assert_eq!(failure.message, "TypeQL request cancelled");
        assert_eq!(failure.reason, saved::FailureReason::Cancelled);
    }

    #[test]
    #[cfg(unix)]
    fn shutdown_cancels_rebuild_waiting_for_a_running_saved_script() {
        use std::{
            sync::mpsc,
            time::{Duration, Instant},
        };
        let fixture = Fixture::new();
        let model = fixture.model.clone();
        let script = model.host.connect().unwrap();
        assert_eq!(model.host.bind_script(script.session).unwrap(), 1);

        let request = {
            let model = model.clone();
            std::thread::spawn(move || model.wait(|| false))
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        while !model.report().unwrap()["building"].as_bool().unwrap() {
            assert!(
                Instant::now() < deadline,
                "the builder never attempted its rebuild"
            );
            std::thread::yield_now();
        }
        let (answer, received) = mpsc::channel();
        let shutdown = {
            let model = model.clone();
            std::thread::spawn(move || {
                model.shutdown();
                answer.send(()).unwrap();
            })
        };
        let shutdown_while_connected = received.recv_timeout(Duration::from_secs(2));
        drop(script);
        shutdown.join().unwrap();
        let failure = request.join().unwrap().unwrap_err();
        assert_eq!(failure.reason, saved::FailureReason::Cancelled);
        shutdown_while_connected.expect("shutdown waited for the script connection to close");
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            self.model.shutdown();
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
    #[test]
    fn wait_checks_newly_observed_inputs_before_returning_ready() {
        let fixture = Fixture::new();
        fixture.model.wait(|| false).unwrap();
        let revision = fixture.model.report().unwrap()["revision"].clone();
        let path = fixture.root.join("project.lua");
        std::fs::write(&path, "tq.namespace('fixture').value=tq.String;return true").unwrap();
        fixture.model.did_save(&path).unwrap();
        fixture.model.wait(|| false).unwrap();
        assert!(fixture.model.report().unwrap()["revision"].as_u64() > revision.as_u64());
        assert!(fixture.model.report().unwrap()["pending"]
            .as_object()
            .unwrap()
            .is_empty());
    }
    #[test]
    fn saved_checks_stamps_synchronously_and_preserves_the_accepted_version() {
        let fixture = Fixture::new();
        fixture.model.wait(|| false).unwrap();
        let before = fixture.model.report().unwrap();
        let path = fixture.root.join("project.lua");
        let original = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, format!("-- saved trivia\n{original}")).unwrap();
        fixture.model.did_save(&path).unwrap();
        let pending = fixture.model.report().unwrap();
        assert_eq!(pending["revision"], before["revision"]);
        assert_eq!(pending["parse_work"], before["parse_work"]);
        assert!(!pending["pending"].as_object().unwrap().is_empty());
        std::fs::write(&path, original).unwrap();
        fixture.model.did_save(&path).unwrap();
        assert!(fixture.model.report().unwrap()["pending"]
            .as_object()
            .unwrap()
            .is_empty());
    }
}
