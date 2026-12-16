//! Owner-supplied permissions are read-only. Committing the selected batch
//! advances the lower bound and thereby consumes its permission atomically.
use super::*;
use std::{fs::File, io::Read};
use typeql_protocol::protocol::MAX_MESSAGE_BYTES;

pub(super) fn read(settings: &Settings) -> Result<BTreeSet<String>> {
    let Some(path) = &settings.approvals else {
        return Ok(BTreeSet::new());
    };
    let unavailable = "refresh: cannot read TYPEQL_REFRESH_SCHEMA_APPROVALS";
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        Err(_) => return Err(unavailable.into()),
    };
    let mut bytes = Vec::new();
    file.take(MAX_MESSAGE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| unavailable)?;
    if bytes.len() > MAX_MESSAGE_BYTES {
        return Err("refresh: TYPEQL_REFRESH_SCHEMA_APPROVALS exceeds the size budget".into());
    }
    serde_json::from_slice(&bytes).map_err(|_| {
        "refresh: TYPEQL_REFRESH_SCHEMA_APPROVALS must contain a JSON array of transition IDs"
            .into()
    })
}

pub(super) fn bind(settings: &Settings, plan: &RefreshPlan, state: &mut Discovery) -> Result<()> {
    let d = &plan.definition;
    if d.on_schema_change != SchemaPolicy::Stop
        || (state.schemas.is_none() && state.history.is_none())
        || settings.approvals.is_none()
    {
        return Ok(());
    }
    // Let the protocol identify each compatible but unconfirmed boundary.
    // Never send another owner's IDs or let unrelated edits change the pin.
    let pending = d
        .schema_changes(state, &plan.request.dialect)
        .map_err(|why| format!("registry: {why}"))?
        .into_iter()
        .filter(|change| change.decision == SchemaDecision::Stop)
        .map(|change| change.id)
        .collect::<BTreeSet<_>>();
    if !pending.is_empty() {
        let allowed = read(settings)?;
        let confirmations = pending.intersection(&allowed).cloned().collect();
        if let Some(registry) = &mut state.history {
            registry.confirmations = confirmations;
        } else if let Some(registry) = &mut state.schemas {
            registry.confirmations = confirmations;
        }
    }
    Ok(())
}

pub(super) fn recheck(settings: &Settings, bound: &Discovery) -> Result<()> {
    // A long-running check or write can outlive the owner's approval.
    for used in bound
        .schemas
        .iter()
        .map(|r| &r.confirmations)
        .chain(bound.history.iter().map(|r| &r.confirmations))
    {
        if !used.is_empty() && !used.is_subset(&read(settings)?) {
            return Err("stale: schema approval withdrawn, replan".into());
        }
    }
    Ok(())
}
