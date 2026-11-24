//! Model code has no io (semantics §3.3), so tests count executions from the
//! workspace journal instead of files written by the model.
#![allow(dead_code)]
use serde_json::Value;
use std::path::Path;

fn journal(root: &Path) -> Vec<Value> {
    let Ok(entries) = std::fs::read_dir(root.join(".typeql/logs")) else {
        return Vec::new();
    };
    let mut files = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("typeql-"))
        })
        .collect::<Vec<_>>();
    files.sort();
    files
        .iter()
        .flat_map(|path| {
            std::fs::read_to_string(path)
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .filter_map(|line| serde_json::from_str(&line).ok())
        .collect()
}

/// Executions of the named module, including executions that failed.
pub fn module_executions(root: &Path, module: &str) -> usize {
    journal(root)
        .iter()
        .filter(|event| {
            event["event"] == "module"
                && event["details"]["name"] == module
                && (event["details"]["executed"] == true || event["details"]["failed"] == true)
        })
        .count()
}

/// Executed bodies of exported Lua functions (memo misses), in every module.
pub fn constructor_executions(root: &Path) -> u64 {
    journal(root)
        .iter()
        .filter(|event| event["event"] == "constructors")
        .map(|event| event["details"]["executed"].as_u64().unwrap_or(0))
        .sum()
}

/// Worker units of one operation in journal order: `None` for `worker.start`,
/// `Some(reason)` for `worker.stop`.
pub fn worker_units(root: &Path, operation: &str) -> Vec<Option<String>> {
    journal(root)
        .iter()
        .filter(|event| event["details"]["operation"] == operation)
        .filter_map(|event| match event["event"].as_str() {
            Some("worker.start") => Some(None),
            Some("worker.stop") => Some(Some(
                event["details"]["reason"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            )),
            _ => None,
        })
        .collect()
}

/// Waits until a worker unit of the operation has started and not stopped:
/// model code is running. Returns the number of units journaled so far.
pub fn wait_worker_running(root: &Path, operation: &str, timeout: std::time::Duration) -> usize {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        let units = worker_units(root, operation);
        if units.last().is_some_and(Option::is_none) {
            return units.len();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no running {operation} worker unit: {units:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// Lua worker processes of the workspace (`typeql-lsp worker` started in it).
#[cfg(target_os = "linux")]
pub fn worker_processes(root: &Path) -> Vec<i32> {
    let root = root.canonicalize().unwrap();
    std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<i32>().ok())
        .filter(|pid| {
            let process = std::path::PathBuf::from(format!("/proc/{pid}"));
            std::fs::read_link(process.join("cwd")).ok().as_deref() == Some(root.as_path())
                && std::fs::read(process.join("cmdline"))
                    .is_ok_and(|args| args.split(|byte| *byte == 0).any(|arg| arg == b"worker"))
        })
        .collect()
}
