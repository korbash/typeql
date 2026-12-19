//! Shared installations consult the database on every execution, including
//! a repeat of an unchanged preview. The model owner only receives the pin.
use super::{code::worker_error, ApiError, ApiResult, App, DisplayRequest, QueryBackend};
use crate::saved::SavedRequest;
use serde_json::Value;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use typeql_protocol::{read_manifest::ReadManifest, refresh::SchemaProfile};

pub(super) mod sqlite;
#[cfg(test)]
mod tests;

/// Snowflake returns this set from its retained, validated release chain.
/// Only the current manifest can supply physical addresses to a query.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Releases {
    manifest: ReadManifest,
    predecessors: Vec<ReadManifest>,
}

pub(super) struct Pin {
    manifest: ReadManifest,
    sqlite: Option<rusqlite::Connection>,
}

impl App {
    pub(super) fn query_permit(&self) -> ApiResult<tokio::sync::OwnedSemaphorePermit> {
        self.queries
            .clone()
            .try_acquire_owned()
            .map_err(|_| ApiError::new(429, "Уже выполняются три запроса. Дождитесь результата."))
    }

    pub(super) async fn compile_release(
        &self,
        request: DisplayRequest,
        cancel: CancellationToken,
        backend: Arc<dyn QueryBackend>,
    ) -> ApiResult<(Value, Option<Pin>)> {
        let scope = self
            .settings
            .read_scope
            .clone()
            .ok_or_else(|| ApiError::new(503, "Missing read scope"))?;
        let (pin, predecessors) = if let Some(path) = self.settings.read_sqlite.clone() {
            let raw = self.settings.read_raw_sqlite.clone();
            let pin =
                tokio::task::spawn_blocking(move || sqlite::pin(&path, &scope, raw.as_deref()))
                    .await
                    .map_err(ApiError::internal)??;
            (pin, Vec::new())
        } else {
            let database = self.settings.snowflake.database.clone();
            self.sql_tasks
                .spawn(async move {
                    let value = backend.active_release(&scope, cancel).await?;
                    let Releases {
                        manifest,
                        predecessors,
                    } = serde_json::from_value(value).map_err(|_| {
                        ApiError::new(503, "Invalid release manifest; check SDK compatibility")
                    })?;
                    manifest
                        .validate(
                            &scope,
                            SchemaProfile::Snowflake,
                            typeql_core::ENGINE_HASH,
                            &database,
                        )
                        .map_err(|error| ApiError::new(503, error))?;
                    Ok::<_, ApiError>((
                        Pin {
                            manifest,
                            sqlite: None,
                        },
                        predecessors,
                    ))
                })
                .await
                .map_err(ApiError::internal)??
        };
        let mut available = pin.manifest.clone();
        if pin.sqlite.is_some() {
            available.bindings.retain(|b| {
                b.managed
                    || (self.settings.read_raw_sqlite.is_some()
                        && b.address.database.eq_ignore_ascii_case("raw"))
            });
        }
        let request = SavedRequest::CompileRelease {
            request: Box::new(request),
            manifest: Box::new(available),
            predecessors,
            database: self.settings.snowflake.database.clone(),
        };
        // Include the pin in the queue key as well as bypassing the core
        // physical plan pool. Two overlapping requests may see different heads.
        let key = self.request_key(&request)?;
        let manifest = pin.manifest.clone();
        let result = self
            .queue
            .run(key, move |contexts| {
                let reply = contexts
                    .workspace
                    .evaluate_saved(&contexts.settings.root, request)
                    .map_err(worker_error)?;
                let crate::saved::SavedReply::Compiled {
                    mut projection,
                    reads,
                    ..
                } = reply
                else {
                    return Err(ApiError::new(503, "Missing saved SQL plan"));
                };
                if manifest.profile == SchemaProfile::Snowflake {
                    let sql = projection["sql"]
                        .as_str()
                        .ok_or_else(|| ApiError::new(503, "Missing saved SQL"))?;
                    let expanded = crate::connectors::snowflake::inline::read_sql(
                        contexts.settings.snowflake_owner.as_deref(),
                        &manifest,
                        sql,
                        &reads,
                    )
                    .map_err(|e| ApiError::new(503, e))?;
                    projection["sql"] = Value::String(expanded);
                }
                Ok(projection)
            })
            .await?;
        Ok((result, Some(pin)))
    }
}

impl Pin {
    pub(super) async fn execute(
        self,
        backend: Arc<dyn QueryBackend>,
        database: String,
        preview: Value,
        parameters: Value,
        limit: usize,
        cancel: CancellationToken,
    ) -> ApiResult<Value> {
        let mut result = match self.sqlite {
            Some(db) => sqlite::execute(db, preview, parameters, limit, cancel).await?,
            None => {
                backend
                    .execute(database, preview, parameters, limit, cancel)
                    .await?
            }
        };
        result["release"] = self.manifest.release.into();
        result["commit"] = self.manifest.commit.into();
        Ok(result)
    }
}
