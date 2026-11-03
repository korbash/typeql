//! Protocol handling stays responsive while the two semantic workers evaluate.
use crate::{
    live,
    model_builder::ModelBuilder,
    protocol::{self, Explorer},
    requests::{self, Document},
    syntax,
    worker::{Worker, REQUEST_CANCELLED},
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    io::{BufRead, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicI64, Ordering},
        mpsc, Arc, Mutex, RwLock,
    },
};

struct Control {
    uri: Option<String>,
    id: Value,
    cancel: Arc<AtomicBool>,
    reason: AtomicI64,
    replied: AtomicBool,
    diagnostic: bool,
    publish: bool,
}
type Pending = Arc<Mutex<HashMap<String, Arc<Control>>>>;
fn cancel_requests<W: Write>(
    pending: &Pending,
    output: &Arc<Mutex<W>>,
    matches: impl Fn(&Control) -> bool,
    code: i64,
) -> Result<(), String> {
    let mut active = pending.lock().unwrap();
    let keys: Vec<_> = active
        .iter()
        .filter(|(_, v)| matches(v))
        .map(|(k, _)| k.clone())
        .collect();
    for key in keys {
        let control = active.remove(&key).unwrap();
        let code = if code == -32801 && control.diagnostic {
            -32802
        } else {
            code
        };
        control.reason.store(code, Ordering::Release);
        control.cancel.store(true, Ordering::Release);
        if !control.replied.swap(true, Ordering::AcqRel) && !control.publish {
            protocol::write_message(
                &mut *output.lock().unwrap(),
                &error(
                    control.id.clone(),
                    code,
                    if code == -32801 {
                        "Document changed"
                    } else {
                        "Request cancelled"
                    },
                ),
            )?;
        }
    }
    Ok(())
}
fn response(id: Value, result: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":result})
}
fn error(id: Value, code: i64, message: impl Into<String>) -> Value {
    let mut reply = json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message.into()}});
    if code == -32802 {
        reply["error"]["data"] = json!({"retriggerRequest":true});
    }
    reply
}
struct Job {
    queued: std::time::Instant,
    id: Value,
    method: String,
    params: Value,
    documents: HashMap<String, Document>,
    control: Arc<Control>,
}
#[derive(Default)]
struct EditSequence {
    revision: std::sync::atomic::AtomicU64,
}
impl EditSequence {
    fn changed(&self) {
        self.revision.fetch_add(1, Ordering::Release);
    }
    fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }
}
struct Recalculation {
    documents: HashMap<String, Document>,
    cancel: Arc<AtomicBool>,
    input_revision: u64,
}
enum Work {
    Prepare,
    Wake,
    Request(Box<Job>),
    Recalculate(Recalculation),
}
struct Queue {
    due: Arc<Mutex<std::time::Instant>>,
    sender: Option<Arc<mpsc::SyncSender<Work>>>,
    thread: Option<std::thread::JoinHandle<()>>,
    stopping: Arc<AtomicBool>,
    active_cancellation: Arc<Mutex<Option<Arc<AtomicBool>>>>,
    recalculation: Arc<Mutex<Option<Recalculation>>>,
    inputs: Arc<EditSequence>,
}
#[derive(Clone, Default)]
struct HostControl {
    ready: Arc<AtomicBool>,
    pool: u64,
    units: crate::scheduler::Units,
    model: Arc<Mutex<Option<Arc<ModelBuilder>>>>,
    progress_allowed: Arc<AtomicBool>,
    stopping: Arc<AtomicBool>,
    progress_state: Arc<Mutex<(Option<bool>, Vec<Value>)>>,
    subscription: Arc<Mutex<Option<crate::model_builder::Subscription>>>,
    documents: live::Documents,
    pull: Arc<AtomicBool>,
    refresh: Arc<AtomicBool>,
    context: Arc<String>,
    fatal: Option<Arc<dyn Fn(&str) + Send + Sync>>,
    inputs: Arc<EditSequence>,
    signals: Arc<Mutex<HashMap<String, Option<String>>>>,
}
impl HostControl {
    fn signal(&self, uri: &str, source: Option<&str>) -> Result<(), String> {
        self.signals
            .lock()
            .unwrap()
            .insert(uri.into(), source.map(str::to_owned));
        self.retry_signals()
    }
    fn retry_signals(&self) -> Result<(), String> {
        let mut pending = self.signals.lock().unwrap();
        if pending.is_empty() {
            return Ok(());
        }
        let Some(runtime) = self.model.lock().unwrap().clone() else {
            return Ok(());
        };
        let buffers = pending
            .iter()
            .map(|(uri, source)| json!({"uri":uri,"source":source}))
            .collect::<Vec<_>>();
        runtime
            .host
            .signal_buffers(self.pool, json!({"changed":true,"buffers":buffers}))?;
        pending.clear();
        Ok(())
    }
}
impl Queue {
    fn start<W: Write + Send + 'static>(
        root: PathBuf,
        output: Arc<Mutex<W>>,
        pending: Pending,
        explorer: Arc<RwLock<Option<Explorer>>>,
        restricted: bool,
        interactive: bool,
        host_control: HostControl,
    ) -> Self {
        let HostControl {
            ready,
            pool,
            units,
            model,
            progress_allowed,
            stopping,
            progress_state,
            subscription,
            documents,
            pull,
            refresh,
            context,
            fatal,
            inputs,
            signals: _,
        } = host_control;
        // Bound outstanding work even if a client sends requests faster than Lua.
        let (sender, receiver) = mpsc::sync_channel::<Work>(64);
        let sender = Arc::new(sender);
        let weak_sender = Arc::downgrade(&sender);
        let recalculation = Arc::new(Mutex::new(None::<Recalculation>));
        let background = recalculation.clone();
        let due = Arc::new(Mutex::new(std::time::Instant::now()));
        if !interactive {
            let (latest, documents, deadline, sender, inputs) = (
                recalculation.clone(),
                documents.clone(),
                due.clone(),
                weak_sender.clone(),
                inputs.clone(),
            );
            units.on_priority(Arc::new(move || {
                let mut latest = latest.lock().unwrap();
                if latest.is_none() {
                    // A priority read can wake an idle queue, but must not
                    // shorten the debounce of a pending document change.
                    *deadline.lock().unwrap() = std::time::Instant::now();
                    let input_revision = inputs.revision();
                    *latest = Some(Recalculation {
                        documents: documents.read().unwrap().clone(),
                        cancel: Arc::new(AtomicBool::new(false)),
                        input_revision,
                    });
                }
                drop(latest);
                if let Some(sender) = sender.upgrade() {
                    let _ = sender.try_send(Work::Wake);
                }
            }));
        }
        let deadline = due.clone();
        let active_cancellation = Arc::new(Mutex::new(None::<Arc<AtomicBool>>));
        let active_cancel = active_cancellation.clone();
        let queue_stopping = stopping.clone();
        let queue_inputs = inputs.clone();
        let thread = std::thread::spawn(move || {
            let install_cancellation = |worker: &mut Worker, flag: Arc<AtomicBool>| {
                let mut active = active_cancel.lock().unwrap();
                // Covers priority wakes as well as protocol requests, and the
                // race where shutdown starts just before this wave is installed.
                if stopping.load(Ordering::Acquire) {
                    flag.store(true, Ordering::Release);
                }
                *active = Some(flag.clone());
                worker.set_cancellation(flag);
            };
            let resync = units.clone();
            // This stable thread also spawns the process (Linux PDEATHSIG owner).
            let mut worker = Worker::default();
            worker.managed_reconnection();
            let mut connection_failures = 0;
            if interactive {
                worker.snapshot_reads();
                worker.prioritize_with(units);
            } else {
                worker.track_units(units);
            }
            worker.context_pool(pool);
            if restricted {
                worker.configure_editor_policy();
            }
            loop {
                // Drain protocol work before taking the latest background
                // snapshot. A full queue must never block the LSP reader from
                // receiving edits, cancellation or shutdown.
                let work = match receiver.try_recv() {
                    Ok(work) => work,
                    Err(mpsc::TryRecvError::Disconnected) => break,
                    Err(mpsc::TryRecvError::Empty) => {
                        let mut latest = background.lock().unwrap();
                        // A producer submits its request before replacing this
                        // slot. Recheck under the same lock so its fresh wave
                        // cannot slip in ahead of that request.
                        match receiver.try_recv() {
                            Ok(work) => work,
                            Err(mpsc::TryRecvError::Disconnected) => break,
                            Err(mpsc::TryRecvError::Empty) => {
                                let pending = latest.take();
                                drop(latest);
                                if let Some(pending) = pending {
                                    let due = *deadline.lock().unwrap();
                                    if let Some(delay) =
                                        due.checked_duration_since(std::time::Instant::now())
                                    {
                                        let mut latest = background.lock().unwrap();
                                        if latest.is_none() {
                                            *latest = Some(pending);
                                        }
                                        drop(latest);
                                        match receiver.recv_timeout(delay) {
                                            Ok(work) => work,
                                            Err(mpsc::RecvTimeoutError::Timeout) => Work::Wake,
                                            Err(_) => break,
                                        }
                                    } else {
                                        Work::Recalculate(pending)
                                    }
                                } else {
                                    match receiver.recv_timeout(std::time::Duration::from_secs(1)) {
                                        Ok(work) => work,
                                        Err(mpsc::RecvTimeoutError::Timeout)
                                            if !interactive
                                                && !stopping.load(Ordering::Acquire)
                                                && worker.runtime_missing()
                                                && !documents.read().unwrap().is_empty() =>
                                        {
                                            let input_revision = inputs.revision();
                                            Work::Recalculate(Recalculation {
                                                documents: documents.read().unwrap().clone(),
                                                cancel: Arc::new(AtomicBool::new(false)),
                                                input_revision,
                                            })
                                        }
                                        Err(mpsc::RecvTimeoutError::Timeout) => Work::Wake,
                                        Err(_) => break,
                                    }
                                }
                            }
                        }
                    }
                };
                let work = match work {
                    Work::Wake => continue,
                    Work::Request(ref job) if job.control.cancel.load(Ordering::Acquire) => {
                        continue
                    }
                    Work::Recalculate(ref work)
                        if work.cancel.load(Ordering::Acquire)
                            || work.input_revision != inputs.revision() =>
                    {
                        continue
                    }
                    work => work,
                };
                if stopping.load(Ordering::Acquire) {
                    continue;
                }
                if worker.runtime_missing() {
                    let result = (|| {
                        let mut slot = if interactive {
                            model
                                .try_lock()
                                .map_err(|_| "TypeQL owner is reconnecting".to_string())?
                        } else {
                            model.lock().unwrap()
                        };
                        if slot.as_ref().is_none_or(|runtime| !runtime.is_alive()) {
                            ready.store(false, Ordering::Release);
                            if interactive {
                                return Err("TypeQL owner is reconnecting".into());
                            }
                            let runtime =
                                ModelBuilder::shared(crate::workspace::Workspace::load(&root)?)?;
                            let target = output.clone();
                            let progress_allowed = progress_allowed.clone();
                            let progress_state = progress_state.clone();
                            let ready = ready.clone();
                            let reschedule = resync.clone();
                            let initial_buffers = documents
                                .read()
                                .unwrap()
                                .iter()
                                .map(|(uri, doc)| json!({"uri":uri,"source":doc.text}))
                                .collect::<Vec<_>>();
                            let (documents, pull, refresh, pending, weak_sender) = (
                                documents.clone(),
                                pull.clone(),
                                refresh.clone(),
                                pending.clone(),
                                weak_sender.clone(),
                            );
                            *subscription.lock().unwrap() = Some(runtime.subscribe(Arc::new(move |message| {
                                // Saved-model diagnostics are inputs to each client,
                                // never a report for another client's overlay.
                                if message["method"]=="textDocument/publishDiagnostics" {
                                    if pull.load(Ordering::Acquire) && refresh.load(Ordering::Acquire) {
                                        static NEXT:std::sync::atomic::AtomicU64=std::sync::atomic::AtomicU64::new(1);
                                        let id=format!("typeql-diagnostic-refresh-{}",NEXT.fetch_add(1,Ordering::Relaxed));
                                        let _=protocol::write_message(&mut *target.lock().unwrap(),&json!({"jsonrpc":"2.0","id":id,"method":"workspace/diagnostic/refresh"}));
                                    }
                                    if !pull.load(Ordering::Acquire) {
                                        if let Some(sender)=weak_sender.upgrade() {
                                            for uri in documents.read().unwrap().keys().cloned().collect::<Vec<_>>() {
                                                push_diagnostic(&sender,&pending,&documents,&uri);
                                            }
                                        }
                                    }
                                    return;
                                }
                                if message["method"] == "$/progress" {
                                    match message["params"]["value"]["kind"].as_str(){Some("begin")=>ready.store(false,Ordering::Release),Some("end")=>ready.store(true,Ordering::Release),_=>{}}
                                    if message["params"]["value"]["kind"]=="end" {reschedule.wake();}
                                }
                                if matches!(
                                    message["method"].as_str(),
                                    Some("$/progress" | "window/workDoneProgress/create")
                                ) && !progress_allowed.load(Ordering::Acquire)
                                {
                                    if message["method"]=="$/progress" {
                                        if let Some(text)=message["params"]["value"]["message"].as_str().or(message["params"]["value"]["title"].as_str()) {
                                            let _=protocol::write_message(&mut *target.lock().unwrap(),&json!({"jsonrpc":"2.0","method":"window/logMessage","params":{"type":3,"message":text}}));
                                        }
                                    }
                                    return;
                                }
                                if message["method"] == "$/progress" {
                                    let mut state = progress_state.lock().unwrap();
                                    match state.0 {
                                        None => {
                                            state.1.push(message);
                                            return;
                                        }
                                        Some(false) => return,
                                        Some(true) => {}
                                    }
                                }
                                let _ =
                                    protocol::write_message(&mut *target.lock().unwrap(), &message);
                            })));
                            runtime.host.signal_buffers(pool, json!(initial_buffers))?;
                            *slot = Some(runtime);
                        }
                        worker.attach(slot.as_ref().unwrap().clone());
                        worker.context_pool(pool);
                        Ok::<_, String>(())
                    })();
                    if let Err(error) = result {
                        if !interactive {
                            connection_failures += 1;
                            crate::journal::event(
                                &root,
                                "owner.reconnect_failed",
                                json!({"attempt":connection_failures,"reason":error}),
                            );
                            if connection_failures >= 3 {
                                let reason = format!("Cannot reconnect to TypeQL owner after {connection_failures} attempts: {error}");
                                crate::journal::event(
                                    &root,
                                    "stop",
                                    json!({"component":"lsp adapter","reason":reason}),
                                );
                                if let Some(fatal) = &fatal {
                                    fatal(&reason);
                                }
                                stopping.store(true, Ordering::Release);
                            }
                            eprintln!("typeql-lsp: cannot start engine host: {error}");
                            let _ = protocol::write_message(
                                &mut *output.lock().unwrap(),
                                &json!({"jsonrpc":"2.0","method":"window/logMessage","params":{"type":1,"message":format!("TypeQL engine host failed: {error}")}}),
                            );
                        }
                    } else {
                        connection_failures = 0;
                    }
                }
                let job = match work {
                    Work::Prepare => {
                        install_cancellation(&mut worker, stopping.clone());
                        worker.prepare(&root, explorer.read().unwrap().as_ref());
                        continue;
                    }
                    Work::Request(job) => job,
                    Work::Wake => unreachable!(),
                    Work::Recalculate(Recalculation {
                        documents: snapshot,
                        cancel,
                        input_revision,
                    }) => {
                        install_cancellation(&mut worker, cancel);
                        let target = output.clone();
                        let allowed = progress_allowed.clone();
                        let progress_token = format!("typeql-context-{pool}");
                        worker.progress(Arc::new(move |n,m| {
                            let text=format!("Пересчёт: {n} из {m}");
                            let message=if allowed.load(Ordering::Acquire) {json!({"jsonrpc":"2.0","method":"$/progress","params":{"token":progress_token,"value":{"kind":"report","message":text,"percentage":if m>0 {n*100/m}else{0}}}})}else{json!({"jsonrpc":"2.0","method":"window/logMessage","params":{"type":3,"message":text}})};
                            let _=protocol::write_message(&mut *target.lock().unwrap(),&message);
                        }));
                        let token = format!("typeql-context-{pool}");
                        if progress_allowed.load(Ordering::Acquire) {
                            let _ = protocol::write_message(
                                &mut *output.lock().unwrap(),
                                &json!({"jsonrpc":"2.0","id":token,"method":"window/workDoneProgress/create","params":{"token":token}}),
                            );
                            let _ = protocol::write_message(
                                &mut *output.lock().unwrap(),
                                &json!({"jsonrpc":"2.0","method":"$/progress","params":{"token":token,"value":{"kind":"begin","title":"Пересчёт контекста"}}}),
                            );
                        }
                        let result = if input_revision != inputs.revision() {
                            Err(REQUEST_CANCELLED.into())
                        } else {
                            worker.recalculate(&root, &snapshot)
                        };
                        if progress_allowed.load(Ordering::Acquire) {
                            let _ = protocol::write_message(
                                &mut *output.lock().unwrap(),
                                &json!({"jsonrpc":"2.0","method":"$/progress","params":{"token":token,"value":{"kind":"end","message":result.as_ref().err()}}}),
                            );
                        }
                        if let Err(error) = result {
                            // The builder's completion subscription wakes this
                            // context again; preparation is not a signal error.
                            if error != REQUEST_CANCELLED
                                && error != "owner-reconnecting"
                                && input_revision == inputs.revision()
                            {
                                eprintln!("typeql: client recalculation: {error}");
                                for uri in snapshot.keys() {
                                    let _ = publish_signal_error(&output, uri, &error);
                                }
                            }
                        }
                        if !pull.load(Ordering::Acquire) {
                            if let Some(sender) = weak_sender.upgrade() {
                                for uri in snapshot.keys() {
                                    push_diagnostic(&sender, &pending, &documents, uri);
                                }
                            }
                        }
                        continue;
                    }
                };
                let request_started = job.queued;
                install_cancellation(&mut worker, job.control.cancel.clone());
                let result = if job.control.cancel.load(Ordering::Acquire) {
                    Err(REQUEST_CANCELLED.into())
                } else if interactive && worker.runtime_missing() {
                    requests::preparing_request(
                        &job.documents,
                        job.method.rsplit('/').next().unwrap(),
                        &job.params,
                    )
                } else {
                    let explorer = explorer.read().unwrap().clone();
                    if job.control.diagnostic {
                        (|| {
                            let runtime =
                                model.lock().unwrap().clone().ok_or("Engine unavailable")?;
                            let before =
                                runtime.input_version_cancellable(Some(&job.control.cancel))?;
                            use sha2::{Digest, Sha256};
                            let texts: std::collections::BTreeMap<_, _> = job
                                .documents
                                .iter()
                                .map(|(uri, doc)| (uri, &doc.text))
                                .collect();
                            let items = requests::evaluate_diagnostic(
                                &mut worker,
                                &root,
                                &job.documents,
                                &job.params,
                            )?;
                            let key = serde_json::to_vec(&json!([
                                *context,
                                before,
                                texts,
                                job.params["textDocument"]["uri"],
                                items
                            ]))
                            .map_err(|e| e.to_string())?;
                            let result_id = format!("{:x}", Sha256::digest(key));
                            let report = if job.params["previousResultId"] == result_id {
                                json!({"kind":"unchanged","resultId":result_id})
                            } else {
                                json!({"kind":"full","resultId":result_id,"items":items})
                            };
                            if before
                                != runtime.input_version_cancellable(Some(&job.control.cancel))?
                            {
                                return Err("diagnostic-inputs-changed".into());
                            }
                            Ok(report)
                        })()
                    } else if job.method == "typeql/explorer" {
                        let mut packet = job.params.clone();
                        if packet.get("buffers").is_none() {
                            packet["buffers"] = json!(job
                                .documents
                                .iter()
                                .map(|(uri, d)| json!({"uri":uri,"source":d.text}))
                                .collect::<Vec<_>>());
                        }
                        requests::evaluate_explorer(&mut worker, &root, packet, explorer.as_ref())
                    } else {
                        let operation = job.method.rsplit('/').next().unwrap();
                        requests::evaluate_request(
                            &mut worker,
                            &root,
                            &job.documents,
                            operation,
                            &job.params,
                            explorer.as_ref(),
                        )
                    }
                };
                crate::journal::event(
                    &root,
                    "request",
                    json!({"method":job.method,"elapsed_ms":request_started.elapsed().as_millis(),"success":result.is_ok(),"freshness":result.as_ref().ok().and_then(|v|v.get("data")).and_then(|v|v.get("freshness"))}),
                );
                // Serialize completion with cancellation and ID reuse. A cancelled
                // request always receives the LSP cancellation error, even if its
                // evaluation happened to finish at the same time.
                let mut active = pending.lock().unwrap();
                if !job.control.replied.swap(true, Ordering::AcqRel) {
                    let reason = job.control.reason.load(Ordering::Acquire);
                    let message = if job.control.publish {
                        let current = documents.read().unwrap();
                        if current.len() != job.documents.len()
                            || job.documents.iter().any(|(uri, doc)| {
                                current.get(uri).is_none_or(|now| {
                                    now.text != doc.text || now.version != doc.version
                                })
                            })
                        {
                            active.remove(&job.id.to_string());
                            continue;
                        }
                        match &result {
                            Ok(report) => {
                                json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{"uri":job.params["textDocument"]["uri"],"version":job.params["version"],"diagnostics":report["items"]}})
                            }
                            Err(_) => {
                                active.remove(&job.id.to_string());
                                continue;
                            }
                        }
                    } else if reason != 0 {
                        error(job.id.clone(), reason, "Request cancelled")
                    } else {
                        match result {
                            Ok(value) => response(job.id.clone(), value),
                            Err(failure) if failure == "diagnostic-inputs-changed" => {
                                error(job.id.clone(), -32802, failure)
                            }
                            Err(failure) if failure == crate::worker::INPUTS_CHANGED => {
                                error(job.id.clone(), -32802, failure)
                            }
                            Err(failure) if job.control.diagnostic => {
                                error(job.id.clone(), -32603, failure)
                            }
                            Err(failure) if job.method == "typeql/explorer" => {
                                error(job.id.clone(), -32603, failure)
                            }
                            Err(failure) => error(job.id.clone(), -32603, failure),
                        }
                    };
                    if protocol::write_message(&mut *output.lock().unwrap(), &message).is_err() {
                        break;
                    }
                }
                let key = job.id.to_string();
                if active
                    .get(&key)
                    .is_some_and(|c| Arc::ptr_eq(c, &job.control))
                {
                    active.remove(&key);
                }
            }
        });
        Self {
            due,
            sender: Some(sender),
            thread: Some(thread),
            stopping: queue_stopping,
            active_cancellation,
            recalculation,
            inputs: queue_inputs,
        }
    }
    fn prepare(&self) {
        let _ = self.sender.as_ref().unwrap().try_send(Work::Prepare);
    }
    fn recalculate(
        &self,
        documents: &live::Documents,
        cancel: Arc<AtomicBool>,
    ) -> Result<(), String> {
        // Publish the pending snapshot and its deadline under the same lock
        // used by priority wakes, so a read cannot race away the debounce.
        let mut pending = self.recalculation.lock().unwrap();
        *self.due.lock().unwrap() =
            std::time::Instant::now() + std::time::Duration::from_millis(300);
        let first = pending
            .replace(Recalculation {
                input_revision: self.inputs.revision(),
                documents: documents.read().unwrap().clone(),
                cancel,
            })
            .is_none();
        drop(pending);
        if first {
            match self.sender.as_ref().unwrap().try_send(Work::Wake) {
                Ok(()) | Err(mpsc::TrySendError::Full(_)) => {}
                Err(mpsc::TrySendError::Disconnected(_)) => return Err("LSP queue closed".into()),
            }
        }
        Ok(())
    }
    fn submit(&self, job: Job) -> Result<(), Value> {
        self.sender
            .as_ref()
            .unwrap()
            .try_send(Work::Request(Box::new(job)))
            .map_err(|e| match e {
                mpsc::TrySendError::Full(Work::Request(job))
                | mpsc::TrySendError::Disconnected(Work::Request(job)) => job.id,
                _ => unreachable!(),
            })
    }
}
fn push_diagnostic(
    sender: &mpsc::SyncSender<Work>,
    pending: &Pending,
    documents: &live::Documents,
    uri: &str,
) {
    let snapshot = documents.read().unwrap().clone();
    let Some(document) = snapshot.get(uri) else {
        return;
    };
    let params = json!({"textDocument":{"uri":uri},"version":document.version});
    let id = json!(format!("typeql-diagnostics:{}", uuid::Uuid::new_v4()));
    let control = Arc::new(Control {
        uri: Some(uri.to_owned()),
        id: id.clone(),
        cancel: Arc::new(AtomicBool::new(false)),
        reason: AtomicI64::new(0),
        replied: AtomicBool::new(false),
        diagnostic: true,
        publish: true,
    });
    let mut active = pending.lock().unwrap();
    active.insert(id.to_string(), control.clone());
    if sender
        .try_send(Work::Request(Box::new(Job {
            queued: std::time::Instant::now(),
            id: id.clone(),
            method: "textDocument/diagnostic".into(),
            params,
            documents: snapshot,
            control,
        })))
        .is_err()
    {
        active.remove(&id.to_string());
    }
}
impl Drop for Queue {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Release);
        if let Some(cancel) = self.active_cancellation.lock().unwrap().as_ref() {
            cancel.store(true, Ordering::Release);
        }
        self.sender.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
struct CancelAll(Pending, Arc<AtomicBool>, Arc<Mutex<Arc<AtomicBool>>>);
impl Drop for CancelAll {
    fn drop(&mut self) {
        self.1.store(true, Ordering::Release);
        self.2.lock().unwrap().store(true, Ordering::Release);
        for cancel in self.0.lock().unwrap().values() {
            cancel.cancel.store(true, Ordering::Release);
        }
    }
}
fn configured_explorer(root: &Path) -> Option<Explorer> {
    let url = std::env::var("TYPEQL_EXPLORER_URL")
        .ok()
        .filter(|url| !url.is_empty())?;
    Some(Explorer {
        url,
        access_token: std::env::var("TYPEQL_EXPLORER_TOKEN").ok(),
        directory: std::env::var("TYPEQL_PREVIEW_DIR")
            .unwrap_or_else(|_| root.join(".typeql/previews").to_string_lossy().into_owned()),
    })
}
fn start_explorer(root: &Path) -> Option<Explorer> {
    if let Some(explorer) = configured_explorer(root) {
        return Some(explorer);
    }
    if std::env::var("TYPEQL_EXPLORER_AUTOSTART")
        .or_else(|_| std::env::var("TYPEQL_PREVIEW_AUTOSTART"))
        .as_deref()
        == Ok("0")
    {
        return None;
    }
    match crate::web::start(root) {
        Ok(value) => {
            eprintln!("typeql-lsp: Explorer ready at {}", value.url);
            Some(value)
        }
        Err(failure) => {
            eprintln!("typeql-lsp: Explorer unavailable: {failure}");
            None
        }
    }
}

pub fn serve<W: Write + Send + 'static>(
    root: PathBuf,
    input: &mut impl BufRead,
    output: W,
) -> Result<i32, String> {
    serve_with_failure_handler(root, input, output, None)
}

pub fn serve_with_failure_handler<W: Write + Send + 'static>(
    root: PathBuf,
    input: &mut impl BufRead,
    output: W,
    fatal: Option<Arc<dyn Fn(&str) + Send + Sync>>,
) -> Result<i32, String> {
    let mut journal = crate::journal::Lifetime::start(&root, "lsp adapter");
    journal.reason("adapter transport failure or unwind");
    let output = Arc::new(Mutex::new(output));
    let pending: Pending = Default::default();
    let explorer = Arc::new(RwLock::new(configured_explorer(&root)));
    let documents: live::Documents = Default::default();
    let model: Arc<Mutex<Option<Arc<ModelBuilder>>>> = Default::default();
    let progress_allowed = Arc::new(AtomicBool::new(false));
    let stopping = Arc::new(AtomicBool::new(false));
    let progress_state: Arc<Mutex<(Option<bool>, Vec<Value>)>> = Default::default();
    let pull = Arc::new(AtomicBool::new(false));
    let refresh = Arc::new(AtomicBool::new(false));
    let recalculation = Arc::new(Mutex::new(Arc::new(AtomicBool::new(false))));
    let host_control = HostControl {
        ready: Default::default(),
        pool: Worker::new_pool(),
        units: Default::default(),
        model: model.clone(),
        progress_allowed: progress_allowed.clone(),
        stopping: stopping.clone(),
        progress_state: progress_state.clone(),
        subscription: Default::default(),
        documents: documents.clone(),
        pull: pull.clone(),
        refresh: refresh.clone(),
        context: Arc::new(uuid::Uuid::new_v4().to_string()),
        fatal,
        inputs: Default::default(),
        signals: Default::default(),
    };
    let bridge = if std::env::var("TYPEQL_EDITOR_BRIDGE").as_deref() != Ok("0") {
        Some(live::serve(&root, documents.clone())?)
    } else {
        None
    };
    let editor_queue = Queue::start(
        root.clone(),
        output.clone(),
        pending.clone(),
        explorer.clone(),
        true,
        false,
        host_control.clone(),
    );
    let interactive_queue = Queue::start(
        root.clone(),
        output.clone(),
        pending.clone(),
        explorer.clone(),
        true,
        true,
        host_control.clone(),
    );
    // Drop before queues on every exit path, including malformed input/EOF.
    let _cancellation = CancelAll(pending.clone(), stopping.clone(), recalculation.clone());
    let mut shutdown = false;
    let mut explorer_started = false;
    while let Some(message) = protocol::read_message(input)? {
        if message.get("method").is_none() {
            if message["id"] == "typeql-model-progress" {
                let mut state = progress_state.lock().unwrap();
                state.0 = Some(message.get("error").is_none());
                for progress in state.1.drain(..) {
                    if message.get("error").is_none() {
                        protocol::write_message(&mut *output.lock().unwrap(), &progress)?;
                    }
                }
            }
            continue;
        }
        let method = message["method"].as_str().unwrap_or("");
        let id = message.get("id").cloned();
        let mut params = message.get("params").cloned().unwrap_or_else(|| json!({}));
        if params.is_null() {
            params = json!({});
        }
        if !params.is_object() {
            if let Some(id) = id {
                protocol::write_message(
                    &mut *output.lock().unwrap(),
                    &error(id, -32602, "Expected object parameters"),
                )?;
            }
            continue;
        }
        if params["editorProvider"].is_null() {
            if let Some(bridge) = &bridge {
                params["editorProvider"] = json!(bridge.endpoint);
            }
        }
        let mut reply = None;
        match method {
            "initialize" => {
                pull.store(
                    params
                        .pointer("/capabilities/textDocument/diagnostic")
                        .is_some(),
                    Ordering::Release,
                );
                refresh.store(
                    params.pointer("/capabilities/workspace/diagnostics/refreshSupport")
                        == Some(&Value::Bool(true)),
                    Ordering::Release,
                );
                progress_allowed.store(
                    params.pointer("/capabilities/window/workDoneProgress")
                        == Some(&Value::Bool(true)),
                    Ordering::Release,
                );
                if let Some(id) = id {
                    reply = Some(response(
                        id,
                        json!({
                            "capabilities":{"completionProvider":{"triggerCharacters":[".",":"]},"hoverProvider":true,"definitionProvider":true,"documentSymbolProvider":true,"semanticTokensProvider":{"legend":{"tokenTypes":["namespace","type","function","variable","parameter","property","keyword","string","number","comment","operator"],"tokenModifiers":[]},"full":true},"textDocumentSync":{"openClose":true,"change":1,"save":true},"diagnosticProvider":{"identifier":"typeql","interFileDependencies":true,"workspaceDiagnostics":false},"workspace":{"fileOperations":{"didCreate":{"filters":[{"pattern":{"glob":"**/*.lua"}}]},"didDelete":{"filters":[{"pattern":{"glob":"**/*.lua"}}]},"didRename":{"filters":[{"pattern":{"glob":"**/*.lua"}}]}}}},
                            "serverInfo":{"name":"typeql-lsp","version":env!("CARGO_PKG_VERSION")}
                        }),
                    ));
                }
            }
            "initialized" if !shutdown && !explorer_started => {
                explorer_started = true;
                editor_queue.prepare();
                let root = root.clone();
                let target = explorer.clone();
                std::thread::spawn(move || {
                    *target.write().unwrap() = start_explorer(&root);
                });
            }
            "$/cancelRequest" => {
                if let Some(id) = params.get("id") {
                    cancel_requests(&pending, &output, |c| c.id == *id, -32800)?;
                }
            }
            "textDocument/documentSymbol" | "textDocument/semanticTokens/full" => {
                if let Some(id) = id {
                    let uri = params
                        .pointer("/textDocument/uri")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let docs = documents.read().unwrap();
                    let result = docs
                        .get(uri)
                        .ok_or("Document is not open".to_owned())
                        .and_then(|doc| {
                            if method == "textDocument/documentSymbol" {
                                syntax::document_symbols(&doc.text)
                            } else {
                                syntax::semantic_tokens(&doc.text)
                            }
                        });
                    reply = Some(match result {
                        Ok(value) => response(id, value),
                        Err(failure) => error(id, -32602, failure),
                    });
                }
            }
            "shutdown" => {
                shutdown = true;
                stopping.store(true, Ordering::Release);
                for flag in pending.lock().unwrap().values() {
                    flag.cancel.store(true, Ordering::Release);
                }
                if let Some(id) = id {
                    reply = Some(response(id, Value::Null));
                }
            }
            "exit" => {
                journal.reason(if shutdown {
                    "LSP shutdown and exit"
                } else {
                    "LSP exit without shutdown"
                });
                return Ok(if shutdown { 0 } else { 1 });
            }
            _ if shutdown => {
                if let Some(id) = id {
                    reply = Some(error(id, -32600, "Server is shutting down"));
                }
            }
            "textDocument/didOpen" => {
                if let (Some(uri), Some(text)) = (
                    params.pointer("/textDocument/uri").and_then(Value::as_str),
                    params.pointer("/textDocument/text").and_then(Value::as_str),
                ) {
                    cancel_requests(
                        &pending,
                        &output,
                        |c| c.diagnostic || c.uri.as_deref() == Some(uri),
                        -32801,
                    )?;
                    if let Ok(path) = crate::platform::uri_path(uri) {
                        host_control.units.changed_source(&path, Some(text));
                    }
                    *recalculation.lock().unwrap() = Arc::new(AtomicBool::new(false));
                    let probe_offsets = syntax::probe_offsets(text).unwrap_or_default();
                    let mut changed_documents = documents.write().unwrap();
                    changed_documents.insert(
                        uri.into(),
                        Document {
                            text: text.into(),
                            version: params
                                .pointer("/textDocument/version")
                                .and_then(Value::as_i64),
                            probe_offsets,
                        },
                    );
                    host_control.inputs.changed();
                    drop(changed_documents);
                    if let Err(reason) = host_control.signal(uri, Some(text)) {
                        publish_signal_error(&output, uri, &reason)?;
                    }
                    editor_queue.recalculate(&documents, recalculation.lock().unwrap().clone())?;
                    if !pull.load(Ordering::Acquire) {
                        push_diagnostic(
                            editor_queue.sender.as_ref().unwrap(),
                            &pending,
                            &documents,
                            uri,
                        );
                    }
                }
            }
            "textDocument/didChange" => {
                if let (Some(uri), Some(text)) = (
                    params.pointer("/textDocument/uri").and_then(Value::as_str),
                    params["contentChanges"]
                        .as_array()
                        .and_then(|changes| changes.last())
                        .and_then(|change| change["text"].as_str()),
                ) {
                    let version = params
                        .pointer("/textDocument/version")
                        .and_then(Value::as_i64);
                    if documents.read().unwrap().get(uri).is_none_or(|document|matches!((document.version,version),(Some(old),Some(new)) if new<=old)) {continue;}
                    cancel_requests(
                        &pending,
                        &output,
                        |c| c.diagnostic || c.uri.as_deref() == Some(uri),
                        -32801,
                    )?;
                    let previous = documents
                        .read()
                        .unwrap()
                        .get(uri)
                        .map(|doc| doc.text.clone());
                    let semantic = previous
                        .as_deref()
                        .is_none_or(|source| !typeql_protocol::lua::equivalent(source, text));
                    let probe_offsets = syntax::probe_offsets(text).unwrap_or_default();
                    if semantic {
                        if let Ok(path) = crate::platform::uri_path(uri) {
                            host_control.units.changed_source(&path, Some(text));
                        }
                    }
                    *recalculation.lock().unwrap() = Arc::new(AtomicBool::new(false));
                    let mut changed_documents = documents.write().unwrap();
                    if let Some(doc) = changed_documents.get_mut(uri) {
                        doc.text = text.into();
                        doc.version = version;
                        doc.probe_offsets = probe_offsets;
                        if semantic {
                            host_control.inputs.changed();
                        }
                    }
                    drop(changed_documents);
                    if semantic {
                        if let Err(reason) = host_control.signal(uri, Some(text)) {
                            publish_signal_error(&output, uri, &reason)?;
                        }
                        editor_queue
                            .recalculate(&documents, recalculation.lock().unwrap().clone())?;
                    }
                    if !pull.load(Ordering::Acquire) {
                        push_diagnostic(
                            editor_queue.sender.as_ref().unwrap(),
                            &pending,
                            &documents,
                            uri,
                        );
                    }
                }
            }
            "textDocument/didClose" => {
                if let Some(uri) = params.pointer("/textDocument/uri").and_then(Value::as_str) {
                    cancel_requests(
                        &pending,
                        &output,
                        |c| c.diagnostic || c.uri.as_deref() == Some(uri),
                        -32801,
                    )?;
                    if let Ok(path) = crate::platform::uri_path(uri) {
                        host_control.units.changed(&path);
                    }
                    *recalculation.lock().unwrap() = Arc::new(AtomicBool::new(false));
                    let mut changed_documents = documents.write().unwrap();
                    changed_documents.remove(uri);
                    if let Err(reason) = host_control.signal(uri, None) {
                        publish_signal_error(&output, uri, &reason)?;
                    }
                    host_control.inputs.changed();
                    drop(changed_documents);
                    editor_queue.recalculate(&documents, recalculation.lock().unwrap().clone())?;
                    if !pull.load(Ordering::Acquire) {
                        protocol::write_message(
                            &mut *output.lock().unwrap(),
                            &json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{"uri":uri,"diagnostics":[]}}),
                        )?;
                    }
                }
            }
            "textDocument/didSave" => {
                if let Some(path) = params
                    .pointer("/textDocument/uri")
                    .and_then(Value::as_str)
                    .and_then(|uri| crate::platform::uri_path(uri).ok())
                {
                    if let Some(runtime) = model.lock().unwrap().clone() {
                        runtime.did_save(&path);
                    }
                }
            }
            "workspace/didCreateFiles"
            | "workspace/didDeleteFiles"
            | "workspace/didRenameFiles"
            | "workspace/didChangeWatchedFiles" => {
                if let Some(runtime) = model.lock().unwrap().clone() {
                    runtime.did_save(&root);
                }
            }
            "typeql/explorer"
            | "textDocument/diagnostic"
            | "textDocument/hover"
            | "textDocument/completion"
            | "textDocument/definition" => {
                if let Err(reason) = host_control.retry_signals() {
                    if let Some(uri) = params.pointer("/textDocument/uri").and_then(Value::as_str) {
                        publish_signal_error(&output, uri, &reason)?;
                    }
                }
                if method == "textDocument/definition"
                    && !host_control.ready.load(Ordering::Acquire)
                {
                    if let (Some(id), Some(uri), Ok(position)) = (
                        id.clone(),
                        params.pointer("/textDocument/uri").and_then(Value::as_str),
                        serde_json::from_value::<syntax::Position>(params["position"].clone()),
                    ) {
                        if let Some(doc) = documents.read().unwrap().get(uri) {
                            let range = match syntax::lexical_definition(&doc.text, position) {
                                Ok(range) => range,
                                Err(message) => {
                                    protocol::write_message(
                                        &mut *output.lock().unwrap(),
                                        &error(id, -32602, message),
                                    )?;
                                    continue;
                                }
                            };
                            if let Some(range) = range {
                                protocol::write_message(
                                    &mut *output.lock().unwrap(),
                                    &response(
                                        id,
                                        json!({"uri":uri,"range":range,"data":{"freshness":{"state":"preparing","source":"syntax"}}}),
                                    ),
                                )?;
                                continue;
                            }
                        }
                    }
                }
                if let Some(id) = id {
                    // Interactive work preempts a background wave, retaining
                    // its stale set in the engine. Resume after the request.

                    let key = id.to_string();
                    let mut active = pending.lock().unwrap();
                    if active.contains_key(&key) {
                        reply = Some(error(id, -32600, "Duplicate outstanding request id"));
                    } else {
                        let cancel = Arc::new(AtomicBool::new(false));
                        let snapshot = documents.read().unwrap().clone();
                        let control = Arc::new(Control {
                            uri: params
                                .pointer("/textDocument/uri")
                                .and_then(Value::as_str)
                                .map(str::to_owned),
                            id: id.clone(),
                            cancel,
                            reason: AtomicI64::new(0),
                            replied: AtomicBool::new(false),
                            diagnostic: method == "textDocument/diagnostic",
                            publish: false,
                        });
                        active.insert(key.clone(), control.clone());
                        let queue = if matches!(
                            method,
                            "textDocument/hover"
                                | "textDocument/completion"
                                | "textDocument/definition"
                        ) {
                            &interactive_queue
                        } else {
                            &editor_queue
                        };
                        if let Err(id) = queue.submit(Job {
                            queued: std::time::Instant::now(),
                            id,
                            method: method.into(),
                            params,
                            documents: snapshot,
                            control,
                        }) {
                            active.remove(&key);
                            reply = Some(error(id, -32000, "Too many pending requests"));
                        }
                        drop(active);
                        if !matches!(
                            method,
                            "textDocument/hover"
                                | "textDocument/completion"
                                | "textDocument/definition"
                        ) && !pull.load(Ordering::Acquire)
                        {
                            let uris: Vec<_> = documents.read().unwrap().keys().cloned().collect();
                            for uri in uris {
                                push_diagnostic(
                                    editor_queue.sender.as_ref().unwrap(),
                                    &pending,
                                    &documents,
                                    &uri,
                                );
                            }
                        }
                    }
                }
            }
            _ => {
                if let Some(id) = id {
                    reply = Some(error(id, -32601, format!("method not found: {method}")));
                }
            }
        }
        if let Some(reply) = reply {
            protocol::write_message(&mut *output.lock().unwrap(), &reply)?;
        }
    }
    journal.reason(if shutdown {
        "stdin EOF after shutdown"
    } else {
        "stdin EOF"
    });
    Ok(if shutdown { 0 } else { 1 })
}

fn publish_signal_error<W: Write>(
    output: &Arc<Mutex<W>>,
    uri: &str,
    reason: &str,
) -> Result<(), String> {
    protocol::write_message(
        &mut *output.lock().unwrap(),
        &json!({"jsonrpc":"2.0","method":"textDocument/publishDiagnostics","params":{"uri":uri,"diagnostics":[{"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"severity":1,"source":"TypeQL","message":format!("Input invalidation failed: {reason}; will retry on the next request")}]}}),
    )
}
