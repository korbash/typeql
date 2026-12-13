//! Only the CLI launches the consumer. Each process receives a single request.
//! Discovery and publication have different reply contracts.
use crate::{protocol::MAX_MESSAGE_BYTES, tool_bridge::Result};
use std::{
    io::{BufWriter, Read, Write},
    path::Path,
    process::{Command, Stdio},
    thread,
};
use typeql_protocol::refresh::{
    AdapterRequest, AdapterResponse, Discovery, RefreshPlan, RefreshReceipt,
};

fn exchange(executable: &Path, request: &AdapterRequest) -> Result<AdapterResponse> {
    let mut child = Command::new(executable)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| format!("cannot start refresh adapter: {error}"))?;
    let stdin = child.stdin.take().expect("piped stdin");
    let stdout = child.stdout.take().expect("piped stdout");
    // Drain concurrently even on early rejection of a large SQL program.
    let bytes = thread::scope(|scope| {
        let writer = scope.spawn(move || {
            let mut input = BufWriter::new(stdin);
            serde_json::to_writer(&mut input, request)
                .map_err(|_| "cannot send refresh request")?;
            input.flush().map_err(|_| "cannot flush refresh request")
        });
        let mut bytes = Vec::new();
        let read = stdout
            .take(MAX_MESSAGE_BYTES as u64 + 1)
            .read_to_end(&mut bytes);
        if read.is_err() || bytes.len() > MAX_MESSAGE_BYTES {
            let _ = child.kill();
            let _ = child.wait();
            return Err("unreadable or oversized refresh adapter response".to_owned());
        }
        let status = child
            .wait()
            .map_err(|_| "cannot wait for refresh adapter")?;
        if !status.success() {
            return Err(format!("refresh adapter exited with {status}"));
        }
        writer.join().map_err(|_| "cannot send refresh request")??;
        Ok(bytes)
    })?;
    // Never echo raw replies, parser errors or driver logs.
    match serde_json::from_slice(&bytes).map_err(|_| "invalid refresh adapter response")? {
        AdapterResponse::Error(message) => Err(public_error(message)),
        reply => Ok(reply),
    }
}

fn public_error(message: String) -> String {
    if message.len() <= 1024
        && !message.chars().any(char::is_control)
        && ["registry: ", "refresh: ", "check: ", "stale: "]
            .iter()
            .any(|prefix| message.starts_with(prefix))
    {
        message
    } else {
        "refresh adapter rejected the request".to_owned()
    }
}

pub(crate) fn discover(executable: &Path, plan: &RefreshPlan) -> Result<Discovery> {
    let response = exchange(executable, &AdapterRequest::Discover(plan.clone()))?;
    let AdapterResponse::Discovered(discovery) = response else {
        return Err("expected refresh discovery".into());
    };
    plan.accept_discovery(&discovery)?;
    Ok(discovery)
}

pub(crate) fn execute(executable: &Path, plan: &RefreshPlan) -> Result<RefreshReceipt> {
    if plan.request.discovery.is_none() || !plan.action.executable() {
        return Err("refresh execution requires a bound, executable plan".into());
    }
    let response = exchange(executable, &AdapterRequest::Execute(plan.clone()))?;
    let AdapterResponse::Published(receipt) = response else {
        return Err("expected refresh receipt".into());
    };
    plan.accept(&receipt)?;
    Ok(receipt)
}

pub(crate) fn inspect_release(
    executable: &Path,
    request: &typeql_protocol::refresh::ReleaseRequest,
) -> Result<typeql_protocol::refresh::ReleaseSnapshot> {
    let response = exchange(executable, &AdapterRequest::InspectRelease(request.clone()))?;
    let AdapterResponse::Release(snapshot) = response else {
        return Err("expected refresh release snapshot".into());
    };
    request.accept(&snapshot)?;
    Ok(snapshot)
}
