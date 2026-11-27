//! Cancellation of the semantic work of one engine thread. Cancelling a request
//! interrupts execution (semantics §3.3), including Rust evaluation: the engine
//! installs its flag on its own thread and long evaluations check it.
use std::cell::{Cell, RefCell};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

/// Failure text of interrupted semantic work. The attempt rolls back; nothing
/// is stored as a model diagnostic.
pub const CANCELLED: &str = "TypeQL request cancelled";

/// Maximum charged semantic operations in one engine request.
const ENGINE_WORK_BUDGET: usize = 1 << 22;

thread_local! {
    static REMAINING: Cell<Option<usize>> = const { Cell::new(None) };
    static FLAG: RefCell<Option<Arc<AtomicBool>>> = const { RefCell::new(None) };
}

/// Semantic work on the calling thread stops once `flag` is set.
pub fn install(flag: Arc<AtomicBool>) {
    FLAG.with(|current| *current.borrow_mut() = Some(flag));
}

/// Apply a deterministic work allowance while handling one semantic request.
pub fn with_work_budget<T>(request: impl FnOnce() -> T) -> T {
    struct Restore(Option<usize>);
    impl Drop for Restore {
        fn drop(&mut self) {
            REMAINING.set(self.0);
        }
    }

    let _restore = Restore(REMAINING.replace(Some(ENGINE_WORK_BUDGET)));
    let result = request();
    #[cfg(debug_assertions)]
    if std::env::var_os("TYPEQL_STORAGE_TRACE").is_some() {
        if let Some(work) = work_used().filter(|work| *work > 0) {
            eprintln!("typeql-engine-work: {work}");
        }
    }
    result
}

pub(crate) fn check() -> Result<(), crate::CoreError> {
    charge(1)
}

#[cfg(test)]
pub(crate) fn measured_work<T>(request: impl FnOnce() -> T) -> (T, usize) {
    with_work_budget(|| {
        let result = request();
        (result, work_used().unwrap())
    })
}

#[cfg(any(test, debug_assertions))]
fn work_used() -> Option<usize> {
    REMAINING
        .get()
        .map(|remaining| ENGINE_WORK_BUDGET - remaining)
}

pub(crate) fn charge(work: usize) -> Result<(), crate::CoreError> {
    let cancelled = FLAG.with(|current| {
        current
            .borrow()
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Acquire))
    });
    if cancelled {
        return Err(crate::CoreError::Limit(CANCELLED.into()));
    }
    REMAINING.with(|remaining| match remaining.get() {
        None => Ok(()),
        Some(available) if available < work => Err(crate::CoreError::Limit(format!(
            "TypeQL engine work budget of {ENGINE_WORK_BUDGET} operations exhausted"
        ))),
        Some(available) => {
            remaining.set(Some(available - work));
            Ok(())
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_work_budget_is_local_to_one_request() {
        assert_eq!(REMAINING.get(), None);
        with_work_budget(|| {
            REMAINING.set(Some(1));
            check().unwrap();
            assert!(matches!(check(), Err(crate::CoreError::Limit(_))));
            with_work_budget(|| check().unwrap());
            assert!(matches!(check(), Err(crate::CoreError::Limit(_))));
        });
        assert_eq!(REMAINING.get(), None);
        check().unwrap();
    }
}
