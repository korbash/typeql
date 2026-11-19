//! Opt-in transport timing; counters and cache sizes belong to one CoreContext.
use serde_json::{json, Value};
use std::cell::Cell;
#[derive(Default)]
pub(crate) struct Stats {
    pub enabled: Cell<bool>,
    pub requests: std::cell::RefCell<std::collections::BTreeMap<String, u64>>,
    pub allocations: Cell<u64>,
    pub reallocations: Cell<u64>,
    pub deallocations: Cell<u64>,
    pub requested_bytes: Cell<u64>,
    pub read_ns: Cell<u64>,
    pub dispatch_ns: Cell<u64>,
    pub write_ns: Cell<u64>,
}
pub(crate) fn add(counter: &Cell<u64>, value: u64) {
    counter.set(counter.get() + value)
}
pub(crate) fn evaluate(request: &Value) -> Result<Value, crate::CoreError> {
    crate::context::with(|c| {
        if let Some(enabled) = request["enabled"].as_bool() {
            c.stats.enabled.set(enabled)
        }
        Ok(json!({
            "requests":c.stats.requests.borrow().clone(),
            "rust_allocations":c.stats.allocations.get(),
            "rust_reallocations":c.stats.reallocations.get(),
            "rust_deallocations":c.stats.deallocations.get(),
            "rust_requested_bytes":c.stats.requested_bytes.get(),
            "storage":c.store.stats(),
            "transport_read_cpu_ns":c.stats.read_ns.get(),
            "dispatch_cpu_ns":c.stats.dispatch_ns.get(),
            "transport_write_cpu_ns":c.stats.write_ns.get(),
        }))
    })
}
