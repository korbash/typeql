//! Opt-in transport timing; counters and cache sizes belong to one CoreContext.
use serde::Serialize;
use std::collections::BTreeMap;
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
#[derive(Debug, Serialize)]
pub struct EngineDiagnostics {
    pub requests: BTreeMap<String, u64>,
    pub rust_allocations: u64,
    pub rust_reallocations: u64,
    pub rust_deallocations: u64,
    pub rust_requested_bytes: u64,
    pub storage: crate::StorageStats,
    pub transport_read_cpu_ns: u64,
    pub dispatch_cpu_ns: u64,
    pub transport_write_cpu_ns: u64,
}

impl Stats {
    pub(crate) fn snapshot(&self, storage: crate::StorageStats) -> EngineDiagnostics {
        EngineDiagnostics {
            requests: self.requests.borrow().clone(),
            rust_allocations: self.allocations.get(),
            rust_reallocations: self.reallocations.get(),
            rust_deallocations: self.deallocations.get(),
            rust_requested_bytes: self.requested_bytes.get(),
            storage,
            transport_read_cpu_ns: self.read_ns.get(),
            dispatch_cpu_ns: self.dispatch_ns.get(),
            transport_write_cpu_ns: self.write_ns.get(),
        }
    }
}
