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
use std::{
    collections::HashMap,
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

use typeql_protocol::refresh::{
    publish::{PublishReply, PublishRequest},
    *,
};

pub(crate) mod snowflake;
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
    families: Families,
    config: Config,
    resolve: Box<Resolve<'static>>,
}

// The mutex protects only admission. No database or model work runs under it.
#[derive(Default)]
pub(crate) struct Families {
    entries: Mutex<HashMap<String, Attempt>>,
    changed: Condvar,
}
enum Attempt {
    Running(u64),
    Unresolved(Instant),
}
impl Families {
    fn blocked(attempt: &Attempt, req: &PublishRequest, now: Instant) -> Option<PublishReply> {
        match attempt {
            Attempt::Unresolved(until) if now < *until => {
                Some(req.unresolved((*until - now).as_secs() + 1))
            }
            Attempt::Running(id) if *id < req.batch_id => Some(req.missing_predecessor()),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn elapse_timeout(&self, source: &str) {
        let mut entries = self.entries.lock().unwrap();
        let Some(Attempt::Unresolved(deadline)) = entries.get_mut(source) else {
            panic!("expected unresolved attempt")
        };
        *deadline = Instant::now();
    }

    fn check(&self, req: &PublishRequest) -> Option<PublishReply> {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&req.source)
            .and_then(|a| Self::blocked(a, req, Instant::now()))
    }

    pub(crate) fn run(
        &self,
        req: &PublishRequest,
        publish: impl FnOnce() -> PublishReply,
    ) -> PublishReply {
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        while let Some(attempt) = entries.get(&req.source) {
            if let Some(reply) = Self::blocked(attempt, req, Instant::now()) {
                return reply;
            }
            if !matches!(attempt, Attempt::Running(_)) {
                break;
            }
            entries = self
                .changed
                .wait(entries)
                .unwrap_or_else(|e| e.into_inner());
        }
        entries.insert(req.source.clone(), Attempt::Running(req.batch_id));
        drop(entries);
        let reply = publish();
        let mut entries = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if let PublishReply::PreviousAttemptUnresolved {
            retry_after_seconds,
            ..
        } = &reply
        {
            entries.insert(
                req.source.clone(),
                Attempt::Unresolved(Instant::now() + Duration::from_secs(*retry_after_seconds)),
            );
        } else {
            entries.remove(&req.source);
        }
        self.changed.notify_all();
        reply
    }
}

impl Publisher {
    pub fn new(config: Config) -> Self {
        Self {
            config,
            families: Families::default(),
            resolve: Box::new(release::model),
        }
    }

    fn publish_locked(&self, request: &PublishRequest) -> Result<PublishReply> {
        let config = &self.config;
        if config.profile != SchemaProfile::Sqlite {
            return Ok(PublishReply::Unavailable);
        }
        let journal = Journal::open(config)?;
        let Some(_admission) = journal.admit_increment()? else {
            return Ok(PublishReply::Unavailable);
        };
        // Hold a shared rollback-journal snapshot across planning. Independent
        // families can compile concurrently. Only SQLite's own write phase
        // needs an exclusive commit on the shared files.
        journal.read(|tx| {
            let mode: String = tx
                .query_row("PRAGMA journal_mode", [], |row| row.get(0))
                .map_err(|e| e.to_string())?;
            if !matches!(mode.as_str(), "delete" | "truncate" | "persist") {
                return Err("server: publication needs a rollback journal".into());
            }
            let generation_id = pinned_generation(tx)?;
            let path = generation(config, &generation_id)?;
            let settings = Settings::server(&path, &config.scope)?;
            if let Some(done) = settings.replay_batch(request).map_err(|e| e.to_string())? {
                return Ok(done);
            }
            if super::deploy::paused(tx)? {
                return Ok(PublishReply::Unavailable);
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
        attempt: Option<(&str, &str)>,
    ) -> PublishReply {
        let Some(request) = PublishRequest::parse(body) else {
            return PublishReply::Invalid;
        };
        if !sources.contains(&request.source) {
            return PublishReply::Forbidden;
        }
        self.families.run(&request, || {
            if self.config.profile == SchemaProfile::Snowflake {
                return snowflake::respond(
                    &self.config,
                    &*self.resolve,
                    &request,
                    super::snowflake::confirmed_bindings,
                    |delivery, planner| match attempt {
                        None => adapter::publish(&self.config.scope, delivery, planner),
                        Some((id, token)) => adapter::publish_claimed(
                            &self.config.scope,
                            delivery,
                            planner,
                            id,
                            token,
                        ),
                    },
                );
            }
            self.publish_locked(&request)
                .unwrap_or(PublishReply::Unavailable)
        })
    }

    fn predecessor(&self, request: &PublishRequest) -> Result<bool> {
        let config = &self.config;
        let id = request.batch_id - 1;
        if config.profile == SchemaProfile::Snowflake {
            return adapter::predecessor(&config.scope, &request.source, id)
                .map_err(|e| e.to_string());
        }
        Journal::open(config)?.read(|tx| {
            let path = generation(config, &pinned_generation(tx)?)?;
            Settings::server(&path, &config.scope)?
                .accepted(&request.source, id)
                .map_err(|e| e.to_string())
        })
    }
}

fn answer(reply: PublishReply) -> (u16, serde_json::Value) {
    (status(&reply), serde_json::json!(reply))
}

fn status(reply: &PublishReply) -> u16 {
    match reply {
        PublishReply::Published { .. } => 200,
        PublishReply::Invalid => 400,
        PublishReply::Forbidden => 403,
        PublishReply::Conflict | PublishReply::PredecessorNotAccepted { .. } => 409,
        PublishReply::PreviousAttemptUnresolved { .. } => 503,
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
    ) -> (u16, serde_json::Value) {
        answer(self.respond(sources, body, Some((id, token))))
    }

    fn preflight(
        &self,
        sources: &[String],
        body: &[u8],
        enqueue: bool,
    ) -> Option<(u16, serde_json::Value)> {
        let request = PublishRequest::parse(body)?;
        if !sources.contains(&request.source) {
            return None;
        }
        if let Some(reply) = self.families.check(&request) {
            return Some(answer(reply));
        }
        if enqueue && request.batch_id > 1 {
            match self.predecessor(&request) {
                Ok(true) => (),
                Ok(false) => return Some(answer(request.missing_predecessor())),
                Err(_) => return Some(answer(PublishReply::Unavailable)),
            }
        }
        None
    }

    fn publish(&self, sources: &[String], body: &[u8]) -> (u16, serde_json::Value) {
        answer(self.respond(sources, body, None))
    }
}
