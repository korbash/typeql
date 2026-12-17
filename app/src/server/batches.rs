//! Loader request boundary. Only a pinned server-owned build may supply the
//! plans used to validate raw rows. No user-provided SQL, paths or schemas.
//! SQLite publishes under the local journal. Snowflake publishes through the
//! guarded adapter, whose protected state pins every input.
use super::{
    generation, pinned_generation, refresh_sqlite::Settings, BatchPublisher, Build, Config,
    Journal, Result,
};
use crate::{
    cli::refresh::saved_plan, connectors::snowflake::publish as adapter,
    model_builder::ModelBuilder, release,
};
use std::sync::Arc;

use typeql_protocol::refresh::{
    publish::{PublishReply, PublishRequest},
    *,
};

mod snowflake;
#[cfg(test)]
mod tests;

type Resolve<'a> = dyn Fn(&Config, &Build) -> Result<Arc<ModelBuilder>> + Send + Sync + 'a;

/// Snowflake inputs of the whole trusted build, for the controller to pin
/// with `publish::save_with_inputs` together with its journal. Pass
/// `release=None` only before the first opening, where an input admits only
/// batch 1, and the open release afterwards. The generation identifies
/// the input address across releases and the plan seals its static proposal.
pub(crate) fn snowflake_inputs(
    config: &Config,
    build: &Build,
    release: Option<&str>,
) -> Result<Vec<adapter::Input>> {
    let model = release::model(config, build)?;
    snowflake::inputs(config, &model, build, release)
}

pub struct Publisher {
    config: Config,
    resolve: Box<Resolve<'static>>,
}

#[derive(Debug)]
pub struct DeferredDraft(pub(crate) ());

impl Publisher {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            resolve: Box::new(release::model),
        }
    }

    fn publish_locked(&self, request: &PublishRequest) -> Result<PublishReply> {
        let config = &self.config;
        if config.profile != SchemaProfile::Sqlite {
            return Ok(PublishReply::Unavailable);
        }
        let journal = Journal::open(config)?;
        journal.transaction(|tx| {
            let generation_id = pinned_generation(tx)?;
            let path = generation(config, &generation_id)?;
            let settings = Settings::server(&path, &config.scope)?;
            if let Some(done) = settings.replay_batch(request).map_err(|e| e.to_string())? {
                return Ok(done);
            }
            let installation: String = tx
                .query_row(
                    "SELECT installation FROM tq_server_state WHERE singleton=1",
                    [],
                    |row| row.get(0),
                )
                .map_err(|e| e.to_string())?;
            let (build, release_id) = match (Journal::current(tx)?, release::active(tx)?) {
                (Some(current), Some(active))
                    if active.generation == generation_id && active.build == current =>
                {
                    (current, active.manifest.release)
                }
                (None, None) if request.batch_id == 1 => (
                    Journal::pinned(tx)?.ok_or("server: no bootstrap contract")?,
                    generation_id.clone(),
                ),
                (None, None) => return Ok(PublishReply::Conflict),
                _ => return Err("server: active release and writer disagree".into()),
            };
            // SQLite refresh uses one generation per input address. Switching
            // releases alone never creates a new supplier generation.
            if request.generation != "initial" {
                return Ok(PublishReply::Conflict);
            }
            let model = (self.resolve)(config, &build)?;
            let manifest = release::request(config, &model, None)?;
            if manifest.build != build.build_id {
                return Err("server: inconsistent build".into());
            }
            let mut selected = None;
            for target in manifest.targets.keys() {
                let candidate = saved_plan(
                    &model,
                    &RefreshRequest {
                        target: target.clone(),
                        scope: Some(config.scope.clone()),
                        dialect: "sqlite".into(),
                        full: false,
                        reset: false,
                        discovery: None,
                    },
                    false,
                )?;
                let d = &candidate.definition;
                if d.history.is_some()
                    && d.input.as_ref().is_some_and(|a| a.scan() == request.source)
                {
                    if selected.replace(candidate).is_some() {
                        return Err("server: ambiguous source owner".into());
                    }
                }
            }
            let Some(candidate) = selected else {
                return Ok(PublishReply::Conflict);
            };
            let contract = serde_json::to_string(&(&build, &release_id, &candidate.definition))
                .map_err(|e| e.to_string())?;
            settings
                .publish_batch(
                    request,
                    &contract,
                    &candidate,
                    (&installation, &generation_id),
                    |state| {
                        let mut incoming = candidate.request.clone();
                        incoming.discovery = Some(state);
                        let jobs = saved_plan(&model, &incoming, false)?;
                        let pinned = (self.resolve)(config, &build)?;
                        if release::request(config, &pinned, None)? != manifest {
                            return Err("server: changed release contract".into());
                        }
                        Ok(jobs)
                    },
                )
                .map_err(|e| e.to_string())
        })
    }

    fn respond(
        &self,
        sources: &[String],
        body: &[u8],
        attempt: Option<(&str, &str, bool)>,
    ) -> Result<PublishReply, DeferredDraft> {
        let Some(request) = PublishRequest::parse(body) else {
            return Ok(PublishReply::Invalid);
        };
        if !sources.contains(&request.source) {
            return Ok(PublishReply::Forbidden);
        }
        if self.config.profile == SchemaProfile::Snowflake {
            let mut deferred = None;
            let reply = snowflake::respond(
                &self.config,
                &*self.resolve,
                &request,
                super::snowflake::confirmed_bindings,
                |delivery, planner| match attempt {
                    None => adapter::publish(&self.config.scope, delivery, planner),
                    Some((id, token, recovering)) => {
                        let result = adapter::publish_claimed(
                            &self.config.scope,
                            delivery,
                            planner,
                            id,
                            token,
                            recovering,
                        );
                        if matches!(result, Err(adapter::PublishError::DeferredDraft)) {
                            deferred = Some(DeferredDraft(()));
                        }
                        result
                    }
                },
            );
            return deferred.map_or(Ok(reply), Err);
        }
        Ok(self
            .publish_locked(&request)
            .unwrap_or(PublishReply::Unavailable))
    }
}

fn status(reply: &PublishReply) -> u16 {
    match reply {
        PublishReply::Published { .. } => 200,
        PublishReply::Invalid => 400,
        PublishReply::Forbidden => 403,
        PublishReply::Conflict => 409,
        PublishReply::Rejected { .. } => 422,
        PublishReply::Unavailable => 503,
    }
}

/// Handover from a direct supplier requires a drained archive. An input
/// position in the verified active release can unblock a later delivery.
/// It never supplies a receipt for the legacy batch. Publication of the
/// next batch still checks the raw rows against the actual archive.
fn archived(
    profile: SchemaProfile,
    input: &Address,
    positions: &[Position],
    source: &str,
    generation: &str,
    batch: u64,
) -> bool {
    let [position] = positions else {
        return false;
    };
    position.address == *input
        && input.scan() == source
        && position.generation == fingerprint(input)
        && match profile {
            SchemaProfile::Sqlite => generation == "initial",
            SchemaProfile::Snowflake => position.generation == generation,
        }
        && position.version >= batch
        && batch != 0
}

impl BatchPublisher for Publisher {
    fn confirmed(&self, source: &str, generation_id: &str, batch: u64) -> bool {
        let config = &self.config;
        let covers = |active: &release::Opened| {
            active.snapshot.scope == config.scope
                && active.snapshot.heads.iter().any(|head| {
                    head.definition.history.is_some()
                        && head.definition.input.as_ref().is_some_and(|input| {
                            archived(
                                config.profile,
                                input,
                                &head.positions,
                                source,
                                generation_id,
                                batch,
                            )
                        })
                })
        };
        if config.profile == SchemaProfile::Snowflake {
            if super::snowflake::opened(config)
                .is_ok_and(|opened| opened.as_ref().is_some_and(covers))
            {
                return true;
            }
            return adapter::confirmed(
                &config.scope,
                &config.project,
                source,
                generation_id,
                batch,
            )
            .unwrap_or(false);
        }
        let check = || -> Result<bool> {
            let journal = Journal::open(config)?;
            journal.read(|tx| {
                if release::active(tx)?.as_ref().is_some_and(covers) {
                    return Ok(true);
                }
                let path = generation(config, &pinned_generation(tx)?)?;
                let settings = Settings::server(&path, &config.scope)?;
                settings
                    .confirmed_batch(source, generation_id, batch)
                    .map_err(|e| e.to_string())
            })
        };
        check().unwrap_or(false)
    }

    fn publish_claimed(
        &self,
        sources: &[String],
        body: &[u8],
        id: &str,
        token: &str,
        recovering: bool,
    ) -> (u16, serde_json::Value) {
        self.attempt_claimed(sources, body, id, token, recovering)
            .unwrap_or_else(|_| (503, serde_json::json!(PublishReply::Unavailable)))
    }

    fn attempt_claimed(
        &self,
        sources: &[String],
        body: &[u8],
        id: &str,
        token: &str,
        recovering: bool,
    ) -> Result<(u16, serde_json::Value), DeferredDraft> {
        let reply = self.respond(sources, body, Some((id, token, recovering)))?;
        Ok((status(&reply), serde_json::json!(reply)))
    }

    fn publish(&self, sources: &[String], body: &[u8]) -> (u16, serde_json::Value) {
        let reply = self
            .respond(sources, body, None)
            .unwrap_or(PublishReply::Unavailable);
        (status(&reply), serde_json::json!(reply))
    }
}
