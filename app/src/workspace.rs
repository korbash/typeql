//! Resolve a user project independently of the SDK that runs it.
use serde::Deserialize;
#[path = "descriptor.rs"]
mod contract;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::Command,
};
use typeql_protocol::inputs::Stamp;

pub(crate) type SourceStamps = BTreeMap<PathBuf, Option<Stamp>>;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Descriptor {
    project: Option<PathBuf>,
    library: Option<PathBuf>,
    sdk: Option<serde_json::Value>,
    execution: Option<serde_json::Value>,
}
#[derive(Clone, Debug)]
pub struct Workspace {
    pub root: PathBuf,
    pub library: PathBuf,
}
#[derive(PartialEq, Eq)]
struct SelectionStamp(Vec<Option<FileStamp>>);

#[derive(PartialEq, Eq)]
struct FileStamp {
    size: u64,
    modified: std::time::SystemTime,
    #[cfg(unix)]
    file: (u64, u64, i64, i64),
}

impl SelectionStamp {
    fn read(workspace: &Workspace) -> Result<Self, String> {
        let mut files = Vec::new();
        for path in workspace.selection_paths() {
            let file = match fs::metadata(&path) {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    files.push(None);
                    continue;
                }
                Err(error) => return Err(format!("{}: {error}", path.display())),
            };
            #[cfg(unix)]
            use std::os::unix::fs::MetadataExt;
            files.push(Some(FileStamp {
                size: file.len(),
                modified: file
                    .modified()
                    .map_err(|error| format!("{}: {error}", path.display()))?,
                #[cfg(unix)]
                file: (file.dev(), file.ino(), file.ctime(), file.ctime_nsec()),
            }));
        }
        Ok(Self(files))
    }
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
    fn selection_paths(&self) -> [PathBuf; 5] {
        [
            self.root.join("typeql.json"),
            self.root.join("typeql.local.json"),
            self.root.join("typeql.lock"),
            self.library.join("sdk.json"),
            self.library.join("checksums.json"),
        ]
    }

    // The automatic watcher discovers model inputs only.
    pub(crate) fn is_saved_input(&self, path: &Path) -> bool {
        self.is_module(path)
            || path.parent() == Some(self.root.as_path())
                && self.selection_paths().iter().any(|config| config == path)
    }

    // The editor can explicitly save documents outside the model. Preserve
    // them on rediscovery too, excluding only non-descriptor root JSON.
    pub(crate) fn accepts_saved_document(&self, path: &Path) -> bool {
        path.parent() != Some(self.root.as_path())
            || path.extension().is_none_or(|ext| ext != "json")
            || self.is_saved_input(path)
    }

    pub(crate) fn project_path(&self, path: &Path) -> bool {
        let Ok(relative) = path.strip_prefix(&self.root) else {
            return false;
        };
        if self.library != self.root
            && self.library.starts_with(&self.root)
            && path.starts_with(&self.library)
        {
            return false;
        }
        if self.library == self.root
            && relative
                .strip_prefix("lua")
                .is_ok_and(crate::inputs::sdk_path)
        {
            return false;
        }
        !relative.components().any(|part| {
            matches!(
                part.as_os_str().to_str(),
                Some(".typeql" | ".git" | ".jj" | "target" | "node_modules" | ".angular")
            )
        })
    }

    fn is_module(&self, path: &Path) -> bool {
        path.extension().is_some_and(|ext| ext == "lua") && self.project_path(path)
    }

    pub(crate) fn module_name(&self, path: &Path) -> Option<String> {
        if !self.is_module(path) {
            return None;
        }
        let relative = path.strip_prefix(&self.root).ok()?;
        Some(typeql_protocol::lua::saved_module_name(
            &crate::platform::normalized(relative),
        ))
    }

    /// Reconcile membership and metadata before each request (§6.3), even
    /// when the watcher missed events. Unchanged modules need no byte reads.
    /// A partial list must never become evidence of a deletion.
    pub(crate) fn source_stamps(&self) -> Result<SourceStamps, String> {
        fn incomplete(path: &Path, error: std::io::Error) -> String {
            format!(
                "incomplete saved source scan at {}: {error}",
                path.display()
            )
        }
        typeql_core::interrupt::measure_source_inventory(|directories, entries| {
            let mut files = SourceStamps::new();
            let mut pending = vec![self.root.clone()];
            while let Some(directory) = pending.pop() {
                *directories += 1;
                let children = fs::read_dir(&directory).map_err(|e| incomplete(&directory, e))?;
                for entry in children {
                    *entries += 1;
                    let entry = entry.map_err(|e| incomplete(&directory, e))?;
                    let path = entry.path();
                    let kind = entry.file_type().map_err(|e| incomplete(&path, e))?;
                    if kind.is_dir() && self.project_path(&path) {
                        pending.push(path);
                    } else if kind.is_file() && self.is_module(&path) {
                        let stamp = Stamp::at(&path);
                        files.insert(path, stamp);
                    }
                }
            }
            Ok(files)
        })
    }

    pub fn load(root: &Path) -> Result<Self, String> {
        let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
        let mut root = absolute(&cwd, root);
        for _ in 0..8 {
            let mut config = descriptor(&root.join("typeql.json"))?;
            let local = descriptor(&root.join("typeql.local.json"))?;
            if local.sdk.is_some() {
                return Err(
                    "Declare the SDK dependency in typeql.json, not typeql.local.json".into(),
                );
            }
            if local.execution.is_some() {
                return Err(
                    "Declare execution in the project's typeql.json, not typeql.local.json".into(),
                );
            }
            config.project = local.project.or(config.project);
            config.library = local.library.or(config.library);
            if let Some(project) = config.project {
                if config.execution.is_some() {
                    return Err("execution must be declared in the resolved project's typeql.json, not in a redirect".into());
                }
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
                    root.join("lua/typeql/runtime/lsp_request.lua").exists(),
                    environment.as_deref(),
                    installed.as_deref(),
                )),
            );
            return Ok(Self { root, library });
        }
        Err("typeql.json project redirects form a cycle".into())
    }
    /// The `execution` section of the resolved project's `typeql.json`.
    /// Errors inside the section are left to the limits resolution, except a
    /// repeated key, which the parsed value no longer shows. The section is
    /// its exact JSON text.
    pub fn execution(&self) -> Result<Option<Box<serde_json::value::RawValue>>, String> {
        let path = self.root.join("typeql.json");
        let execution = descriptor(&path)?
            .execution
            .map(|section| {
                let serde_json::Value::String(text) = section else {
                    return Err("descriptor execution is not its JSON text".to_owned());
                };
                serde_json::value::RawValue::from_string(text).map_err(|e| e.to_string())
            })
            .transpose()?;
        if execution.is_some() {
            let source = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            if let Some(key) = contract::first_duplicate_key(&String::from_utf8_lossy(&source)) {
                return Err(format!(
                    "Повторная настройка {} (typeql.json)",
                    key.join(".")
                ));
            }
        }
        Ok(execution)
    }
    pub fn discover() -> Result<Self, String> {
        if let Some(root) = std::env::var_os("TYPEQL_ROOT") {
            return Self::load(Path::new(&root));
        }
        let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
        let root = cwd
            .ancestors()
            .find(|p| {
                p.join("typeql.json").is_file()
                    || p.join("lua/typeql/runtime/lsp_request.lua").is_file()
            })
            .unwrap_or(&cwd);
        Self::load(root)
    }

    pub const BUILD_REVISION: Option<&'static str> = option_env!("TYPEQL_EMBEDDED_SDK_REVISION");
    pub const BUILD_CHECKSUMS: Option<&'static str> = option_env!("TYPEQL_EMBEDDED_SDK_CHECKSUMS");

    pub fn verify(&self) -> Result<(), String> {
        use std::collections::HashSet;
        use std::sync::{Mutex, OnceLock};

        static LUA: OnceLock<Mutex<HashSet<(PathBuf, String)>>> = OnceLock::new();
        if let Some(revision) = self.verify_current_selection()? {
            let mut verified = LUA.get_or_init(Mutex::default).lock().unwrap();
            let key = (self.library.clone(), revision);
            if !verified.contains(&key) {
                Self::verify_assets(&self.library, "lua")?;
                verified.insert(key);
            }
        }
        Ok(())
    }

    /// Recheck the project selection if a descriptor or lock has changed.
    /// An unchanged editor request only stats these paths.
    pub(crate) fn verify_current_selection(&self) -> Result<Option<String>, String> {
        use std::collections::HashMap;
        use std::sync::{Mutex, OnceLock};

        type Cache = HashMap<(PathBuf, PathBuf), (SelectionStamp, Option<String>)>;
        static SELECTIONS: OnceLock<Mutex<Cache>> = OnceLock::new();
        let cache = SELECTIONS.get_or_init(Mutex::default);
        let paths = (self.root.clone(), self.library.clone());
        let stamp = SelectionStamp::read(self)?;
        if let Some((known, revision)) = cache.lock().unwrap().get(&paths) {
            if *known == stamp {
                return Ok(revision.clone());
            }
        }
        let revision = self.verify_selection(Self::BUILD_REVISION, Self::BUILD_CHECKSUMS)?;
        if SelectionStamp::read(self)? == stamp {
            cache
                .lock()
                .unwrap()
                .insert(paths, (stamp, revision.clone()));
        }
        Ok(revision)
    }

    fn verify_selection(
        &self,
        executable_revision: Option<&str>,
        checksum_digest: Option<&str>,
    ) -> Result<Option<String>, String> {
        let pinned = self.verify_manifest_lock()?;
        let (metadata, revision) = Self::sdk_metadata(
            &self.library.join("sdk.json"),
            executable_revision,
            checksum_digest,
        )?;
        let local = descriptor(&self.root.join("typeql.local.json"))?;
        if let Some(pinned) = pinned.filter(|_| local.library.is_none()) {
            if !pinned["revision"].is_string() {
                return Err("typeql.lock has no SDK revision; run typeql lock".into());
            }
            if pinned["version"] != metadata["version"]
                || pinned["revision"] != metadata["revision"]
            {
                return Err("Installed SDK does not match typeql.lock; install its pinned revision or select a development checkout in typeql.local.json".into());
            }
        }
        Ok(revision)
    }

    fn sdk_metadata(
        path: &Path,
        executable_revision: Option<&str>,
        checksum_digest: Option<&str>,
    ) -> Result<(serde_json::Value, Option<String>), String> {
        let bytes = fs::read(&path).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => format!("SDK manifest is missing: {}", path.display()),
            _ => format!("SDK manifest {}: {error}", path.display()),
        })?;
        let metadata: serde_json::Value = serde_json::from_slice(&bytes)
            .map_err(|error| format!("SDK manifest {}: {error}", path.display()))?;
        if metadata["version"] != env!("CARGO_PKG_VERSION")
            || metadata["abi"] != crate::lua_worker::ABI
        {
            return Err(
                "SDK executable, Lua and native resources must come from the same version".into(),
            );
        }
        let development = metadata["development"].as_bool().ok_or_else(|| {
            format!(
                "SDK manifest {} has no development flag; reinstall the complete package",
                path.display()
            )
        })?;

        if !development {
            let revision = metadata["revision"].as_str().ok_or_else(|| {
                format!(
                    "SDK manifest {} has no revision; reinstall the complete package",
                    path.display()
                )
            })?;
            if executable_revision != Some(revision) {
                return Err("SDK executable revision does not match sdk.json; reinstall the complete package".into());
            }
        }

        let library = path
            .parent()
            .ok_or("SDK manifest has no parent directory")?;
        if !development || library.join("checksums.json").is_file() {
            let sums = Self::checksums(library, checksum_digest)?;
            Self::check_asset(
                "sdk.json",
                &bytes,
                sums.get("sdk.json").ok_or("Missing sdk.json checksum")?,
            )?;
        }
        let revision = (!development).then(|| metadata["revision"].as_str().unwrap().to_owned());
        Ok((metadata, revision))
    }

    pub fn verify_executable() -> Result<(), String> {
        let executable = std::env::current_exe().map_err(|error| error.to_string())?;
        if let Some(manifest) = executable
            .parent()
            .and_then(Path::parent)
            .map(|root| root.join("sdk.json"))
            .filter(|path| path.is_file())
        {
            Self::sdk_metadata(&manifest, Self::BUILD_REVISION, Self::BUILD_CHECKSUMS)?;
        }
        Ok(())
    }

    fn checksums(
        library: &Path,
        digest: Option<&str>,
    ) -> Result<std::collections::BTreeMap<String, String>, String> {
        use sha2::{Digest, Sha256};
        let expected = digest
            .ok_or("SDK executable has no package checksum; reinstall the complete package")?;
        let bytes = fs::read(library.join("checksums.json"))
            .map_err(|error| format!("SDK checksums: {error}"))?;
        if format!("{:x}", Sha256::digest(&bytes)) != expected {
            return Err(
                "SDK checksums do not match the executable; reinstall the complete package".into(),
            );
        }
        serde_json::from_slice(&bytes).map_err(|error| format!("SDK checksums: {error}"))
    }

    fn check_asset(name: &str, bytes: &[u8], expected: &str) -> Result<(), String> {
        use sha2::{Digest, Sha256};
        if format!("{:x}", Sha256::digest(bytes)) != expected {
            return Err(format!(
                "SDK {name} checksum mismatch; reinstall the complete package"
            ));
        }
        Ok(())
    }

    pub(crate) fn verify_assets(library: &Path, tree: &str) -> Result<(), String> {
        Self::verify_asset_tree(library, tree, Self::BUILD_CHECKSUMS)
    }

    fn verify_asset_tree(library: &Path, tree: &str, digest: Option<&str>) -> Result<(), String> {
        for (name, expected) in Self::checksums(library, digest)? {
            let relative = Path::new(&name);
            if relative.is_absolute()
                || relative
                    .components()
                    .any(|part| !matches!(part, std::path::Component::Normal(_)))
            {
                return Err("Invalid path in SDK checksums".into());
            }
            if relative.starts_with(tree) {
                let bytes = fs::read(library.join(relative))
                    .map_err(|error| format!("SDK {name}: {error}"))?;
                Self::check_asset(&name, &bytes, &expected)?;
            }
        }
        Ok(())
    }

    fn desired_lock(&self) -> Result<Option<serde_json::Value>, String> {
        let Some(sdk) = descriptor(&self.root.join("typeql.json"))?.sdk else {
            return Ok(None);
        };
        Self::sdk_lock(&sdk).map(Some)
    }

    pub(crate) fn sdk_lock(sdk: &serde_json::Value) -> Result<serde_json::Value, String> {
        use sha2::{Digest, Sha256};
        // Fixed field order makes the digest independent of JSON formatting and key order.
        #[derive(serde::Serialize)]
        struct Requirement<'a> {
            source: &'a str,
            revision: &'a str,
            version: &'a str,
        }
        let field = |key: &str| {
            sdk[key]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| format!("typeql.lock requires a nonempty {key}"))
        };
        let requirement = Requirement {
            source: field("source")?,
            revision: field("revision")?,
            version: field("version")?,
        };
        // The v1 SDK package store addresses a full lower-case SHA-1.
        if requirement.revision.len() != 40
            || !requirement
                .revision
                .bytes()
                .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        {
            return Err(
                "typeql.lock requires a 40-character lowercase hexadecimal sdk revision".into(),
            );
        }
        let bytes = serde_json::to_vec(&requirement).map_err(|e| e.to_string())?;
        Ok(serde_json::json!({
            "lock_version": 1,
            "source": requirement.source,
            "revision": requirement.revision,
            "version": requirement.version,
            "manifest_sha256": format!("{:x}", Sha256::digest(bytes)),
        }))
    }
    fn verify_manifest_lock(&self) -> Result<Option<serde_json::Value>, String> {
        if let Some(expected) = self.desired_lock()? {
            self.check_lock(&expected)?;
            Ok(Some(expected))
        } else if self.root.join("typeql.lock").is_file() {
            let lock = self.read_lock()?;
            if lock.get("lock_version").is_some() {
                return Err(
                    "Generated typeql.lock requires an sdk declaration in typeql.json".into(),
                );
            }
            Ok(Some(lock))
        } else {
            Ok(None)
        }
    }
    fn read_lock(&self) -> Result<serde_json::Value, String> {
        let source = fs::read_to_string(self.root.join("typeql.lock"))
            .map_err(|e| format!("typeql.lock: {e}; run typeql lock"))?;
        Self::parse_lock(&source)
    }

    pub(crate) fn parse_lock(source: &str) -> Result<serde_json::Value, String> {
        let actual: serde_json::Value = serde_json::from_str(source)
            .map_err(|e| format!("typeql.lock: {e}; run typeql lock"))?;
        if !actual.is_object() || contract::first_duplicate_key(source).is_some() {
            return Err(
                "typeql.lock must be a single object with unique keys; run typeql lock".into(),
            );
        }
        Ok(actual)
    }
    fn check_lock(&self, expected: &serde_json::Value) -> Result<(), String> {
        if &self.read_lock()? != expected {
            return Err(
                "typeql.lock does not match the SDK dependency in typeql.json; run typeql lock"
                    .into(),
            );
        }
        Ok(())
    }
    pub fn lock(&self, check_only: bool) -> Result<serde_json::Value, String> {
        let expected = self
            .desired_lock()?
            .ok_or("Declare an sdk dependency in typeql.json before running typeql lock")?;
        if check_only {
            self.check_lock(&expected)?;
        } else {
            let mut bytes = serde_json::to_vec_pretty(&expected).map_err(|e| e.to_string())?;
            bytes.push(b'\n');
            let temporary = self
                .root
                .join(format!(".typeql-lock-{}.tmp", uuid::Uuid::new_v4()));
            let result = fs::write(&temporary, bytes)
                .and_then(|_| fs::rename(&temporary, self.root.join("typeql.lock")));
            if let Err(error) = result {
                let _ = fs::remove_file(temporary);
                return Err(format!("Cannot write typeql.lock: {error}"));
            }
        }
        Ok(expected)
    }
    pub fn configure(&self, command: &mut Command) {
        // A scan handoff belongs only to the owner that created it.
        command.env_remove("TYPEQL_INPUT_SNAPSHOT_FILE");
        command.env("TYPEQL_STORE_FILE", self.store_path());
        command
            .current_dir(&self.root)
            .env("PWD", crate::platform::normalized(&self.root))
            .env("TYPEQL_ROOT", crate::platform::normalized(&self.root))
            .env(
                "TYPEQL_LIBRARY_ROOT",
                crate::platform::normalized(&self.library),
            );
        command.env("TYPEQL_LSP_BIN", self.syntax_helper_path());
    }
    pub fn store_path(&self) -> PathBuf {
        let path = std::env::var_os("TYPEQL_STORE_FILE")
            .map(PathBuf::from)
            .unwrap_or_else(|| self.root.join(".typeql/model.redb"));
        if path.is_absolute() || path == Path::new(":memory:") {
            path
        } else {
            self.root.join(path)
        }
    }
    pub fn syntax_helper_path(&self) -> PathBuf {
        let helper = self
            .library
            .join(format!("bin/typeql{}", std::env::consts::EXE_SUFFIX));
        if helper.is_file() {
            return helper;
        }
        ["debug", "release"]
            .into_iter()
            .map(|profile| {
                self.library.join(format!(
                    "app/target/{profile}/typeql-lsp{}",
                    std::env::consts::EXE_SUFFIX
                ))
            })
            .find(|path| path.is_file())
            .unwrap_or(helper)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pinned_sdk_without_a_manifest_is_rejected_before_model_loading() {
        let root =
            std::env::temp_dir().join(format!("typeql-missing-sdk-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        fs::create_dir(root.join("installed")).unwrap();
        fs::write(
            root.join("typeql.json"),
            serde_json::json!({
                "library": "installed",
                "sdk": {
                    "source": "https://example.test/typeql",
                    "version": env!("CARGO_PKG_VERSION"),
                    "revision": "0123456789abcdef0123456789abcdef01234567"
                }
            })
            .to_string(),
        )
        .unwrap();
        fs::write(root.join("project.lua"), "error('model must not execute')").unwrap();
        let workspace = Workspace::load(&root).unwrap();
        workspace.lock(false).unwrap();
        let failure = crate::model_builder::ModelBuilder::owned(workspace.clone())
            .err()
            .expect("model owner started with an incomplete SDK");
        assert_eq!(
            failure,
            format!(
                "SDK manifest is missing: {}",
                workspace.library.join("sdk.json").display()
            )
        );
        assert!(!root.join(".typeql/model.redb").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn generated_lock_tracks_dependency_changes_even_with_a_local_override() {
        use serde_json::json;
        let root = std::env::temp_dir().join(format!("typeql-lock-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let mut config = json!({"sdk": {
            "source":"https://example.test/typeql", "version":"0.3.0",
            "revision":"0123456789abcdef0123456789abcdef01234567"
        }});
        fs::write(root.join("typeql.json"), config.to_string()).unwrap();
        fs::write(root.join("typeql.local.json"), r#"{"library":"."}"#).unwrap();
        fs::write(root.join("sdk.json"), include_bytes!("../../sdk.json")).unwrap();
        let workspace = Workspace::load(&root).unwrap();
        let missing = fs::read(root.join("typeql.lock")).unwrap_err();
        assert_eq!(
            workspace.verify().unwrap_err(),
            format!("typeql.lock: {missing}; run typeql lock")
        );
        let lock = workspace.lock(false).unwrap();
        let bytes = fs::read(root.join("typeql.lock")).unwrap();
        assert_eq!(lock["source"], config["sdk"]["source"]);
        workspace.verify().unwrap();
        // Project settings and JSON formatting do not change the dependency.
        fs::write(
            root.join("typeql.json"),
            serde_json::to_vec_pretty(&config).unwrap(),
        )
        .unwrap();
        workspace.lock(true).unwrap();
        assert_eq!(bytes, fs::read(root.join("typeql.lock")).unwrap());
        config["sdk"]["source"] = "https://other.test/typeql".into();
        fs::write(root.join("typeql.json"), config.to_string()).unwrap();
        assert_eq!(
            workspace.verify().unwrap_err(),
            "typeql.lock does not match the SDK dependency in typeql.json; run typeql lock"
        );
        assert_eq!(
            workspace.lock(true).unwrap_err(),
            "typeql.lock does not match the SDK dependency in typeql.json; run typeql lock"
        );
        assert_eq!(bytes, fs::read(root.join("typeql.lock")).unwrap());
        workspace.lock(false).unwrap();
        workspace.verify().unwrap();
        // Lockfile edits cannot supply a different dependency declaration.
        let mut tampered = workspace.lock(true).unwrap();
        tampered["revision"] = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into();
        fs::write(root.join("typeql.lock"), tampered.to_string()).unwrap();
        assert_eq!(
            workspace.verify().unwrap_err(),
            "typeql.lock does not match the SDK dependency in typeql.json; run typeql lock"
        );
        workspace.lock(false).unwrap();
        config.as_object_mut().unwrap().remove("sdk");
        fs::write(root.join("typeql.json"), config.to_string()).unwrap();
        assert_eq!(
            workspace.verify().unwrap_err(),
            "Generated typeql.lock requires an sdk declaration in typeql.json"
        );
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn generated_lock_accepts_reordered_json_but_never_ambiguous_pins() {
        use serde_json::json;
        let root = std::env::temp_dir().join(format!("typeql-pin-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let mut config = json!({"sdk": {
            "source":"https://example.test/typeql", "version":"0.3.0", "revision":"a".repeat(40)
        }});
        let manifest = root.join("typeql.json");
        let path = root.join("typeql.lock");
        fs::write(&manifest, config.to_string()).unwrap();
        let workspace = Workspace::load(&root).unwrap();
        let lock = workspace.lock(false).unwrap();
        let compact = format!(
            r#"{{"version":{},"source":{},"revision":{},"lock_version":1,"manifest_sha256":{}}}"#,
            lock["version"], lock["source"], lock["revision"], lock["manifest_sha256"]
        );
        fs::write(&path, &compact).unwrap();
        assert_eq!(workspace.lock(true).unwrap(), lock);
        assert_eq!(fs::read_to_string(&path).unwrap(), compact);
        for invalid in [
            format!("[{compact}]"),
            format!("{compact}{compact}"),
            compact.replacen('{', r#"{"revi\u0073ion":"shadowed","#, 1),
        ] {
            fs::write(&path, invalid).unwrap();
            assert!(workspace.lock(true).is_err());
        }
        for key in lock.as_object().unwrap().keys() {
            let mut invalid = lock.clone();
            invalid.as_object_mut().unwrap().remove(key);
            fs::write(&path, invalid.to_string()).unwrap();
            assert!(workspace.lock(true).is_err(), "missing {key}");
            invalid[key] = json!(false);
            fs::write(&path, invalid.to_string()).unwrap();
            assert!(workspace.lock(true).is_err(), "wrong {key}");
        }
        fs::write(&path, &compact).unwrap();
        for revision in ["A".repeat(40), "a".repeat(64)] {
            config["sdk"]["revision"] = revision.into();
            fs::write(&manifest, config.to_string()).unwrap();
            assert!(workspace.lock(false).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), compact);
        }
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn installed_package_rejects_corruption_and_wrong_pin() {
        use serde_json::json;
        use sha2::{Digest, Sha256};
        let root = std::env::temp_dir().join(format!("typeql-package-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("lua")).unwrap();
        fs::write(root.join("typeql.json"), r#"{"library":"."}"#).unwrap();
        fs::write(root.join("sdk.json"), json!({"version":env!("CARGO_PKG_VERSION"),"abi":crate::lua_worker::ABI,"development":false,"revision":"abc"}).to_string()).unwrap();
        fs::write(root.join("lua/model.lua"), b"original").unwrap();
        fs::write(
            root.join("checksums.json"),
            json!({
                "lua/model.lua": format!("{:x}", Sha256::digest(b"original")),
                "sdk.json": format!("{:x}", Sha256::digest(fs::read(root.join("sdk.json")).unwrap()))
            }).to_string(),
        )
        .unwrap();
        let workspace = Workspace::load(&root).unwrap();
        let original = fs::read(root.join("checksums.json")).unwrap();
        let digest = format!("{:x}", Sha256::digest(&original));
        workspace
            .verify_selection(Some("abc"), Some(&digest))
            .unwrap();
        let metadata_path = root.join("sdk.json");
        let metadata = fs::read(&metadata_path).unwrap();
        let mut changed: serde_json::Value = serde_json::from_slice(&metadata).unwrap();
        changed["configuration"] = json!({"execution":{"max_rows": 99999}});
        fs::write(&metadata_path, changed.to_string()).unwrap();
        assert_eq!(
            workspace
                .verify_selection(Some("abc"), Some(&digest))
                .unwrap_err(),
            "SDK sdk.json checksum mismatch; reinstall the complete package"
        );
        fs::write(&metadata_path, metadata).unwrap();
        fs::write(root.join("lua/model.lua"), b"other release").unwrap();
        let mut other: serde_json::Value = serde_json::from_slice(&original).unwrap();
        other["lua/model.lua"] = format!("{:x}", Sha256::digest(b"other release")).into();
        fs::write(root.join("checksums.json"), other.to_string()).unwrap();
        assert_eq!(
            workspace
                .verify_selection(Some("abc"), Some(&digest))
                .unwrap_err(),
            "SDK checksums do not match the executable; reinstall the complete package"
        );
        fs::write(root.join("lua/model.lua"), b"original").unwrap();
        fs::write(root.join("checksums.json"), original).unwrap();
        assert_eq!(
            workspace
                .verify_selection(Some("other"), Some(&digest))
                .unwrap_err(),
            "SDK executable revision does not match sdk.json; reinstall the complete package"
        );
        Workspace::verify_asset_tree(&root, "lua", Some(&digest)).unwrap();
        fs::write(root.join("lua/model.lua"), b"mixed version").unwrap();
        assert_eq!(
            Workspace::verify_asset_tree(&root, "lua", Some(&digest)).unwrap_err(),
            "SDK lua/model.lua checksum mismatch; reinstall the complete package"
        );
        fs::write(root.join("lua/model.lua"), b"original").unwrap();
        fs::write(
            root.join("typeql.lock"),
            json!({"version":env!("CARGO_PKG_VERSION"),"revision":"other"}).to_string(),
        )
        .unwrap();
        assert_eq!(
            workspace.verify_selection(Some("abc"), Some(&digest)).unwrap_err(),
            "Installed SDK does not match typeql.lock; install its pinned revision or select a development checkout in typeql.local.json"
        );
        fs::write(root.join("typeql.local.json"), r#"{"library":"."}"#).unwrap();
        workspace
            .verify_selection(Some("abc"), Some(&digest))
            .unwrap();
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn manifest_and_lock_without_their_keys_are_rejected() {
        use serde_json::json;
        let root = std::env::temp_dir().join(format!("typeql-keys-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("typeql.json"), r#"{"library":"."}"#).unwrap();
        fs::write(root.join("checksums.json"), "{}").unwrap();
        let workspace = Workspace::load(&root).unwrap();
        let manifest = workspace.library.join("sdk.json");
        let base = json!({"version":env!("CARGO_PKG_VERSION"),"abi":crate::lua_worker::ABI});
        let write_manifest = |fields: serde_json::Value| {
            let mut value = base.clone();
            value
                .as_object_mut()
                .unwrap()
                .extend(fields.as_object().unwrap().clone());
            fs::write(&manifest, value.to_string()).unwrap();
        };
        // Without the flag, checksum verification must not be skipped.
        write_manifest(json!({"revision":"abc"}));
        assert_eq!(
            workspace.verify_selection(Some("abc"), None).unwrap_err(),
            format!(
                "SDK manifest {} has no development flag; reinstall the complete package",
                manifest.display()
            )
        );
        write_manifest(json!({"development":false}));
        assert_eq!(
            workspace.verify_selection(Some("abc"), None).unwrap_err(),
            format!(
                "SDK manifest {} has no revision; reinstall the complete package",
                manifest.display()
            )
        );
        // An installed package and a lock without revisions must not match.
        write_manifest(json!({"development":false,"revision":"abc"}));
        use sha2::{Digest, Sha256};
        let checksums =
            json!({"sdk.json": format!("{:x}", Sha256::digest(fs::read(&manifest).unwrap()))})
                .to_string();
        fs::write(root.join("checksums.json"), &checksums).unwrap();
        let digest = format!("{:x}", Sha256::digest(checksums));
        fs::write(
            root.join("typeql.lock"),
            json!({"version":env!("CARGO_PKG_VERSION")}).to_string(),
        )
        .unwrap();
        assert_eq!(
            workspace
                .verify_selection(Some("abc"), Some(&digest))
                .unwrap_err(),
            "typeql.lock has no SDK revision; run typeql lock"
        );
        fs::write(
            root.join("typeql.lock"),
            json!({"version":env!("CARGO_PKG_VERSION"),"revision":"abc"}).to_string(),
        )
        .unwrap();
        workspace
            .verify_selection(Some("abc"), Some(&digest))
            .unwrap();
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn inventory_counts_unrelated_entries_and_skips_service_trees() {
        use typeql_core::interrupt::{WorkCounters, WorkKind};

        let root = std::env::temp_dir().join(format!("typeql-tree-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join(".typeql")).unwrap();
        fs::create_dir_all(root.join("other")).unwrap();
        fs::write(root.join(".typeql/ignored.lua"), "return true").unwrap();
        fs::write(root.join("model.lua"), "return true").unwrap();
        fs::write(root.join("other/notes.txt"), "not Lua").unwrap();
        let workspace = Workspace {
            root: root.clone(),
            library: root.join("sdk"),
        };
        let work = WorkCounters::default().with_timings();
        let _scope = work.enter();
        let first = workspace.source_stamps().unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(workspace.source_stamps().unwrap(), first);
        assert_eq!(work.count(WorkKind::SourceDirectories), 4);
        assert_eq!(work.count(WorkKind::SourceEntries), 8);
        assert_eq!(work.count(WorkKind::SavedHashReads), 0);
        assert_eq!(work.count(WorkKind::SavedSourceReads), 0);
        assert!(work.take_timings().contains_key("source_inventory"));
        fs::remove_dir_all(&root).unwrap();
        let failure = workspace.source_stamps().unwrap_err();
        assert!(failure.contains("incomplete saved source scan"));
        assert!(failure.contains(&root.display().to_string()));
    }

    #[test]
    fn explicit_saves_include_documents_outside_the_model() {
        let root = std::env::temp_dir();
        let workspace = Workspace {
            root: root.clone(),
            library: root.join("sdk"),
        };
        for name in ["watched.txt", ".typeql/view.lua", "sub/file.json"] {
            let path = root.join(name);
            assert!(!workspace.is_saved_input(&path));
            assert!(workspace.accepts_saved_document(&path));
        }
        assert!(workspace.accepts_saved_document(&root.join("typeql.json")));
        assert!(!workspace.accepts_saved_document(&root.join("result.json")));
    }

    #[test]
    fn only_project_descriptors_and_modules_are_saved_inputs() {
        let root = std::env::temp_dir();
        let mut workspace = Workspace {
            root: root.clone(),
            library: root.join("sdk"),
        };
        for name in [
            "typeql.json",
            "typeql.local.json",
            "typeql.lock",
            "sub/a.lua",
        ] {
            assert!(workspace.is_saved_input(&root.join(name)), "{name}");
        }
        for name in [
            "scope.json",
            "sub/typeql.json",
            "sdk.json",
            "checksums.json",
            "sdk/file.lua",
            ".typeql/file.lua",
        ] {
            assert!(!workspace.is_saved_input(&root.join(name)), "{name}");
        }
        workspace.library = root.clone();
        assert!(workspace.is_saved_input(&root.join("sdk.json")));
        assert!(workspace.is_saved_input(&root.join("checksums.json")));
        assert!(!workspace.is_saved_input(&root.join("lua/typeql/file.lua")));
    }
    #[test]
    fn model_discovery_excludes_a_nested_sdk_and_accepts_a_project_inside_an_sdk_tree() {
        let root = std::env::temp_dir().join(format!("typeql-discovery-{}", uuid::Uuid::new_v4()));
        let library = root.join("sdk");
        let project = library.join("fixtures");
        fs::create_dir_all(project.join(".typeql")).unwrap();
        fs::write(project.join("model.lua"), "return tq.Unit").unwrap();
        fs::write(project.join(".typeql/ignored.lua"), "error('service file')").unwrap();
        fs::write(root.join("top.lua"), "return tq.Unit").unwrap();
        assert_eq!(
            Workspace {
                root: root.clone(),
                library: library.clone()
            }
            .source_stamps()
            .unwrap()
            .into_keys()
            .collect::<Vec<_>>(),
            [root.join("top.lua")]
        );
        assert_eq!(
            Workspace {
                root: project.clone(),
                library
            }
            .source_stamps()
            .unwrap()
            .into_keys()
            .collect::<Vec<_>>(),
            [project.join("model.lua")]
        );
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn project_and_library_paths_are_relative_to_the_descriptor() {
        let root = std::env::temp_dir().join(format!("typeql-layout-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(root.join("customer")).unwrap();
        fs::create_dir_all(root.join("sdk")).unwrap();
        fs::write(root.join("typeql.json"), r#"{"project":"customer"}"#).unwrap();
        fs::write(root.join("customer/typeql.json"), r#"{"library":"../sdk"}"#).unwrap();
        let config = Workspace::load(&root).unwrap();
        assert_eq!(config.root, root.join("customer").canonicalize().unwrap());
        assert_eq!(config.library, root.join("sdk").canonicalize().unwrap());
        fs::write(
            root.join("customer/typeql.local.json"),
            r#"{"library":"../sdk"}"#,
        )
        .unwrap();
        assert_eq!(Workspace::load(&root).unwrap().library, config.library);
        fs::write(root.join("customer/typeql.local.json"), "{broken}").unwrap();
        assert_eq!(
            Workspace::load(&root).unwrap_err(),
            format!(
                "{}: key must be a string at line 1 column 2",
                root.join("customer/typeql.local.json").display()
            )
        );
        fs::remove_dir_all(root).unwrap();
    }
}
