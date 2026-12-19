//! Faults for the refresh recovery tests. Never ship this adapter.
use std::{env, io, path::PathBuf, sync::OnceLock};
use typeql_lsp::connectors::sqlite::{respond, Checkpoint};
use typeql_protocol::refresh::AdapterResponse;

fn fault() -> Option<&'static str> {
    static FAULT: OnceLock<Option<String>> = OnceLock::new();
    FAULT
        .get_or_init(|| {
            // The server strips test variables. Its fixtures can only
            // request faults through a file in their isolated directory.
            if let Some(raw) = env::var_os("TYPEQL_REFRESH_RAW") {
                let path = PathBuf::from(raw).with_extension("adapter-fault");
                if path.exists() {
                    assert!(env::var_os("TYPEQL_REFRESH_FAIL").is_none());
                    return Some(std::fs::read_to_string(path).unwrap());
                }
            }
            env::var("TYPEQL_REFRESH_FAIL").ok()
        })
        .as_deref()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut response = respond(io::stdin().lock(), |point| {
        let label = match point {
            Checkpoint::BeforePrepare => "before_prepare",
            Checkpoint::JobFinished => "during_prepare",
            Checkpoint::BeforeCommit => "before_commit",
        };
        if fault() == Some(label) {
            return Err(format!("refresh: interrupted {label}").into());
        }
        Ok(())
    });
    match (&mut response, fault()) {
        // Lose the response, and optionally the immediate recovery lookup.
        (AdapterResponse::Published(_), Some("after_commit" | "after_commit_offline"))
        | (AdapterResponse::Recovered { .. }, Some("after_commit_offline")) => {
            std::process::exit(1)
        }
        (AdapterResponse::Published(r), Some("after_commit_timeout")) => {
            // A client which waits for this late reply must reject it.
            // Only recovery of the original committed receipt can succeed.
            std::thread::sleep(std::time::Duration::from_secs(30));
            r.plan_id.clear();
        }
        (AdapterResponse::Published(r), Some("wrong_receipt")) => r.plan_id.clear(),
        _ => {}
    }
    serde_json::to_writer(io::stdout().lock(), &response)?;
    Ok(())
}
