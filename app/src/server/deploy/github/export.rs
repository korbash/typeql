//! Fetch only immutable Git objects. Never check out a branch or run Git
//! hooks. No path, URL, credential or command comes from a PR description.
use super::{
    api::{Remote, INVALID},
    oid, Build, GitHub, Result,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::Deserialize;
use std::{collections::BTreeMap, fs, path::Path};

#[derive(Deserialize)]
struct Tree {
    sha: String,
    truncated: bool,
    tree: Vec<Entry>,
}
#[derive(Deserialize)]
struct Entry {
    path: String,
    mode: String,
    sha: String,
    #[serde(rename = "type")]
    kind: String,
}
#[derive(Deserialize)]
struct Blob {
    sha: String,
    encoding: String,
    content: String,
}

fn path_allowed(path: &str) -> bool {
    !path.contains(['\\', ':'])
        && path.split('/').all(|part| {
            !part.is_empty()
                && !part.chars().any(char::is_control)
                && !matches!(
                    part.to_ascii_lowercase().as_str(),
                    "." | ".." | ".git" | ".jj" | ".typeql"
                )
        })
}

pub(super) fn digest(bytes: &[u8]) -> String {
    let mut sha = openssl::sha::Sha1::new();
    sha.update(format!("blob {}\0", bytes.len()).as_bytes());
    sha.update(bytes);
    sha.finish().iter().map(|b| format!("{b:02x}")).collect()
}

const DISK: &str = "deploy adapter: GitHub export unavailable";

fn verified_lock(bytes: &[u8]) -> Option<serde_json::Value> {
    if bytes.len() > 16384 {
        return None;
    }
    crate::workspace::sdk_lock::verified(std::str::from_utf8(bytes).ok()?, false).ok()
}

// Match the external exporter's documented SDK relocation before TypeQL
// fingerprints the project. The Git objects and blob cache remain byte-exact.
fn server_descriptor(
    bytes: Vec<u8>,
    executable: impl FnOnce() -> Result<std::path::PathBuf>,
) -> Result<Vec<u8>> {
    use serde_json::value::{to_raw_value, RawValue};
    let bad = "deploy: invalid typeql.json";
    let mut fields: BTreeMap<String, &RawValue> =
        serde_json::from_slice(&bytes).map_err(|_| bad)?;
    let Some(library) = fields.get("library") else {
        return Ok(bytes);
    };
    if serde_json::from_str::<String>(library.get())
        .ok()
        .as_deref()
        != Some(".typeql/sdk-main")
    {
        return Ok(bytes);
    }
    let binary = executable()?;
    let package = binary
        .parent()
        .and_then(Path::parent)
        .filter(|p| p.is_absolute() && p.join("sdk.json").is_file())
        .ok_or("deploy: GitHub export requires an installed server SDK")?;
    // Keep every other value (including the raw execution limits) intact.
    let path = to_raw_value(package).map_err(|_| bad)?;
    fields.insert("library".into(), &path);
    serde_json::to_vec(&fields).map_err(|_| bad.into())
}
impl<A: Remote> GitHub<'_, A> {
    pub(super) fn export(&self, commit: &str, tree: &str) -> Result<Build> {
        let dir = self.config.repository.parent().ok_or(DISK)?;
        let tmp = dir.join(format!(".github-export-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&tmp).map_err(|_| DISK)?;
        let result = (|| {
            self.populate(tree, &tmp, dir)?;
            let build = crate::release::attest(&tmp, commit, self.config)?;
            let dest = dir.join(&build.tree);
            if fs::rename(&tmp, &dest).is_err() && crate::release::tree_digest(&dest)? != build.tree
            {
                return Err(DISK.into());
            }
            Ok(build)
        })();
        let _ = fs::remove_dir_all(&tmp);
        result
    }

    // Only the root lock blob is needed to choose the next server image.
    // The old server must not try to parse a project in the new syntax.
    // None means bad project data. An unverified object or transport
    // failure remains an error for the whole scan.
    pub(super) fn model_lock(&self, tree: &str) -> Result<Option<serde_json::Value>> {
        let root: Tree = self.api.get(&format!("git/trees/{}", oid(tree)?))?;
        if root.truncated || root.sha != tree {
            return Err(INVALID.into());
        }
        let mut locks = root.tree.iter().filter(|e| e.path == "typeql.lock");
        let Some(entry) = locks.next() else {
            return Ok(None);
        };
        if locks.next().is_some() || entry.kind != "blob" || entry.mode != "100644" {
            return Ok(None);
        }
        let sha = oid(&entry.sha)?;
        let blob: Blob = self.api.get(&format!("git/blobs/{sha}"))?;
        if blob.sha != sha || blob.encoding != "base64" {
            return Err(INVALID.into());
        }
        if blob.content.len() > 32768 {
            return Ok(None);
        }
        let bytes = STANDARD
            .decode(blob.content.replace(['\r', '\n'], ""))
            .map_err(|_| INVALID)?;
        if digest(&bytes) != sha {
            return Err(INVALID.into());
        }
        Ok(verified_lock(&bytes))
    }

    fn populate(&self, tree: &str, tmp: &Path, dir: &Path) -> Result<()> {
        let response: Tree = self
            .api
            .get(&format!("git/trees/{}?recursive=1", oid(tree)?))?;
        if response.truncated || response.sha != tree {
            return Err(INVALID.into());
        }
        let cache = dir.join(".github-blobs");
        fs::create_dir_all(&cache).map_err(|_| DISK)?;
        let mut budget = 256usize * 1024 * 1024;
        for entry in response.tree {
            if !path_allowed(&entry.path) {
                return Err("deploy: unsupported export path".into());
            }
            if entry.kind == "tree" && entry.mode == "040000" {
                continue;
            }
            if entry.kind != "blob" || !matches!(entry.mode.as_str(), "100644" | "100755") {
                return Err("deploy: GitHub export requires regular files".into());
            }
            let sha = oid(&entry.sha)?;
            let cached = cache.join(sha);
            let bytes = match fs::read(&cached) {
                Ok(data) if digest(&data) == sha => data,
                _ => {
                    let blob: Blob = self.api.get(&format!("git/blobs/{sha}"))?;
                    let bytes = STANDARD
                        .decode(blob.content.replace(['\r', '\n'], ""))
                        .map_err(|_| INVALID)?;
                    if blob.sha != sha || blob.encoding != "base64" || digest(&bytes) != sha {
                        return Err(INVALID.into());
                    }
                    super::state::atomic(&cached, &bytes)?;
                    bytes
                }
            };
            budget = budget
                .checked_sub(bytes.len())
                .ok_or("deploy: project exceeds export limit")?;
            let bytes = if entry.path == "typeql.json" {
                server_descriptor(bytes, || std::env::current_exe().map_err(|_| DISK.into()))?
            } else {
                bytes
            };
            let dest = tmp.join(entry.path);
            fs::create_dir_all(dest.parent().ok_or(DISK)?).map_err(|_| DISK)?;
            use std::io::Write;
            fs::File::create_new(dest)
                .and_then(|mut f| f.write_all(&bytes))
                .map_err(|_| DISK)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_complete_unambiguous_lock_selects_a_release() {
        let cases = include_str!("../../../../../tools/typeql-dev/sdk-lock-cases.tsv");
        for line in cases.lines() {
            let (kind, source) = line.split_once('\t').unwrap();
            assert_eq!(
                verified_lock(source.as_bytes()).is_some(),
                kind == "v1",
                "{line}"
            );
        }
    }

    #[test]
    fn relocate_only_the_ignored_local_sdk_and_preserve_the_pin_and_raw_limits() {
        use crate::workspace::Workspace;
        let root = std::env::temp_dir().join(format!("tq-export-{}", uuid::Uuid::new_v4()));
        let package = root.join("installed");
        let project = root.join("project");
        fs::create_dir_all(&package).unwrap();
        fs::create_dir(&project).unwrap();
        let descriptor = project.join("typeql.json");
        let bytes = br#"{"library":".typeql/sdk-main","sdk":{"source":"https://example.test/sdk","revision":"0123456789abcdef0123456789abcdef01234567","version":"0.3.0"},"execution":{"request_timeout_seconds":1e400}}"#.to_vec();
        fs::write(&descriptor, &bytes).unwrap();
        let lock = Workspace::load(&project).unwrap().lock(false).unwrap();
        let binary = || Ok(package.join("bin/typeql-server"));
        assert!(server_descriptor(bytes.clone(), binary).is_err());
        fs::write(package.join("sdk.json"), "{}").unwrap();
        let export = server_descriptor(bytes.clone(), binary).unwrap();
        assert!(std::str::from_utf8(&export).unwrap().contains("1e400"));
        assert_eq!(export, server_descriptor(bytes, binary).unwrap());
        fs::write(&descriptor, &export).unwrap();
        let resolved = Workspace::load(&project).unwrap();
        assert_eq!(resolved.library, package.canonicalize().unwrap());
        assert_eq!(resolved.lock(true).unwrap(), lock);
        assert_eq!(
            server_descriptor(export.clone(), || unreachable!()).unwrap(),
            export
        );
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn only_regular_project_paths() {
        for name in [
            "..",
            "/tmp/x",
            "a//b",
            "a/../b",
            "x/.GIT/y",
            r"a\b",
            "C:/tmp",
            ".typeql/sdk",
            "x/./a",
        ] {
            assert!(!path_allowed(name), "{name}");
        }
        assert!(path_allowed("reports/model.lua"));
        assert_eq!(digest(b""), "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391");
    }
}
