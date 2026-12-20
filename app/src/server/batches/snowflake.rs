//! Snowflake publication through the guarded adapter. Its protected state
//! pins one input per source to a trusted build and, after the first
//! opening, to the open release. Every plan is derived again from that
//! build, so a loader contributes only the delivery description.
use super::Resolve;
use crate::{
    connectors::snowflake::publish::{Input, Proposal, PublishError, Request, Status},
    model_builder::ModelBuilder,
    refresh::saved_plan,
    release,
    server::{snowflake::Bindings, Build, Config, Result},
};
use std::collections::BTreeMap;
use typeql_protocol::refresh::{
    fingerprint,
    publish::{PublishReply, PublishRequest, Violation},
    HistoryBatch, HistoryPart, RefreshPlan, RefreshRequest, SchemaProfile,
};

#[cfg(test)]
mod tests;

const INVALID: &str = "invalid delivery, content or format";
const APPROVAL: &str = "schema change requires approval";

fn identifier(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

/// Bootstrap binds to the attested build ID. An open release has its own ID.
fn contract(build: &Build, release_id: Option<&str>) -> Result<String> {
    build.validate()?;
    if release_id.is_some_and(|id| !identifier(id)) {
        return Err("server: invalid release identifier".into());
    }
    Ok(release_id.unwrap_or(&build.build_id).to_owned())
}

fn proposal(config: &Config, model: &ModelBuilder, target: &str) -> Result<RefreshPlan> {
    saved_plan(
        model,
        &RefreshRequest {
            target: target.into(),
            scope: Some(config.scope.clone()),
            dialect: "snowflake".into(),
            full: false,
            reset: false,
            discovery: None,
        },
        false,
    )
}

/// Every history input of the whole build with its static proposal.
fn bindings(
    config: &Config,
    model: &ModelBuilder,
    build: &Build,
    release_id: Option<&str>,
) -> Result<BTreeMap<String, (Input, RefreshPlan)>> {
    if config.profile != SchemaProfile::Snowflake {
        return Err("server: Snowflake inputs need the Snowflake profile".into());
    }
    let contract = contract(build, release_id)?;
    let manifest = release::request(config, model, None)?;
    if manifest.build != build.build_id {
        return Err("server: inconsistent build".into());
    }
    let mut bound = BTreeMap::new();
    for target in manifest.targets.keys() {
        let proposal = proposal(config, model, target)?;
        let definition = &proposal.definition;
        let history = definition.history.is_some();
        let Some(address) = definition.input.clone().filter(|_| history) else {
            continue;
        };
        let input = Input {
            generation: fingerprint(&address),
            address,
            contract: contract.clone(),
            plan_id: proposal.plan_id.clone(),
            target: target.clone(),
            bootstrap: release_id.is_none(),
        };
        if bound
            .insert(input.address.scan(), (input, proposal))
            .is_some()
        {
            return Err("server: ambiguous source owner".into());
        }
    }
    Ok(bound)
}

/// Inputs for `publish::save_with_inputs`.
pub(super) fn inputs(
    config: &Config,
    model: &ModelBuilder,
    build: &Build,
    release_id: Option<&str>,
) -> Result<Vec<Input>> {
    let bound = bindings(config, model, build, release_id)?;
    Ok(bound.into_values().map(|(input, _)| input).collect())
}

/// The adapter owns the revision of the guarded transaction. A contract ID
/// is never an instruction to load a model. Resolve the attested build only
/// after matching its complete controller view to that same revision.
fn plan(
    config: &Config,
    resolve: &Resolve<'_>,
    state: &Bindings,
    revision: u64,
    input: &Input,
) -> Result<Proposal> {
    let source = input.address.scan();
    let release = state.release.as_deref();
    // An opened release attests the owner of every raw input in its
    // snapshot. Check the names without rebuilding other refresh plans.
    if release.is_some()
        && (state.targets.len() != state.inputs.len()
            || state.inputs.iter().any(|(name, binding)| {
                state
                    .targets
                    .get(name)
                    .is_none_or(|target| target.is_empty() || binding.target != *target)
            }))
        || release.is_none() && !state.targets.is_empty()
    {
        return Err("server: Snowflake input owners differ from the open release".into());
    }
    if config.profile != SchemaProfile::Snowflake
        || state.revision != revision
        || state.inputs.get(&source) != Some(input)
        || state
            .inputs
            .iter()
            .any(|(name, binding)| binding.target.is_empty() || name != &binding.address.scan())
        || input.generation != fingerprint(&input.address)
        || input.bootstrap != release.is_none()
        || input.contract != contract(&state.build, release)?
    {
        return Err("server: stale or untrusted Snowflake input".into());
    }
    let model = resolve(config, &state.build)?;
    let plan = proposal(config, &model, &input.target)?;
    if plan.plan_id != input.plan_id || plan.definition.input.as_ref() != Some(&input.address) {
        return Err("server: proposal differs from the attested input".into());
    }
    let proof = plan
        .definition
        .view
        .then(|| crate::server::snowflake::view_proof(config, release, &plan))
        .transpose()?;
    Ok(Proposal {
        checks: crate::server::snowflake::downstream_checks(
            config,
            release,
            &plan.definition.address,
        )?,
        plan,
        jobs: Box::new(move |preview, generation, registry| {
            if let Some(proof) = proof {
                proof.accepts(registry)?;
            }
            model.history_delivery(preview, generation, registry)
        }),
    })
}

/// Rows are expectations; time and hashes are the adapter's outputs.
fn batch(request: &PublishRequest) -> HistoryBatch {
    HistoryBatch {
        batch_id: request.batch_id,
        breaking: request.breaking,
        published_at: 0,
        published_at_nanos: 0,
        parts: request
            .parts
            .iter()
            .map(|part| HistoryPart {
                version: part.version,
                schema_version: part.schema_version,
                rows: part.expected_rows,
                content_hash: None,
            })
            .collect(),
    }
}

fn instant(batch: &HistoryBatch) -> Option<String> {
    let seconds = i64::try_from(batch.published_at).ok()?;
    chrono::DateTime::from_timestamp(seconds, batch.published_at_nanos)
        .map(|time| time.to_rfc3339_opts(chrono::SecondsFormat::Nanos, true))
}

/// Only the sender’s own pair metadata and schema approvals are public.
pub(crate) fn reply(
    request: &PublishRequest,
    trusted: bool,
    outcome: std::result::Result<HistoryBatch, PublishError>,
) -> PublishReply {
    let refusal = |error: &str, transition: Option<String>| Violation {
        error: error.into(),
        transition,
        ..Default::default()
    };
    match outcome {
        Ok(batch) => match instant(&batch) {
            Some(at) if trusted => request
                .published_trusted(&batch, at)
                .unwrap_or(PublishReply::Conflict),
            Some(at) => request
                .published(&batch, at)
                .unwrap_or(PublishReply::Conflict),
            None => PublishReply::Unavailable,
        },
        Err(PublishError::Conflict) => PublishReply::Conflict,
        Err(PublishError::RepeatedPair(pair)) => request.rejected(*pair),
        Err(PublishError::Rejected) => request.rejected(refusal(INVALID, None)),
        Err(PublishError::ApprovalRequired(ids)) => PublishReply::Rejected {
            reason: typeql_protocol::refresh::publish::PublishReason::Rejected,
            source: request.source.clone(),
            generation: request.generation.clone(),
            batch_id: request.batch_id,
            violations: ids
                .into_iter()
                .map(|id| refusal(APPROVAL, Some(id)))
                .collect(),
        },
        Err(PublishError::PredecessorNotAccepted) => request.missing_predecessor(),
        Err(PublishError::Unresolved(seconds)) => {
            // This submission reached SQL. Only later, blocked calls can
            // honestly report that no examination took place.
            let mut reply = request.unresolved(seconds);
            if let PublishReply::PreviousAttemptUnresolved { examined, .. } = &mut reply {
                *examined = true;
            }
            reply
        }
        Err(PublishError::Unavailable) => PublishReply::Unavailable,
    }
}

/// Run one authenticated delivery of an allowed source through the guarded
/// adapter. It replays a published batch without planning and otherwise
/// resolves the input once against the guarded server snapshot.
pub(super) fn respond(
    config: &Config,
    resolve: &Resolve<'_>,
    request: &PublishRequest,
    load: impl Fn(&Config, u64, &Status) -> Result<Bindings>,
    submit: impl FnOnce(
        &Request<'_>,
        &mut dyn FnMut(u64, &Input, &Status) -> Result<Proposal>,
    ) -> std::result::Result<HistoryBatch, PublishError>,
) -> PublishReply {
    if config.profile != SchemaProfile::Snowflake {
        return PublishReply::Unavailable;
    }
    // A scan string does not identify the split between database and table.
    // The adapter verifies the exact digest against the recorded address,
    // including on a replay that no longer has an active binding.
    if request.generation.len() != 64
        || !request
            .generation
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
    {
        return PublishReply::Conflict;
    }
    let batch = batch(request);
    let delivery = Request {
        project: &config.project,
        source: &request.source,
        generation: &request.generation,
        batch: &batch,
    };
    let mut planner = |revision, input: &Input, status: &Status| {
        if input.address.scan() != request.source || input.generation != request.generation {
            return Err("server: changed Snowflake draft request".into());
        }
        let state = load(config, revision, status)?;
        plan(config, resolve, &state, revision, input)
    };
    let trusted = config
        .snowflake
        .as_ref()
        .and_then(|v| v.first())
        .is_some_and(|l| l.slot().is_some());
    reply(request, trusted, submit(&delivery, &mut planner))
}
