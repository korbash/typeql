//! Resolve a user project independently of the SDK that runs it.
use serde::Deserialize;
#[path = "../../shared/descriptor.rs"]
mod contract;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Descriptor {
    project: Option<PathBuf>,
    library: Option<PathBuf>,
    entrypoint: Option<String>,
}
#[derive(Clone, Debug)]
pub struct Workspace {
    pub root: PathBuf,
    pub library: PathBuf,
    pub entrypoint: String,
}
fn absolute(root: &Path, path: &Path) -> PathBuf {
    let joined = crate::web::settings::resolve(root, path);
    joined.canonicalize().unwrap_or(joined)
}
fn descriptor(path: &Path) -> Result<Descriptor, String> {
    match fs::read(path) {
        Ok(bytes) => contract::parse(&String::from_utf8_lossy(&bytes))
            .and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))
            .map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Descriptor::default()),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}
impl Workspace {
    pub fn load(root: &Path) -> Result<Self, String> {
        let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
        let mut root = absolute(&cwd, root);
        for _ in 0..8 {
            let mut config = descriptor(&root.join("typeql.json"))?;
            let local = descriptor(&root.join("typeql.local.json"))?;
            config.project = local.project.or(config.project);
            config.library = local.library.or(config.library);
            config.entrypoint = local.entrypoint.or(config.entrypoint);
            if let Some(project) = config.project {
                root = absolute(&root, &project);
                continue;
            }
            let installed = std::env::current_exe()
                .ok()
                .and_then(|p| p.parent()?.parent().map(Path::to_owned))
                .filter(|p| p.join("sdk.json").is_file());
            let environment = std::env::var("TYPEQL_LIBRARY_ROOT").ok();
            let explicit = config
                .library
                .as_ref()
                .map(|p| p.to_string_lossy().into_owned());
            let installed = installed.map(|p| p.to_string_lossy().into_owned());
            let library = absolute(
                &root,
                Path::new(contract::library(
                    explicit.as_deref(),
                    root.join("scripts/typeql-lsp-worker.lua").exists(),
                    environment.as_deref(),
                    installed.as_deref(),
                )),
            );
            let entrypoint = config.entrypoint.unwrap_or_else(|| "project".into());
            if entrypoint.is_empty()
                || entrypoint.split('.').any(|part| {
                    part.is_empty() || !part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                })
            {
                return Err("entrypoint must be a Lua module name".into());
            }
            return Ok(Self {
                root,
                library,
                entrypoint,
            });
        }
        Err("typeql.json project redirects form a cycle".into())
    }
    pub fn discover() -> Result<Self, String> {
        if let Some(root) = std::env::var_os("TYPEQL_ROOT") {
            return Self::load(Path::new(&root));
        }
        let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
        let root = cwd
            .ancestors()
            .find(|p| {
                p.join("typeql.json").is_file() || p.join("scripts/typeql-lsp-worker.lua").is_file()
            })
            .unwrap_or(&cwd);
        Self::load(root)
    }
    pub fn verify(&self) -> Result<(), String> {
        let path = self.library.join("sdk.json");
        if !path.is_file() {
            return Ok(());
        } // compatibility with minimal test fixtures
        let metadata: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
        if metadata["version"] != env!("CARGO_PKG_VERSION") || metadata["abi"] != 1 {
            return Err(
                "SDK executable, Lua and native resources must come from the same version".into(),
            );
        }
        if metadata["development"] == false {
            use sha2::{Digest, Sha256};
            let sums: std::collections::BTreeMap<String, String> = serde_json::from_slice(
                &fs::read(self.library.join("checksums.json"))
                    .map_err(|e| format!("SDK checksums: {e}"))?,
            )
            .map_err(|e| format!("SDK checksums: {e}"))?;
            for (name, expected) in sums {
                let relative = Path::new(&name);
                if relative.is_absolute()
                    || relative
                        .components()
                        .any(|p| matches!(p, std::path::Component::ParentDir))
                {
                    return Err("Invalid path in SDK checksums".into());
                }
                let bytes = fs::read(self.library.join(relative))
                    .map_err(|e| format!("SDK {name}: {e}"))?;
                if format!("{:x}", Sha256::digest(bytes)) != expected {
                    return Err(format!(
                        "SDK {name} checksum mismatch; reinstall the complete package"
                    ));
                }
            }
        }
        let lock = self.root.join("typeql.lock");
        let local = descriptor(&self.root.join("typeql.local.json"))?;
        if lock.is_file() && local.library.is_none() {
            let pinned: serde_json::Value =
                serde_json::from_slice(&fs::read(lock).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?;
            if pinned["version"] != metadata["version"]
                || pinned["revision"] != metadata["revision"]
            {
                return Err("Installed SDK does not match typeql.lock; install its pinned revision or select a development checkout in typeql.local.json".into());
            }
        }
        Ok(())
    }
    pub fn configure(&self, command: &mut Command) {
        command
            .current_dir(&self.root)
            .env("PWD", crate::platform::normalized(&self.root))
            .env("TYPEQL_ROOT", crate::platform::normalized(&self.root))
            .env(
                "TYPEQL_LIBRARY_ROOT",
                crate::platform::normalized(&self.library),
            )
            .env("TYPEQL_PROJECT_MODULE", &self.entrypoint);
        // The Lua adapter and its native module always come from the same SDK.
        command.env(
            "TYPEQL_CORE_LIBRARY",
            crate::platform::normalized(&self.library.join(crate::platform::NATIVE_MODULE)),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn installed_package_rejects_corruption_and_wrong_pin() {
        use serde_json::json;
        use sha2::{Digest, Sha256};
        let root = std::env::temp_dir().join(format!("typeql-package-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("typeql.json"), r#"{"library":"."}"#).unwrap();
        fs::write(root.join("sdk.json"), json!({"version":env!("CARGO_PKG_VERSION"),"abi":1,"development":false,"revision":"abc"}).to_string()).unwrap();
        fs::write(root.join("model.lua"), b"original").unwrap();
        fs::write(
            root.join("checksums.json"),
            json!({"model.lua":format!("{:x}",Sha256::digest(b"original"))}).to_string(),
        )
        .unwrap();
        let workspace = Workspace::load(&root).unwrap();
        workspace.verify().unwrap();
        fs::write(root.join("model.lua"), b"mixed version").unwrap();
        assert!(workspace
            .verify()
            .unwrap_err()
            .contains("checksum mismatch"));
        fs::write(root.join("model.lua"), b"original").unwrap();
        fs::write(
            root.join("typeql.lock"),
            json!({"version":env!("CARGO_PKG_VERSION"),"revision":"other"}).to_string(),
        )
        .unwrap();
        assert!(workspace.verify().unwrap_err().contains("typeql.lock"));
        fs::write(root.join("typeql.local.json"), r#"{"library":"."}"#).unwrap();
        workspace.verify().unwrap();
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn project_and_library_paths_are_relative_to_the_descriptor() {
        let root = std::env::temp_dir().join(format!("typeql-layout-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("customer")).unwrap();
        fs::create_dir_all(root.join("sdk")).unwrap();
        fs::write(root.join("typeql.json"), r#"{"project":"customer"}"#).unwrap();
        fs::write(
            root.join("customer/typeql.json"),
            r#"{"library":"../sdk","entrypoint":"acme.model"}"#,
        )
        .unwrap();
        let config = Workspace::load(&root).unwrap();
        assert_eq!(config.root, root.join("customer").canonicalize().unwrap());
        assert_eq!(config.library, root.join("sdk").canonicalize().unwrap());
        assert_eq!(config.entrypoint, "acme.model");
        fs::write(
            root.join("customer/typeql.local.json"),
            r#"{"entrypoint":"local.model"}"#,
        )
        .unwrap();
        assert_eq!(Workspace::load(&root).unwrap().entrypoint, "local.model");
        fs::write(root.join("customer/typeql.local.json"), "{broken}").unwrap();
        assert!(Workspace::load(&root).is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
