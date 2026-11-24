use crate::{protocol::Explorer, workspace::Workspace, workspace_owner::Client};
use std::path::Path;
pub fn start(root: &Path) -> Result<Explorer, String> {
    let settings = super::settings::Settings::load(root).map_err(|e| e.message)?;
    super::freshness::ensure_frontend(&settings)?;
    let client = Client::connect(&Workspace::load(&settings.root)?)?;
    serde_json::from_value(client.call(
        "explorer",
        serde_json::json!({"environment": crate::workspace_owner::explorer_environment()}),
    )?)
    .map_err(|e| e.to_string())
}
