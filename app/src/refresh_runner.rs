//! The CLI and server launch the consumer outside the project owner. Each process receives a single request.
//! Only a lost reply to Execute can trigger one read-only recovery.
use crate::{protocol::MAX_MESSAGE_BYTES, tool_bridge::Result};
use std::{
    io::{BufWriter, Read, Write},
    path::Path,
    process::{Command, Stdio},
    thread,
};
use typeql_protocol::refresh::{
    AdapterRequest, AdapterResponse, Discovery, RecoveryRequest, RefreshPlan, RefreshReceipt,
    RefreshRequest, HISTORY_VERSION,
};

enum Failure {
    Interrupted(String),
    Rejected(String),
}

impl From<Failure> for String {
    fn from(error: Failure) -> Self {
        match error {
            Failure::Interrupted(message) | Failure::Rejected(message) => message,
        }
    }
}

/// Service overrides are scoped to one child process. In particular two
/// generations can be inspected concurrently without changing process env.
#[derive(Clone, Copy)]
pub(crate) struct Adapter<'a> {
    pub executable: &'a Path,
    pub sqlite: Option<&'a Path>,
    pub server: Option<&'a crate::server::Config>,
    pub ticket: Option<&'a str>,
    pub scope: Option<&'a typeql_protocol::refresh::AccessScope>,
}

impl<'a> From<&'a Path> for Adapter<'a> {
    fn from(executable: &'a Path) -> Self {
        Self {
            executable,
            sqlite: None,
            server: None,
            ticket: None,
            scope: None,
        }
    }
}

fn exchange<'a>(
    adapter: impl Into<Adapter<'a>>,
    request: &AdapterRequest,
) -> std::result::Result<AdapterResponse, Failure> {
    let adapter = adapter.into();
    let mut command = Command::new(adapter.executable);
    command
        .env_remove("TYPEQL_SERVER_JOURNAL")
        .env_remove("TYPEQL_SERVER_TICKET");
    if let Some(config) = adapter.server {
        config.configure_adapter(&mut command);
        command.env("TYPEQL_SERVER_JOURNAL", &config.journal);
    }
    if let Some(ticket) = adapter.ticket {
        command.env("TYPEQL_SERVER_TICKET", ticket);
    }
    if let Some(sqlite) = adapter.sqlite {
        command.env("TYPEQL_REFRESH_SQLITE", sqlite);
    }
    if let Some(scope) = adapter.scope {
        let json = serde_json::to_string(scope)
            .map_err(|_| Failure::Rejected("invalid refresh scope".into()))?;
        command.env("TYPEQL_REFRESH_SCOPE", json);
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| Failure::Rejected(format!("cannot start refresh adapter: {error}")))?;
    let stdin = child.stdin.take().expect("piped stdin");
    let stdout = child.stdout.take().expect("piped stdout");
    // Drain concurrently even on early rejection of a large SQL program.
    let (bytes, status) = thread::scope(|scope| {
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
        }
        let status = child
            .wait()
            .map_err(|_| Failure::Interrupted("cannot wait for refresh adapter".into()))?;
        if bytes.len() > MAX_MESSAGE_BYTES {
            return Err(Failure::Rejected(
                "oversized refresh adapter response".into(),
            ));
        }
        writer
            .join()
            .unwrap_or(Err("cannot send refresh request"))
            .map_err(|message| Failure::Rejected(message.into()))?;
        read.map_err(|_| Failure::Interrupted("unreadable refresh adapter response".into()))?;
        Ok((bytes, status))
    })?;
    // Never echo raw replies, parser errors or driver logs.
    match serde_json::from_slice(&bytes) {
        Ok(AdapterResponse::Error(message))
            if matches!(request, AdapterRequest::Execute(_))
                && message.starts_with(crate::connectors::snowflake::UNCERTAIN) =>
        {
            Err(Failure::Interrupted(public_error(message)))
        }
        Ok(AdapterResponse::Error(message)) => Err(Failure::Rejected(public_error(message))),
        Ok(_) if !status.success() => Err(Failure::Rejected(format!(
            "refresh adapter exited with {status}"
        ))),
        Ok(reply) => Ok(reply),
        Err(e) if e.is_eof() && !status.success() => Err(Failure::Interrupted(format!(
            "refresh adapter exited with {status}"
        ))),
        Err(e) if e.is_eof() => Err(Failure::Interrupted(
            "incomplete refresh adapter response".into(),
        )),
        Err(_) => Err(Failure::Rejected("invalid refresh adapter response".into())),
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

/// None means the adapter explicitly declined this managed cut. Never
/// interpret an Error message as permission to try a different proposal.
pub(crate) fn discover<'a>(
    executable: impl Into<Adapter<'a>>,
    plan: &RefreshPlan,
) -> Result<Option<Discovery>> {
    let response = exchange(executable, &AdapterRequest::Discover(plan.clone()))?;
    match response {
        AdapterResponse::Discovered(discovery) => {
            plan.accept_discovery(&discovery)?;
            Ok(Some(discovery))
        }
        AdapterResponse::Unavailable {
            plan_id,
            scope,
            reason,
        } => {
            plan.accept_unavailable(&plan_id, &scope, reason)?;
            Ok(None)
        }
        _ => Err("expected refresh discovery".into()),
    }
}

pub(crate) fn execute<'a>(
    executable: impl Into<Adapter<'a>>,
    plan: &RefreshPlan,
) -> Result<RefreshReceipt> {
    let executable = executable.into();
    if plan.request.discovery.is_none() || !plan.action.executable() {
        return Err("refresh execution requires a bound, executable plan".into());
    }
    // Make the bound ID available to the invoking process before any write,
    // even if the CLI itself is interrupted. stdout stays a single report.
    writeln!(std::io::stderr().lock(), "refresh plan_id={}", plan.plan_id)
        .map_err(|_| "cannot report refresh plan ID")?;
    let receipt = match exchange(executable, &AdapterRequest::Execute(plan.clone())) {
        Ok(AdapterResponse::Published(receipt)) => receipt,
        Ok(_) => return Err("expected refresh receipt".into()),
        Err(Failure::Rejected(message)) => return Err(message),
        Err(Failure::Interrupted(error)) => {
            let (saved, receipt) =
                recover(executable, &plan.request, &plan.plan_id).map_err(|reason| {
                    format!(
                        "{error}. Recovery failed ({reason}). Retry with --recover {} --dialect {}",
                        plan.plan_id, plan.request.dialect
                    )
                })?;
            if saved != *plan {
                return Err("recovered a different refresh plan".into());
            }
            return Ok(receipt);
        }
    };
    plan.accept(&receipt)?;
    Ok(receipt)
}

pub(crate) fn recover<'a>(
    executable: impl Into<Adapter<'a>>,
    request: &RefreshRequest,
    plan_id: &str,
) -> Result<(RefreshPlan, RefreshReceipt)> {
    let lookup = RecoveryRequest {
        // A lookup can return either an original v1 run or a history run.
        version: HISTORY_VERSION,
        plan_id: plan_id.to_owned(),
        target: request.target.clone(),
        scope: request.scope.clone().ok_or("recovery requires a scope")?,
        dialect: request.dialect.clone(),
    };
    let response = exchange(executable, &AdapterRequest::Recover(lookup.clone()))?;
    let AdapterResponse::Recovered { plan, receipt } = response else {
        return Err("expected a committed refresh plan and receipt".into());
    };
    lookup.accept(&plan, &receipt)?;
    Ok((*plan, receipt))
}

pub(crate) fn inspect_release<'a>(
    executable: impl Into<Adapter<'a>>,
    request: &typeql_protocol::refresh::ReleaseRequest,
) -> Result<typeql_protocol::refresh::ReleaseSnapshot> {
    let response = exchange(executable, &AdapterRequest::InspectRelease(request.clone()))?;
    let AdapterResponse::Release(snapshot) = response else {
        return Err("expected refresh release snapshot".into());
    };
    request.accept(&snapshot)?;
    Ok(snapshot)
}
