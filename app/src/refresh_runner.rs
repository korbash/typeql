//! The CLI and server launch the consumer outside the project owner. Each process receives a single request.
//! Only a lost reply to Execute can trigger one read-only recovery.
use crate::{
    adapter_process::{self, Limits},
    protocol::MAX_MESSAGE_BYTES,
    tool_bridge::Result,
};
use std::{io::Write, path::Path, process::Command};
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
    let writing = matches!(
        request,
        AdapterRequest::Execute(_) | AdapterRequest::ExecuteFamilies(_)
    );
    let seconds = if writing { 60 * 60 } else { 15 * 60 };
    let limits = Limits::configured(
        "TYPEQL_REFRESH_ADAPTER_TIMEOUT_SECONDS",
        seconds,
        MAX_MESSAGE_BYTES,
    )
    .map_err(Failure::Rejected)?;
    let (bytes, status) = adapter_process::exchange(command, request, limits).map_err(|error| {
        let message = error.message("refresh");
        match error {
            adapter_process::Failure::Start => Failure::Rejected(message),
            // Once launched, a failed exchange cannot prove rollback. Only
            // Execute may ask for the original receipt; never replay a write.
            _ => Failure::Interrupted(message),
        }
    })?;
    // Never echo raw replies, parser errors or driver logs.
    match serde_json::from_slice(&bytes) {
        Ok(AdapterResponse::Error(message))
            if writing && message.starts_with(crate::connectors::snowflake::UNCERTAIN) =>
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
    execute_families(executable, std::slice::from_ref(plan))?
        .pop()
        .ok_or_else(|| "expected refresh receipt".into())
}

pub(crate) fn execute_families<'a>(
    executable: impl Into<Adapter<'a>>,
    plans: &[RefreshPlan],
) -> Result<Vec<RefreshReceipt>> {
    let executable = executable.into();
    if plans.is_empty()
        || plans
            .iter()
            .any(|plan| plan.request.discovery.is_none() || !plan.action.executable())
    {
        return Err("refresh execution requires a bound, executable plan".into());
    }
    // Make the bound ID available to the invoking process before any write,
    // even if the CLI itself is interrupted. stdout stays a single report.
    for plan in plans {
        writeln!(std::io::stderr().lock(), "refresh plan_id={}", plan.plan_id)
            .map_err(|_| "cannot report refresh plan ID")?;
    }
    let request = match plans {
        [plan] => AdapterRequest::Execute(plan.clone()),
        _ => AdapterRequest::ExecuteFamilies(plans.to_vec()),
    };
    let receipts = match exchange(executable, &request) {
        Ok(AdapterResponse::Published(receipt)) if plans.len() == 1 => vec![receipt],
        Ok(AdapterResponse::FamiliesPublished(receipts))
            if plans.len() > 1 && receipts.len() == plans.len() =>
        {
            receipts
        }
        Ok(_) => return Err("expected refresh receipt".into()),
        Err(Failure::Rejected(message)) => return Err(message),
        Err(Failure::Interrupted(error)) => plans
            .iter()
            .map(|plan| {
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
                Ok(receipt)
            })
            .collect::<Result<Vec<_>>>()?,
    };
    for (plan, receipt) in plans.iter().zip(&receipts) {
        plan.accept(receipt)?;
    }
    Ok(receipts)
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
