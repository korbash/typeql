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
    pub metric_reads: Cell<u64>,
    pub metric_serializations: Cell<u64>,
    pub read_ns: Cell<u64>,
    pub dispatch_ns: Cell<u64>,
    pub write_ns: Cell<u64>,
    pub arena_captures: Cell<u64>,
    pub transform_depth: Cell<u64>,
    pub transform_calls: Cell<u64>,
    pub transform_visits: Cell<u64>,
    pub transform_captures: Cell<u64>,
    pub field_key_calls: Cell<u64>,
}
pub(crate) fn add(counter: &Cell<u64>, value: u64) {
    counter.set(counter.get() + value)
}
#[cfg(target_os = "linux")]
pub(crate) fn cpu_ns() -> u64 {
    #[repr(C)]
    struct Timespec {
        sec: std::ffi::c_long,
        nsec: std::ffi::c_long,
    }
    extern "C" {
        fn clock_gettime(clock: std::ffi::c_int, time: *mut Timespec) -> std::ffi::c_int;
    }
    let mut t = Timespec { sec: 0, nsec: 0 };
    unsafe { clock_gettime(3, &mut t) };
    t.sec as u64 * 1_000_000_000 + t.nsec as u64
}
#[cfg(not(target_os = "linux"))]
pub(crate) fn cpu_ns() -> u64 {
    0
}
pub(crate) fn evaluate(request: &Value) -> Result<Value, crate::CoreError> {
    crate::context::with(|c| {
        if let Some(enabled) = request["enabled"].as_bool() {
            c.stats.enabled.set(enabled)
        }
        let catalog = c.catalog.borrow();
        Ok(
            json!({"requests":c.stats.requests.borrow().clone(),"rust_allocations":c.stats.allocations.get(),"rust_reallocations":c.stats.reallocations.get(),"rust_deallocations":c.stats.deallocations.get(),"rust_requested_bytes":c.stats.requested_bytes.get(),"metric_reads":c.stats.metric_reads.get(),"metric_serializations":c.stats.metric_serializations.get(),
            // Metric intentionally has no production Clone implementation.
            "metric_deep_copies":0,"metric_copied_fields":0,"metrics":catalog.metrics.len()?,"storage":c.store.stats(),
            "source_registrations":catalog.sources.registrations,"source_expansions":catalog.sources.expansions.get(),
            "sources":catalog.sources.len()?,"types":c.sets.borrow().stats()?,"arena":crate::arena::stats()?,
            "transport_read_cpu_ns":c.stats.read_ns.get(),"dispatch_cpu_ns":c.stats.dispatch_ns.get(),"transport_write_cpu_ns":c.stats.write_ns.get(),
            "arena_capture_calls":c.stats.arena_captures.get(),"metric_transform_calls":c.stats.transform_calls.get(),"metric_transform_node_visits":c.stats.transform_visits.get(),
            "metric_transform_capture_calls":c.stats.transform_captures.get(),"registered_field_key_calls":c.stats.field_key_calls.get()}),
        )
    })
}
