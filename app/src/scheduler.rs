//! Saved module path lookup.
use std::path::PathBuf;
pub(crate) fn module_path(workspace: &crate::workspace::Workspace, name: &str) -> Option<PathBuf> {
    let name = name.replace('.', "/");
    [
        format!("lua/{name}.lua"),
        format!("lua/{name}/init.lua"),
        format!("{name}.lua"),
        format!("{name}/init.lua"),
    ]
    .into_iter()
    .map(|p| workspace.root.join(p))
    .find(|p| p.is_file())
}
