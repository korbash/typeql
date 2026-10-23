//! Optional Rust allocation telemetry, scoped to a native request/context.
//! The default path only checks a process-wide flag. Lua allocations and native
//! libraries' direct malloc calls are outside this allocator's accounting.
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

// Avoid accessing TLS on every allocation when no request has opted into
// allocation telemetry in the embedding executable.
static ACTIVE_METERS: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy, Default)]
struct Counts {
    allocations: u64,
    reallocations: u64,
    deallocations: u64,
    requested_bytes: u64,
}
thread_local! {static COUNTS: Cell<Option<Counts>> = const { Cell::new(None) };}
fn record(update: impl FnOnce(&mut Counts)) {
    if ACTIVE_METERS.load(Ordering::Relaxed) == 0 {
        return;
    }
    let _ = COUNTS.try_with(|cell| {
        if let Some(mut counts) = cell.get() {
            update(&mut counts);
            cell.set(Some(counts));
        }
    });
}
pub struct Allocator;
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let pointer = System.alloc(layout);
        if !pointer.is_null() {
            record(|c| {
                c.allocations += 1;
                c.requested_bytes += layout.size() as u64;
            });
        }
        pointer
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let pointer = System.alloc_zeroed(layout);
        if !pointer.is_null() {
            record(|c| {
                c.allocations += 1;
                c.requested_bytes += layout.size() as u64;
            });
        }
        pointer
    }
    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let pointer = System.realloc(pointer, layout, size);
        if !pointer.is_null() {
            record(|c| {
                c.reallocations += 1;
                c.requested_bytes += size as u64;
            });
        }
        pointer
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        record(|c| c.deallocations += 1);
        System.dealloc(pointer, layout)
    }
}
pub(crate) struct Meter<'a> {
    stats: &'a crate::diagnostics::Stats,
    previous: Option<Counts>,
    enabled: bool,
}
impl<'a> Meter<'a> {
    pub(crate) fn new(stats: &'a crate::diagnostics::Stats) -> Self {
        let enabled = stats.enabled.get();
        if enabled {
            ACTIVE_METERS.fetch_add(1, Ordering::Relaxed);
        }
        let previous = COUNTS.with(|c| c.replace(enabled.then(Counts::default)));
        Self {
            stats,
            previous,
            enabled,
        }
    }
}
impl Drop for Meter<'_> {
    fn drop(&mut self) {
        if let Some(counts) = COUNTS.with(|c| c.replace(self.previous)) {
            crate::diagnostics::add(&self.stats.allocations, counts.allocations);
            crate::diagnostics::add(&self.stats.reallocations, counts.reallocations);
            crate::diagnostics::add(&self.stats.deallocations, counts.deallocations);
            crate::diagnostics::add(&self.stats.requested_bytes, counts.requested_bytes);
            // A nested request belongs to the outer request's total as well.
            record(|c| {
                c.allocations += counts.allocations;
                c.reallocations += counts.reallocations;
                c.deallocations += counts.deallocations;
                c.requested_bytes += counts.requested_bytes;
            });
        }
        if self.enabled {
            ACTIVE_METERS.fetch_sub(1, Ordering::Relaxed);
        }
    }
}
