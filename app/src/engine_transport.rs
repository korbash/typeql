//! Private engine channel, owned entirely by the Rust worker.
use serde_json::Value;
use std::{fs::File, io::BufReader, time::Instant};
use typeql_core::CoreError;
use typeql_protocol::{
    engine::{Call, Codec, Reply, VERSION},
    protocol,
};
#[derive(Clone, Default, serde::Serialize)]
pub struct Totals {
    synchronous_exchanges: u64,
    construction_barriers: u64,
    construction_methods: std::collections::BTreeMap<String, u64>,
    notifications: u64,
    set_memo_hits: u64,
    semantic_memo_hits: u64,
    calls: u64,
    sent_bytes: u64,
    received_bytes: u64,
    host_ns: u64,
    exchange_ns: u64,
    methods: std::collections::BTreeMap<String, (u64, u64)>,
}
impl Totals {
    pub fn since(&self, before: &Self) -> Self {
        let mut delta = self.clone();
        macro_rules! subtract {
            ($($field:ident),*) => { $(delta.$field = self.$field.saturating_sub(before.$field);)* };
        }
        subtract!(
            synchronous_exchanges,
            construction_barriers,
            notifications,
            set_memo_hits,
            semantic_memo_hits,
            calls,
            sent_bytes,
            received_bytes,
            host_ns,
            exchange_ns
        );
        delta.methods.retain(|name, counts| {
            let old = before.methods.get(name).copied().unwrap_or_default();
            counts.0 = counts.0.saturating_sub(old.0);
            counts.1 = counts.1.saturating_sub(old.1);
            counts.0 != 0 || counts.1 != 0
        });
        delta.construction_methods.retain(|name, count| {
            *count = count.saturating_sub(
                before
                    .construction_methods
                    .get(name)
                    .copied()
                    .unwrap_or_default(),
            );
            *count != 0
        });
        delta
    }
}
struct Counted {
    file: File,
    bytes: u64,
}
impl std::io::Read for Counted {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let n = std::io::Read::read(&mut self.file, buffer)?;
        self.bytes += n as u64;
        Ok(n)
    }
}
pub struct Transport {
    set_memo: std::collections::HashMap<Vec<u8>, Value>,
    semantic_memo: std::collections::HashMap<Vec<u8>, Value>,
    memo_bytes: usize,
    semantic_epoch: u64,
    pub project_store: u16,
    inventory_epoch: u64,
    pub binding_generation: u64,
    node_sequence: u64,
    input: BufReader<Counted>,
    output: File,
    session: u64,
    engine: u64,
    codec: Codec,
    pub totals: Totals,
    pending: Vec<Value>,
    pending_bytes: usize,
    notifications: Vec<Value>,
    notification_bytes: usize,
    queued_replies: std::collections::VecDeque<Vec<String>>,
}
impl Transport {
    /// A transport-local node address, never a semantic identity or a memo key.
    pub fn node_reference(&mut self) -> String {
        self.node_sequence += 1;
        format!("@typeql:{}:{}", self.session, self.node_sequence)
    }
    pub fn bind(&mut self, engine: u64) {
        self.binding_generation += 1;
        self.clear_memo();
        self.engine = engine;
        self.project_created();
    }
    pub fn inventory(&self) -> (u64, u16) {
        (self.inventory_epoch, self.project_store)
    }
    pub fn engine(&self) -> u64 {
        self.engine
    }
    pub fn project_created(&mut self) {
        self.inventory_epoch += 1;
        self.project_store = u16::MAX;
        self.clear_memo();
    }
    fn clear_memo(&mut self) {
        self.set_memo.clear();
        self.semantic_memo.clear();
        self.memo_bytes = 0;
    }
    pub fn request(&mut self, call: Value, construction: bool) -> Result<Value, CoreError> {
        // Count queries before memo lookup: a transport cache must not hide a
        // semantic read in a model. Ordinary metadata/control traffic remains
        // visible in the existing exchange and per-method counters.
        if construction && construction_query(&call) {
            self.totals.construction_barriers += 1;
            let method = format!(
                "{}:{}",
                call["operation"].as_str().unwrap_or(""),
                call["method"].as_str().unwrap_or("")
            );
            *self.totals.construction_methods.entry(method).or_default() += 1;
        }
        self.flush_notifications()?;
        if cacheable_set_query(&call) && std::env::var("TYPEQL_ENGINE_MEMO").as_deref() != Ok("0") {
            return self.immutable_set_query(call);
        }
        if call["operation"] == "expressions"
            && call["method"] == "semantic_id"
            && call["graph"]["arena"] == true
            && std::env::var("TYPEQL_ENGINE_MEMO").as_deref() != Ok("0")
        {
            return self.semantic_ids(call);
        }
        // An allocated ID is needed immediately by dependent publications.
        if std::env::var("TYPEQL_ENGINE_BATCH").as_deref() != Ok("0")
            && call["operation"] == "storage"
            && call["return_id"] != true
            && matches!(
                call["method"].as_str(),
                Some("definition_put" | "lexical_put")
            )
        {
            self.defer(call)
        } else {
            self.exchange(call)
        }
    }
    fn immutable_set_query(&mut self, mut call: Value) -> Result<Value, CoreError> {
        self.flush()?;
        // The known inventory is a set. Include it in the key so replay never
        // omits nodes required by a different caller or expands a wire reply.
        let known = call["known"].as_array_mut().unwrap();
        known.sort_unstable_by(|a, b| a.as_str().cmp(&b.as_str()));
        known.dedup();
        let key = serde_json::to_vec(&call).map_err(|e| e.to_string())?;
        let response = if let Some(value) = self.set_memo.get(&key) {
            self.totals.set_memo_hits += 1;
            value.clone()
        } else {
            let value = self.exchange(call)?;
            let bytes = key.len().saturating_add(wire_bound(&value));
            if self.memo_bytes.saturating_add(bytes) > 32 * 1024 * 1024 {
                self.clear_memo();
            }
            if bytes <= 32 * 1024 * 1024 {
                self.memo_bytes += bytes;
                self.set_memo.insert(key, value.clone());
            }
            value
        };
        Ok(response)
    }
    fn semantic_ids(&mut self, mut call: Value) -> Result<Value, CoreError> {
        self.flush()?;
        let Some(roots) = call["graph"]["expression_roots"].as_array().cloned() else {
            return self.exchange(call);
        };
        let mut graph = call["graph"].clone();
        graph.as_object_mut().unwrap().remove("expression_roots");
        let mut metadata = call.clone();
        let object = metadata.as_object_mut().unwrap();
        object.remove("graph");
        object.remove("operation");
        object.remove("method");
        let entries = if let Some(entries) = call["entries"].as_array() {
            if entries.len() != roots.len() {
                return self.exchange(call);
            }
            entries.clone()
        } else {
            vec![metadata; roots.len()]
        };
        let mut values = vec![Value::Null; roots.len()];
        let mut missing = Vec::new();
        let mut keys = Vec::new();
        for (index, (root, entry)) in roots.iter().zip(&entries).enumerate() {
            let key = serde_json::to_vec(&serde_json::json!([&graph, root, entry]))
                .map_err(|e| e.to_string())?;
            if let Some(value) = self.semantic_memo.get(&key) {
                values[index] = value.clone();
                self.totals.semantic_memo_hits += 1;
            } else {
                missing.push(index);
                keys.push(key);
            }
        }
        if !missing.is_empty() {
            call["graph"]["expression_roots"] =
                Value::Array(missing.iter().map(|i| roots[*i].clone()).collect());
            call["entries"] = Value::Array(missing.iter().map(|i| entries[*i].clone()).collect());
            let response = self.exchange(call)?;
            let results = response["values"]
                .as_array()
                .filter(|v| v.len() == missing.len())
                .ok_or("invalid semantic-ID results")?;
            for ((index, key), value) in missing.into_iter().zip(keys).zip(results) {
                values[index] = value.clone();
                let bytes = key.len() + value.as_str().map_or(32, str::len);
                if self.memo_bytes.saturating_add(bytes) > 32 * 1024 * 1024 {
                    self.clear_memo();
                }
                self.memo_bytes = self.memo_bytes.saturating_add(bytes);
                self.semantic_memo.insert(key, value.clone());
            }
        }
        Ok(serde_json::json!({"values":values}))
    }
    pub fn open() -> Result<Self, CoreError> {
        #[cfg(unix)]
        let file = {
            use std::os::fd::FromRawFd;
            let fd = std::env::var("TYPEQL_ENGINE_FD")
                .map_err(|e| e.to_string())?
                .parse::<i32>()
                .map_err(|e| e.to_string())?;
            if fd < 0 {
                return Err("invalid engine descriptor".into());
            }
            let inherited = unsafe { File::from_raw_fd(fd) };
            // Rust's duplicate has CLOEXEC. Project subprocesses must not
            // retain the channel after the worker itself has disappeared.
            inherited.try_clone().map_err(|e| e.to_string())?
        };
        #[cfg(windows)]
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(std::env::var("TYPEQL_ENGINE_PIPE").map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        let output = file.try_clone().map_err(|e| e.to_string())?;
        let session = std::env::var("TYPEQL_ENGINE_SESSION")
            .map_err(|e| e.to_string())?
            .parse()
            .map_err(|e: std::num::ParseIntError| e.to_string())?;
        let engine = std::env::var("TYPEQL_ENGINE_ID")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let mut transport = Self {
            set_memo: Default::default(),
            semantic_memo: Default::default(),
            memo_bytes: 0,
            semantic_epoch: 0,
            project_store: 0,
            inventory_epoch: 0,
            binding_generation: 0,
            node_sequence: 0,
            input: BufReader::new(Counted { file, bytes: 0 }),
            output,
            session,
            engine,
            codec: Codec::Json,
            totals: Totals::default(),
            pending: Vec::new(),
            pending_bytes: 0,
            notifications: Vec::new(),
            notification_bytes: 0,
            queued_replies: Default::default(),
        };
        let handshake=transport.exchange(
            serde_json::json!({"operation":"transport","method":"handshake","version":VERSION,"engine_hash":typeql_core::ENGINE_HASH,"encoding":if std::env::var("TYPEQL_ENGINE_ENCODING").as_deref()==Ok("json"){"json"}else{"msgpack"}}),
        )?;
        if handshake["encoding"] == "msgpack" {
            transport.codec = Codec::MessagePack;
        }
        Ok(transport)
    }
    pub fn notify(&mut self, call: Value) -> Result<(), CoreError> {
        if call["records"]
            .as_array()
            .is_some_and(|records| records.iter().any(|r| r["kind"] == "project"))
        {
            self.clear_memo();
        }
        // Preserve the ordering of earlier deferred facade writes, without
        // making a declaration wait for their replies.
        if !self.pending.is_empty() {
            let calls = std::mem::take(&mut self.pending);
            self.pending_bytes = 0;
            let keys = self.write_calls(calls, false)?;
            self.queued_replies.push_back(keys);
        }
        let bytes = wire_bound(&call);
        if self.notification_bytes.saturating_add(bytes) > 1024 * 1024 {
            self.flush_notifications()?;
        }
        self.notification_bytes += bytes;
        self.notifications.push(call);
        if self.notifications.len() >= 64 {
            self.flush_notifications()?;
        }
        Ok(())
    }
    pub fn flush_notifications(&mut self) -> Result<(), CoreError> {
        if !self.notifications.is_empty() {
            let calls = std::mem::take(&mut self.notifications);
            self.notification_bytes = 0;
            self.write_calls(calls, true)?;
        }
        Ok(())
    }
    fn defer(&mut self, call: Value) -> Result<Value, CoreError> {
        let bytes = wire_bound(&call).saturating_add(128);
        if self.pending_bytes.saturating_add(bytes) > 1024 * 1024 {
            self.flush()?;
        }
        self.pending_bytes = self.pending_bytes.saturating_add(bytes);
        let result = if call["method"] == "definition_put" {
            call["id"].clone()
        } else {
            Value::Bool(true)
        };
        self.pending.push(call);
        if self.pending.len() >= 64 || self.pending_bytes >= 1024 * 1024 {
            self.flush()?;
        }
        Ok(result)
    }
    fn flush(&mut self) -> Result<(), CoreError> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let calls = std::mem::take(&mut self.pending);
        self.pending_bytes = 0;
        self.send(calls).map(|_| ())
    }
    pub fn exchange(&mut self, call: Value) -> Result<Value, CoreError> {
        self.flush_notifications()?;
        if call["operation"] == "storage"
            && matches!(call["method"].as_str(), Some("begin" | "commit" | "abort"))
        {
            self.clear_memo();
        }
        if call["operation"] == "storage" && call["method"] == "abort" {
            self.pending.clear();
            self.pending_bytes = 0;
            return self
                .send(vec![call])?
                .pop()
                .ok_or_else(|| "missing engine result".into());
        }
        // Commit is a separate barrier. A failed deferred write must be
        // observed and aborted before the host is ever asked to commit.
        if call["operation"] == "storage" && call["method"] == "commit"
            || self
                .pending_bytes
                .saturating_add(wire_bound(&call))
                .saturating_add(256)
                > protocol::MAX_MESSAGE_BYTES
        {
            self.flush()?;
        }
        let mut calls = std::mem::take(&mut self.pending);
        self.pending_bytes = 0;
        calls.push(call);
        self.send(calls)?
            .pop()
            .ok_or_else(|| "missing engine result".into())
    }
    fn write_calls(
        &mut self,
        calls: Vec<Value>,
        notification: bool,
    ) -> Result<Vec<String>, CoreError> {
        let keys: Vec<_> = calls
            .iter()
            .map(|call| {
                format!(
                    "{}:{}",
                    call["operation"].as_str().unwrap_or(""),
                    call["method"].as_str().unwrap_or("")
                )
            })
            .collect();
        let calls: Vec<_> = calls
            .into_iter()
            .map(|call| Call {
                notification,
                session: self.session,
                engine: self.engine,
                call,
            })
            .collect();
        let mut frame = Vec::new();
        self.codec.write(&mut frame, &calls)?;
        use std::io::Write;
        self.output
            .write_all(&frame)
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        self.totals.sent_bytes += frame.len() as u64;
        if notification {
            self.totals.notifications += calls.len() as u64;
            self.totals.calls += calls.len() as u64;
            for key in &keys {
                self.totals.methods.entry(key.clone()).or_default().0 += 1;
            }
        }
        Ok(keys)
    }
    fn send(&mut self, calls: Vec<Value>) -> Result<Vec<Value>, CoreError> {
        let start = Instant::now();
        let aborting =
            calls.len() == 1 && calls[0]["operation"] == "storage" && calls[0]["method"] == "abort";
        let keys = self.write_calls(calls, false)?;
        self.queued_replies.push_back(keys);
        let mut values = Vec::new();
        let mut error = None;
        let mut failed_write = false;
        while let Some(keys) = self.queued_replies.pop_front() {
            values.clear();
            let before = self.input.get_ref().bytes;
            let replies: Vec<Reply> =
                protocol::read_frame_with(&mut self.input, |body| self.codec.decode(body))?
                    .ok_or("engine disconnected")?;
            self.totals.received_bytes += self.input.get_ref().bytes - before;
            if replies.len() != keys.len() {
                return Err("invalid engine response count".into());
            }
            self.totals.calls += replies.len() as u64;
            self.totals.synchronous_exchanges += 1;
            self.totals.exchange_ns += start.elapsed().as_nanos() as u64;
            for (key, reply) in keys.into_iter().zip(replies) {
                if reply.semantic_epoch != self.semantic_epoch
                    || reply.project_store != self.project_store
                {
                    self.clear_memo();
                    self.semantic_epoch = reply.semantic_epoch;
                    self.project_store = reply.project_store;
                }
                self.totals.host_ns += reply.host_ns;
                let write = matches!(
                    key.as_str(),
                    "storage:definition_put" | "storage:lexical_put"
                );
                let entry = self.totals.methods.entry(key).or_default();
                entry.0 += 1;
                entry.1 += reply.host_ns;
                if reply.ok {
                    values.push(reply.value);
                    continue;
                }
                failed_write |= write;
                let failure = reply.error.ok_or("missing engine failure")?;
                let failure = match failure.code.as_str() {
                    "preparing" => CoreError::Preparing,
                    "input-conflict" => CoreError::InputConflict(failure.message),
                    "storage" => CoreError::Storage(failure.message),
                    "resource-limit" => CoreError::Limit(failure.message),
                    "internal" => CoreError::Internal(failure.message),
                    _ => CoreError::Invalid(failure.message),
                };
                error.get_or_insert(failure);
            }
        }
        if let Some(error) = error {
            self.clear_memo();
            if !aborting && failed_write {
                let _ = self.send(vec![
                    serde_json::json!({"operation":"storage","method":"abort"}),
                ]);
            }
            return Err(error);
        }
        Ok(values)
    }
}
fn construction_query(call: &Value) -> bool {
    match call["operation"].as_str().unwrap_or("") {
        "storage" | "transport" | "diagnostics" => false,
        "sets" => call["method"] != "restore",
        "catalog" => !matches!(call["method"].as_str(), Some("register" | "restore")),
        "module_graph" => matches!(
            call["method"].as_str(),
            Some("resolve" | "interface" | "resolve_member" | "check" | "diagnostics")
        ),
        _ => true,
    }
}
// Set nodes are immutable by key. Only replay canonical set queries that
// carry no declarations; an incoming node packet must always reach the host.
fn cacheable_set_query(call: &Value) -> bool {
    call["operation"] == "sets"
        && matches!(
            call["method"].as_str(),
            Some("union" | "storage" | "named_path")
        )
        && call["nodes"].as_array().is_some_and(Vec::is_empty)
        && call["known"]
            .as_array()
            .is_some_and(|values| values.iter().all(Value::is_string))
        && call["left"].is_string()
        && (call["right"].is_null() || call["right"].is_string())
        && call["null"].is_string()
        && call.as_object().is_some_and(|object| {
            object.keys().all(|key| {
                matches!(
                    key.as_str(),
                    "operation" | "method" | "nodes" | "known" | "left" | "right" | "null" | "name"
                )
            })
        })
}
// Upper bound on escaped JSON size, without serializing deferred data twice.
fn wire_bound(value: &Value) -> usize {
    match value {
        Value::Null | Value::Bool(_) => 5,
        Value::Number(_) => 32,
        Value::String(text) => text.len().saturating_mul(6).saturating_add(2),
        Value::Array(values) => values.iter().fold(2usize, |n, v| {
            n.saturating_add(wire_bound(v)).saturating_add(1)
        }),
        Value::Object(values) => values.iter().fold(2usize, |n, (k, v)| {
            n.saturating_add(k.len().saturating_mul(6))
                .saturating_add(wire_bound(v))
                .saturating_add(4)
        }),
    }
}
