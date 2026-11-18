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
    pub project_store: u16,
    inventory_epoch: u64,
    pub binding_generation: u64,
    node_sequence: u64,
    input: BufReader<Counted>,
    output: File,
    session: u64,
    engine: u64,
    script_path: Option<String>,
    codec: Codec,
    pub totals: Totals,
    notifications: Vec<Value>,
    notification_bytes: usize,
}
impl Transport {
    pub fn script_context(&mut self, path: String) {
        self.script_path = Some(path);
    }
    pub fn begin_command(&mut self) -> Result<Value, CoreError> {
        let mut call = serde_json::json!({"operation":"storage","method":"begin"});
        if let Some(path) = &self.script_path { call["script_path"] = serde_json::json!(path); }
        self.exchange(call)
    }
    /// A transport-local node address, never a semantic identity or a memo key.
    pub fn node_reference(&mut self) -> String {
        self.node_sequence += 1;
        format!("@typeql:{}:{}", self.session, self.node_sequence)
    }
    pub fn bind(&mut self, engine: u64, reset: bool) {
        if self.engine == engine && !reset {
            return;
        }
        self.binding_generation += 1;
        self.engine = engine;
        self.project_created();
    }
    pub fn inventory(&self) -> (u64, u16) {
        (self.inventory_epoch, self.project_store)
    }
    pub fn project_created(&mut self) {
        self.inventory_epoch += 1;
        self.project_store = u16::MAX;
    }
    pub fn request(&mut self, call: Value, construction: bool) -> Result<Value, CoreError> {
        // Keep rejected semantic reads visible in the migration counters.
        // A construction request never waits for an inferred result.
        if construction && construction_query(&call) {
            self.totals.construction_barriers += 1;
            let method = format!(
                "{}:{}",
                call["operation"].as_str().unwrap_or(""),
                call["method"].as_str().unwrap_or("")
            );
            *self.totals.construction_methods.entry(method).or_default() += 1;
            return Err(CoreError::Invalid("semantic results are available only when inspecting a built model".into()));
        }
        self.exchange(call)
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
            project_store: 0,
            inventory_epoch: 0,
            binding_generation: 0,
            node_sequence: 0,
            input: BufReader::new(Counted { file, bytes: 0 }),
            output,
            session,
            engine,
            script_path: None,
            codec: Codec::Json,
            totals: Totals::default(),
            notifications: Vec::new(),
            notification_bytes: 0,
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
    pub fn exchange(&mut self, call: Value) -> Result<Value, CoreError> {
        self.flush_notifications()?;
        self.send(call)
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
    fn send(&mut self, call: Value) -> Result<Value, CoreError> {
        let start = Instant::now();
        let aborting = call["operation"] == "storage" && call["method"] == "abort";
        let mut keys = self.write_calls(vec![call], false)?;
        let key = keys.pop().ok_or("missing engine method")?;
        let before = self.input.get_ref().bytes;
        let mut replies: Vec<Reply> =
            protocol::read_frame_with(&mut self.input, |body| self.codec.decode(body))?
                .ok_or("engine disconnected")?;
        self.totals.received_bytes += self.input.get_ref().bytes - before;
        if replies.len() != 1 {
            return Err("invalid engine response count".into());
        }
        let reply = replies.pop().unwrap();
        self.totals.calls += 1;
        self.totals.synchronous_exchanges += 1;
        self.totals.exchange_ns += start.elapsed().as_nanos() as u64;
        self.project_store = reply.project_store;
        self.totals.host_ns += reply.host_ns;
        let write = matches!(
            key.as_str(),
            "storage:definition_put"
        );
        let entry = self.totals.methods.entry(key).or_default();
        entry.0 += 1;
        entry.1 += reply.host_ns;
        if reply.ok {
            return Ok(reply.value);
        }
        let failure = reply.error.ok_or("missing engine failure")?;
        let failure = match failure.code.as_str() {
            "input-conflict" => CoreError::InputConflict(failure.message),
            "storage" => CoreError::Storage(failure.message),
            "resource-limit" => CoreError::Limit(failure.message),
            "internal" => CoreError::Internal(failure.message),
            _ => CoreError::Invalid(failure.message),
        };
        if !aborting && write {
            let _ = self.send(serde_json::json!({"operation":"storage","method":"abort"}));
        }
        Err(failure)
    }
}
fn construction_query(call: &Value) -> bool {
    match call["operation"].as_str().unwrap_or("") {
        "storage" | "transport" | "diagnostics" => false,
        "sets" => call["method"] != "restore",
        "catalog" => call["method"] != "restore",
        "module_graph" => matches!(
            call["method"].as_str(),
            Some("resolve" | "interface" | "resolve_member" | "check" | "diagnostics" | "reference_view" | "type_facade" | "cell_identity" | "namespace_exports" | "namespace_catalog" | "editor_candidates" | "file_entries")
        ),
        _ => true,
    }
}
// Upper bound on escaped JSON size for bounded notification frames.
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
