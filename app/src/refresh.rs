//! Shared saved-model requests and pre-execution discovery for refresh.
//! Callers own adapter access, execution and recovery.
use crate::{
    model_builder::ModelBuilder,
    saved::{SavedReply, SavedRequest},
};
use typeql_protocol::refresh::{
    AccessScope, Discovery, ReadStrategy, RefreshPlan, RefreshRequest, ReleaseRequest,
    ReleaseSnapshot,
};

type Result<T> = std::result::Result<T, String>;

/// Bind recovery and replay of each participant to the same set of plans.
/// A single request cannot reuse this discovery pin, nor can a different
/// combination of previously committed deliveries replay as one group.
fn delivery_prefix(plans: &[RefreshPlan]) -> Result<String> {
    if plans.len() < 2 {
        return Err("refresh: joint delivery requires multiple families".into());
    }
    let mut ids = Vec::new();
    for plan in plans {
        plan.validate()?;
        let bound = plan
            .request
            .discovery
            .as_ref()
            .ok_or("refresh: missing delivery pin")?;
        if plan.action != typeql_protocol::refresh::Action::Ingest
            || plan.request.dialect != "sqlite"
            || !plan.definition.history.as_ref().is_some_and(|h| h.family)
            || !matches!(bound.intervals.as_slice(), [i] if i.batches.len() == 1)
        {
            return Err(
                "refresh: joint delivery requires one staged batch per SQLite family".into(),
            );
        }
        ids.push(&plan.plan_id);
    }
    ids.sort_unstable();
    Ok(format!(
        "families/{}/",
        typeql_protocol::refresh::fingerprint(&ids)
    ))
}

pub(crate) fn validate_delivery(plans: &[RefreshPlan]) -> Result<String> {
    let invalid = "refresh: joint delivery participants do not match";
    let mut members = plans.to_vec();
    for member in &mut members {
        member.validate()?;
        let pin = &mut member.request.discovery.as_mut().ok_or(invalid)?.pin;
        *pin = pin
            .strip_prefix("families/")
            .and_then(|s| s.split_once('/'))
            .ok_or(invalid)?
            .1
            .to_owned();
        member.seal();
    }
    let prefix = delivery_prefix(&members)?;
    if plans.iter().any(|plan| {
        plan.request
            .discovery
            .as_ref()
            .is_none_or(|d| !d.pin.starts_with(&prefix))
    }) {
        return Err(invalid.into());
    }
    Ok(prefix)
}

pub(crate) fn bind_delivery(plans: &mut [RefreshPlan]) -> Result<()> {
    let prefix = delivery_prefix(plans)?;
    for plan in plans {
        let bound = plan
            .request
            .discovery
            .as_mut()
            .ok_or("refresh: missing delivery pin")?;
        bound.pin.insert_str(0, &prefix);
        plan.seal();
    }
    Ok(())
}

pub(crate) fn saved_plan(
    model: &ModelBuilder,
    request: &RefreshRequest,
    base_only: bool,
) -> Result<RefreshPlan> {
    let operation = SavedRequest::RefreshPlan {
        request: Box::new(request.clone()),
        base_only,
    };
    let SavedReply::RefreshPlan(plan) = model.execute_saved(operation, || false)? else {
        return Err("unexpected saved refresh response".into());
    };
    plan.validate()?;
    if plan.request != *request || plan.compiler != typeql_core::ENGINE_HASH {
        return Err("refresh plan does not match the saved request".into());
    }
    Ok(*plan)
}

// Retry a rejected managed cut only once, before any execution. The
// independent proposal must discover all its pins afresh.
pub(crate) fn prepare(
    mut request: RefreshRequest,
    discover: Option<impl Fn(&RefreshPlan) -> Result<Option<Discovery>>>,
    mut plan: impl FnMut(&RefreshRequest, bool) -> Result<RefreshPlan>,
) -> Result<RefreshPlan> {
    let mut base_only = false;
    loop {
        request.discovery = None;
        let candidate = plan(&request, base_only)?;
        let Some(discover) = discover.as_ref().filter(|_| candidate.action.executable()) else {
            return Ok(candidate);
        };
        let can_retry = !base_only && candidate.read_strategy == ReadStrategy::Managed;
        if let Some(discovery) = discover(&candidate)? {
            request.discovery = Some(discovery);
            let bound = plan(&request, base_only)?;
            if !can_retry || bound.input_issue.is_none() {
                return Ok(bound);
            }
        } else if !can_retry {
            return Err("unexpected refresh discovery refusal".into());
        }
        base_only = true;
    }
}

pub(crate) fn saved_release(
    model: &ModelBuilder,
    scope: &AccessScope,
    dialect: &str,
    snapshot: Option<ReleaseSnapshot>,
) -> Result<ReleaseRequest> {
    let operation = SavedRequest::RefreshRelease {
        scope: scope.clone(),
        dialect: dialect.into(),
        snapshot: snapshot.map(Box::new),
    };
    let SavedReply::RefreshRelease(request) = model.execute_saved(operation, || false)? else {
        return Err("unexpected saved release response".into());
    };
    request.validate()?;
    if request.scope != *scope
        || request.dialect != dialect
        || request.compiler != typeql_core::ENGINE_HASH
    {
        return Err("refresh: release scope, dialect or compiler mismatch".into());
    }
    Ok(*request)
}
