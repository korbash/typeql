use crate::saved::{CliRequest, SavedRequest};
use crate::{model_builder::ModelBuilder, workspace::Workspace};
use serde_json::Value;
use std::sync::Arc;
pub type Result<T> = std::result::Result<T, String>;
/// CLI transport handles; the workspace's saved executor evaluates requests.
pub struct Bridge {
    model: Arc<ModelBuilder>,
    client: String,
}
impl Drop for Bridge {
    fn drop(&mut self) {
        let _ = self.model.execute_saved(
            SavedRequest::Lua(CliRequest::Close {
                client: self.client.clone(),
            }),
            || false,
        );
    }
}
impl Bridge {
    pub fn new(workspace: &Workspace) -> Result<Self> {
        Ok(Self {
            model: ModelBuilder::shared(workspace.clone())?,
            client: uuid::Uuid::new_v4().to_string(),
        })
    }
    pub fn request(&mut self, request: Value) -> Result<Value> {
        self.model
            .execute_saved(
                SavedRequest::Lua(CliRequest::Request {
                    client: self.client.clone(),
                    request,
                }),
                || false,
            )?
            .wire()
    }
}
