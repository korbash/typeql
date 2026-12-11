//! Process-wide memo of pure analyses of Lua source text, for the probe runner
//! only. Every probe builds a fresh model that re-reads the same SDK files and
//! shared modules; each analysis is a function of the source bytes alone, so
//! identical text is analyzed once per run. The memo is off unless `enable` is
//! called: ordinary runs (editor, server, CLI) take the direct path.
//!
//! Keys are the SHA-256 of the bytes. A per-key once-cell runs the analysis
//! outside the map lock, so concurrent requests for one text wait for a single
//! parse and different texts never serialize on each other. `ParseWork` is
//! charged by the callers before the lookup, so an owner's count is the same
//! whether or not an earlier owner already parsed the text.
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock,
    },
};

static ENABLED: AtomicBool = AtomicBool::new(false);

/// Memoize Lua source analyses for the rest of this process.
pub fn enable() {
    ENABLED.store(true, Ordering::Relaxed);
}

/// Bound of each memo: the SDK plus a corpus' own sources fit; a larger
/// corpus clears the memo when either bound would be exceeded.
const MAX_ENTRIES: usize = 4096;
const MAX_SOURCE_BYTES: usize = 16 << 20;

type Entries<T> = (HashMap<[u8; 32], Arc<OnceLock<T>>>, usize);

pub(super) struct Memo<T>(Mutex<Option<Entries<T>>>);

impl<T: Clone> Memo<T> {
    pub(super) const fn new() -> Self {
        Self(Mutex::new(None))
    }

    pub(super) fn get(&self, source: &str, analyze: impl FnOnce() -> T) -> T {
        if !ENABLED.load(Ordering::Relaxed) {
            return analyze();
        }
        self.lookup(source, analyze)
    }

    fn lookup(&self, source: &str, analyze: impl FnOnce() -> T) -> T {
        let key: [u8; 32] = Sha256::digest(source.as_bytes()).into();
        let cell = {
            let mut guard = self.0.lock().unwrap_or_else(|poison| poison.into_inner());
            let (entries, bytes) = guard.get_or_insert_with(Default::default);
            match entries.get(&key) {
                Some(cell) => cell.clone(),
                None => {
                    if entries.len() >= MAX_ENTRIES || *bytes + source.len() > MAX_SOURCE_BYTES {
                        entries.clear();
                        *bytes = 0;
                    }
                    *bytes += source.len();
                    entries.entry(key).or_default().clone()
                }
            }
        };
        cell.get_or_init(analyze).clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identical_text_is_analyzed_once_and_the_memo_stays_bounded() {
        let memo = Memo::new();
        let mut runs = 0;
        for _ in 0..3 {
            assert_eq!(memo.lookup("return 1", || { runs += 1; 1 }), 1);
        }
        assert_eq!(memo.lookup("return 2", || { runs += 1; 2 }), 2);
        assert_eq!(runs, 2);
        for i in 0..2 * MAX_ENTRIES {
            memo.lookup(&format!("return {i}"), || i);
        }
        let guard = memo.0.lock().unwrap();
        let (entries, bytes) = guard.as_ref().unwrap();
        assert!(entries.len() <= MAX_ENTRIES && *bytes <= MAX_SOURCE_BYTES);
    }

    #[test]
    fn a_disabled_memo_analyzes_every_request() {
        let memo = Memo::new();
        let mut runs = 0;
        if !ENABLED.load(Ordering::Relaxed) {
            memo.get("return 1", || { runs += 1; });
            memo.get("return 1", || { runs += 1; });
            assert_eq!(runs, 2);
            assert!(memo.0.lock().unwrap().is_none());
        }
    }
}
