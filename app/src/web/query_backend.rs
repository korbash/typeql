//! Explorer read access is independent of data checks and refresh writers.
use super::{execution::ExecutionLimits, ApiError, ApiResult};
use serde_json::Value;
use std::{future::Future, pin::Pin, sync::Arc};
use tokio_util::sync::CancellationToken;

pub type BackendFuture<'a> = Pin<Box<dyn Future<Output = ApiResult<Value>> + Send + 'a>>;

pub trait QueryBackend: Send + Sync {
    fn can_refresh(&self) -> bool {
        false
    }
    /// Build a replacement locally, without running a query or changing the profile.
    fn refreshed(&self, _limits: &ExecutionLimits) -> ApiResult<Arc<dyn QueryBackend>> {
        Err(ApiError::new(409, "Обновление подключения недоступно"))
    }
    fn databases(&self) -> ApiResult<Value>;
    fn active_release<'a>(
        &'a self,
        _scope: &'a typeql_protocol::refresh::AccessScope,
        _cancel: CancellationToken,
    ) -> BackendFuture<'a> {
        Box::pin(async { Err(super::ApiError::new(503, "Release metadata unavailable")) })
    }
    fn execute<'a>(
        &'a self,
        database: String,
        preview: Value,
        parameters: Value,
        limit: usize,
        cancel: CancellationToken,
    ) -> BackendFuture<'a>;
}
