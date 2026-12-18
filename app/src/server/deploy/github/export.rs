//! Fetch only immutable Git objects. Never check out a branch or run Git
//! hooks. No path, URL, credential or command comes from a PR description.
use super::{
    api::{Remote, INVALID},
    oid, Build, GitHub, Result,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::Deserialize;
use std::{fs, path::Path};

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

fn digest(bytes: &[u8]) -> String {
    let mut sha = openssl::sha::Sha1::new();
    sha.update(format!("blob {}\0", bytes.len()).as_bytes());
    sha.update(bytes);
    sha.finish().iter().map(|b| format!("{b:02x}")).collect()
}

const DISK: &str = "deploy adapter: GitHub export unavailable";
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
