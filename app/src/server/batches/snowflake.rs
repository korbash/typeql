//! Snowflake publication through the guarded adapter. Its protected state
//! pins one input per source to a trusted build and, after the first
//! opening, to the open release. Every plan is derived again from that
//! build, so a loader contributes only the delivery description.
use super::Resolve;
use crate::{
    cli::refresh::saved_plan,
    connectors::snowflake::publish::{Input, PublishError, Request},
    model_builder::ModelBuilder,
    release,
    server::{snowflake::Bindings, Build, Config, Result},
};
use std::collections::BTreeMap;
use typeql_protocol::refresh::{
    fingerprint,
    publish::{PublishReply, PublishRequest, Violation},
    Discovery, HistoryBatch, HistoryPart, RefreshPlan, RefreshRequest, SchemaProfile,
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
        let proposal = saved_plan(
            model,
            &RefreshRequest {
                target: target.clone(),
                scope: Some(config.scope.clone()),
                dialect: "snowflake".into(),
                full: false,
                reset: false,
                discovery: None,
            },
            false,
        )?;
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
    cut: Option<Discovery>,
) -> Result<RefreshPlan> {
    let source = input.address.scan();
    let release = state.release.as_deref();
    if state.revision != revision
        || state.inputs.get(&source) != Some(input)
        || input.generation != fingerprint(&input.address)
        || input.bootstrap != release.is_none()
        || input.contract != contract(&state.build, release)?
    {
        return Err("server: stale or untrusted Snowflake input".into());
    }
    let model = resolve(config, &state.build)?;
    let mut derived = bindings(config, &model, &state.build, release)?;
    if derived.len() != state.inputs.len()
        || derived
            .iter()
            .any(|(name, (binding, _))| state.inputs.get(name) != Some(binding))
    {
        return Err("server: Snowflake input set differs from the attested build".into());
    }
    let (_, proposal) = derived
        .remove(&source)
        .ok_or("server: unbound Snowflake input")?;
    let Some(cut) = cut else {
        return Ok(proposal);
    };
    proposal.accept_discovery(&cut)?;
    let mut request = proposal.request;
    request.discovery = Some(cut);
    saved_plan(&model, &request, false)
}

/// Rows are expectations; time and hashes are the adapter's outputs.
fn batch(request: &PublishRequest) -> HistoryBatch {
    HistoryBatch {
        batch_id: request.batch_id,
        kind: request.kind,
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
                content_hash: String::new(),
            })
            .collect(),
    }
}

fn instant(batch: &HistoryBatch) -> Option<String> {
    let seconds = i64::try_from(batch.published_at).ok()?;
    chrono::DateTime::from_timestamp(seconds, batch.published_at_nanos)
        .map(|time| time.to_rfc3339_opts(chrono::SecondsFormat::Nanos, true))
}

/// Refusals keep the adapter's reasons private.
fn reply(
    request: &PublishRequest,
    outcome: std::result::Result<HistoryBatch, PublishError>,
) -> PublishReply {
    let refusal = |error: &str, transition: Option<String>| Violation {
        error: error.into(),
        transition,
        ..Default::default()
    };
    match outcome {
        Ok(batch) => match instant(&batch) {
            Some(at) => request
                .published(&batch, at)
                .unwrap_or(PublishReply::Conflict),
            None => PublishReply::Unavailable,
        },
        Err(PublishError::Conflict) => PublishReply::Conflict,
        Err(PublishError::Rejected) => request.rejected(refusal(INVALID, None)),
        Err(PublishError::ApprovalRequired(ids)) => PublishReply::Rejected {
            source: request.source.clone(),
            generation: request.generation.clone(),
            batch_id: request.batch_id,
            violations: ids
                .into_iter()
                .map(|id| refusal(APPROVAL, Some(id)))
                .collect(),
        },
        Err(PublishError::Unavailable) => PublishReply::Unavailable,
    }
}

/// Run one authenticated delivery of an allowed source through the guarded
/// adapter. It replays a published batch without planning and otherwise
/// calls the planner for the static and then for the bound plan.
pub(super) fn respond(
    config: &Config,
    resolve: &Resolve<'_>,
    request: &PublishRequest,
    load: impl Fn(&Config) -> Result<Bindings>,
    submit: impl FnOnce(
        &Request<'_>,
        &mut dyn FnMut(u64, &Input, Option<Discovery>) -> Result<RefreshPlan>,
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
    // Both planning stages must agree even if the controller advanced
    // between the initial discovery and binding the private cut.
    let mut first_revision = None;
    let mut planner = |revision, input: &Input, cut| {
        if *first_revision.get_or_insert(revision) != revision
            || input.address.scan() != request.source
            || input.generation != request.generation
        {
            return Err("server: changed Snowflake draft request".into());
        }
        let state = load(config)?;
        plan(config, resolve, &state, revision, input, cut)
    };
    reply(request, submit(&delivery, &mut planner))
}
