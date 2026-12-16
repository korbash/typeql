//! Loader request boundary. Only a pinned server-owned build may supply the
//! plans used to validate raw rows. No user-provided SQL, paths or schemas.
use super::{
    generation, pinned_generation, refresh_sqlite::Settings, BatchPublisher, Build, Config,
    Journal, Result,
};
use crate::{cli::refresh::saved_plan, model_builder::ModelBuilder, release};
use std::sync::Arc;

use typeql_protocol::refresh::{
    publish::{PublishReply, PublishRequest},
    *,
};

#[cfg(test)]
mod tests;

type Resolve = dyn Fn(&Config, &Build) -> Result<Arc<ModelBuilder>> + Send + Sync;

pub struct Publisher {
    config: Config,
    resolve: Box<Resolve>,
}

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
                (None, None) if request.batch_id == 1 && request.kind == BatchKind::Snapshot => (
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
                    |cut| {
                        let mut bind = candidate.request.clone();
                        bind.discovery = Some(cut);
                        let bound = saved_plan(&model, &bind, false)?;
                        let pinned = (self.resolve)(config, &build)?;
                        if release::request(config, &pinned, None)? != manifest {
                            return Err("server: changed release contract".into());
                        }
                        Ok(bound)
                    },
                )
                .map_err(|e| e.to_string())
        })
    }

    fn respond(&self, sources: &[String], body: &[u8]) -> PublishReply {
        let Some(request) = PublishRequest::parse(body) else {
            return PublishReply::Invalid;
        };
        if !sources.contains(&request.source) {
            return PublishReply::Forbidden;
        }
        self.publish_locked(&request)
            .unwrap_or(PublishReply::Unavailable)
    }
}

impl BatchPublisher for Publisher {
    fn publish(&self, sources: &[String], body: &[u8]) -> (u16, serde_json::Value) {
        let reply = self.respond(sources, body);
        let status = match &reply {
            PublishReply::Published { .. } => 200,
            PublishReply::Invalid => 400,
            PublishReply::Forbidden => 403,
            PublishReply::Conflict => 409,
            PublishReply::Rejected { .. } => 422,
            PublishReply::Unavailable => 503,
        };
        (status, serde_json::json!(reply))
    }
}
