//! Request policy is defined once. Binding, evaluation and reply waits consume
//! the same absolute deadline rather than each starting another timeout.
use std::time::{Duration, Instant};
#[derive(Clone, Copy, Debug)]
pub(crate) struct Deadline {
    pub at: Instant,
    pub reason: &'static str,
}
#[derive(Clone, Copy)]
pub(crate) enum Budget {
    Interactive,
    Editor,
    Explorer,
    Rebuild,
    Recalculate,
    Worker,
}
struct Policy {
    environment: &'static str,
    milliseconds: u64,
    maximum: u64,
    reason: &'static str,
}
const POLICIES: [Policy; 6] = [
    Policy {
        environment: "",
        milliseconds: 1800,
        maximum: 1800,
        reason: "Interactive Lua evaluation exceeded the 1800 ms request budget",
    },
    Policy {
        environment: "TYPEQL_LSP_EVALUATION_TIMEOUT_SECONDS",
        milliseconds: 5000,
        maximum: 60000,
        reason: "Lua worker timed out",
    },
    Policy {
        environment: "TYPEQL_EXPLORER_TIMEOUT_SECONDS",
        milliseconds: 600000,
        maximum: 600000,
        reason: "Lua worker timed out",
    },
    Policy {
        environment: "TYPEQL_REBUILD_TIMEOUT_SECONDS",
        milliseconds: 600000,
        maximum: 600000,
        reason: "Saved rebuild timed out",
    },
    Policy {
        environment: "TYPEQL_RECALCULATION_TIMEOUT_SECONDS",
        milliseconds: 60000,
        maximum: 600000,
        reason: "Lua worker timed out",
    },
    Policy {
        environment: "TYPEQL_WORKER_TIMEOUT_SECONDS",
        milliseconds: 60000,
        maximum: 600000,
        reason: "Lua worker timed out",
    },
];
impl Deadline {
    #[cfg(test)]
    pub fn reason(budget: Budget) -> &'static str {
        POLICIES[budget as usize].reason
    }
    pub fn new(budget: Budget) -> Self {
        let policy = &POLICIES[budget as usize];
        let millis = std::env::var(policy.environment)
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .and_then(|s| s.checked_mul(1000))
            .filter(|&s| s >= 1000 && s <= policy.maximum)
            .unwrap_or(policy.milliseconds);
        Self {
            at: Instant::now() + Duration::from_millis(millis),
            reason: policy.reason,
        }
    }
    pub fn for_operation(operation: &str) -> Self {
        Self::new(match operation {
            // The saved rebuild has its own budget; Explorer and editor query
            // limits never apply to it.
            "module" | "module_work" | "model" => Budget::Rebuild,
            "recalculate" => Budget::Recalculate,
            "explorer" => Budget::Explorer,
            _ => Budget::Worker,
        })
    }
    pub fn expired(self) -> bool {
        Instant::now() >= self.at
    }
    pub fn remaining(self) -> Duration {
        self.at.saturating_duration_since(Instant::now())
    }
}
