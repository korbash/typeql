use super::settings::Settings;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::fs;

use typeql_frontend_assets::fingerprint;
#[cfg(test)]
pub use typeql_frontend_assets::frontend_revision;
pub fn frontend_is_current(root: &std::path::Path) -> Result<bool, String> {
    let settings = Settings::with_environment(root, std::collections::HashMap::new())
        .map_err(|e| e.to_string())?;
    typeql_frontend_assets::frontend_is_current_in(root, &settings.static_dir)
}
#[cfg(test)]
fn assets_ready(settings: &Settings) -> bool {
    typeql_frontend_assets::assets_ready(&settings.static_dir)
}
pub fn ensure_frontend(settings: &Settings) -> Result<(), String> {
    // A standalone, already built runtime has no Angular source package.
    if !settings.library.join("web/package.json").exists() {
        let manifest = settings.library.join("sdk.json");
        if manifest.is_file() {
            let metadata: serde_json::Value = serde_json::from_slice(
                &fs::read(&manifest).map_err(|error| format!("{}: {error}", manifest.display()))?,
            )
            .map_err(|error| format!("{}: {error}", manifest.display()))?;
            if metadata["development"] == false {
                crate::workspace::Workspace::verify_assets(&settings.library, "web")?;
            }
        }
        return settings
            .static_dir
            .join("index.html")
            .is_file()
            .then_some(())
            .ok_or_else(|| "Интерфейс не собран. Выполните make web-build.".into());
    }
    if typeql_frontend_assets::frontend_is_current_in(&settings.library, &settings.static_dir)? {
        return Ok(());
    }
    Err("Интерфейс отсутствует или устарел. В SDK выполните make web-build.".into())
}
pub fn service_revision(settings: &Settings) -> Result<String, String> {
    let mut hash = Sha256::new();
    hash.update(typeql_core::ENGINE_HASH);
    hash.update(env!("TYPEQL_APP_HASH"));
    hash.update(fingerprint(
        &settings.library,
        &[
            "web/dist/explorer/.typeql-build.json",
            "lua/typeql/runtime/lsp_request.lua",
        ],
    )?);
    hash.update(
        json!([
            settings.identity(),
            settings.port,
            settings.preview_dir,
            settings.read_scope,
            settings.snowflake_owner,
            settings.read_sqlite,
            settings.read_raw_sqlite,
            settings.library,
            settings.snowflake.account,
            settings.snowflake.user,
            settings.snowflake.database,
            settings.snowflake.schema,
            settings.snowflake.warehouse,
            settings.snowflake.role,
            settings.snowflake.private_key,
            settings.snowflake.passphrase,
            settings.execution.values()
        ])
        .to_string(),
    );
    Ok(format!("{:x}", hash.finalize()))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prebuilt_assets_need_no_node_and_detect_missing_or_changed_inputs() {
        let root = std::env::temp_dir().join(format!("typeql-freshness-{}", uuid::Uuid::new_v4()));
        let settings = Settings::with_environment(&root, std::collections::HashMap::new()).unwrap();
        fs::create_dir_all(&settings.static_dir).unwrap();
        fs::write(root.join("web/package.json"), "{}").unwrap();
        fs::write(
            settings.static_dir.join("index.html"),
            "<script src=\"main.js\"></script>",
        )
        .unwrap();
        fs::write(settings.static_dir.join("main.js"), "ready").unwrap();
        fs::write(
            root.join("web/dist/explorer/.typeql-build.json"),
            json!({"revision":frontend_revision(&root).unwrap()}).to_string(),
        )
        .unwrap();
        ensure_frontend(&settings).unwrap();
        assert!(assets_ready(&settings));
        let revision = frontend_revision(&root).unwrap();
        fs::write(root.join("web/package.json"), "{\"changed\":true}").unwrap();
        assert_ne!(frontend_revision(&root).unwrap(), revision);
        assert_eq!(
            ensure_frontend(&settings).unwrap_err(),
            "Интерфейс отсутствует или устарел. В SDK выполните make web-build."
        );
        assert!(!root.join("web/node_modules").exists());
        fs::remove_file(settings.static_dir.join("main.js")).unwrap();
        assert!(!assets_ready(&settings));
        fs::remove_dir_all(root).unwrap();
    }
}
