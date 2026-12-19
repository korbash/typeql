//! Shared source fingerprint and prebuilt Angular asset validation.
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};
fn visit(path: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    if !path.exists() {
        return Ok(());
    }
    if path.is_dir() {
        for entry in fs::read_dir(path).map_err(|e| e.to_string())? {
            visit(&entry.map_err(|e| e.to_string())?.path(), files)?;
        }
    } else {
        files.push(path.to_owned());
    }
    Ok(())
}
pub fn fingerprint(root: &Path, paths: &[&str]) -> Result<String, String> {
    let mut files = Vec::new();
    for path in paths {
        visit(&root.join(path), &mut files)?;
    }
    // The same built Angular assets can move between hosts. Hash normalized
    // relative names in string order, independently of OS path separators.
    let mut files: Vec<_> = files
        .into_iter()
        .map(|file| {
            let relative = file
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            (relative, file)
        })
        .collect();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hash = Sha256::new();
    for (relative, file) in files {
        hash.update(relative.as_bytes());
        hash.update([0]);
        hash.update(fs::read(file).map_err(|e| e.to_string())?);
        hash.update([0]);
    }
    Ok(format!("{:x}", hash.finalize()))
}
// The Angular builder reads the same manifest. Installed SDKs only need
// the compiled list and the built assets.
fn inputs() -> Result<std::collections::BTreeMap<&'static str, Vec<&'static str>>, String> {
    serde_json::from_str(include_str!("../inputs.json")).map_err(|e| e.to_string())
}
pub fn frontend_revision(root: &Path) -> Result<String, String> {
    let mut inputs = inputs()?;
    let mut paths = inputs.remove("sources").ok_or("Missing frontend sources")?;
    paths.extend(
        inputs
            .remove("dependencies")
            .ok_or("Missing frontend dependencies")?,
    );
    fingerprint(root, &paths)
}
pub fn stamp(root: &Path) -> Value {
    fs::read(root.join("web/dist/explorer/.typeql-build.json"))
        .ok()
        .and_then(|s| serde_json::from_slice(&s).ok())
        .unwrap_or(Value::Null)
}
pub fn assets_ready(static_dir: &Path) -> bool {
    let Ok(html) = fs::read_to_string(static_dir.join("index.html")) else {
        return false;
    };
    if !regex::Regex::new(r#"<script\b[^>]*\bsrc=""#)
        .unwrap()
        .is_match(&html)
    {
        return false;
    }
    let asset = regex::Regex::new(r#"<(?:script|link)\b[^>]*\b(?:src|href)="([^"]+)""#).unwrap();
    let ready = asset.captures_iter(&html).all(|m| {
        let path = &m[1];
        path.starts_with("http:")
            || path.starts_with("https:")
            || path.starts_with("data:")
            || static_dir.join(path.trim_start_matches('/')).is_file()
    });
    ready
}
pub fn frontend_is_current(root: &Path) -> Result<bool, String> {
    frontend_is_current_in(root, &root.join("web/dist/explorer/browser"))
}
pub fn frontend_is_current_in(root: &Path, static_dir: &Path) -> Result<bool, String> {
    Ok(
        stamp(root)["revision"].as_str() == Some(frontend_revision(root)?.as_str())
            && assets_ready(static_dir),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    fn temp_root() -> PathBuf {
        std::env::temp_dir().join(format!(
            "typeql-assets-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }
    #[test]
    fn frontend_inputs_match_shared_trees() {
        let cases: Value = serde_json::from_str(include_str!("../fixtures.json")).unwrap();
        for case in cases.as_array().unwrap() {
            let root = temp_root();
            for (file, contents) in case["files"].as_object().unwrap() {
                let path = root.join(file);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, contents.as_str().unwrap()).unwrap();
            }
            assert_eq!(
                case["revision"],
                frontend_revision(&root).unwrap(),
                "{}",
                case["name"]
            );
            assert_eq!(
                case["dependencies"],
                fingerprint(&root, &inputs().unwrap()["dependencies"]).unwrap(),
                "{}",
                case["name"]
            );
            fs::remove_dir_all(root).unwrap();
        }
    }
    #[test]
    fn freshness_requires_matching_inputs_and_complete_assets() {
        let root = temp_root();
        let assets = root.join("web/dist/explorer/browser");
        fs::create_dir_all(&assets).unwrap();
        fs::write(root.join("web/package.json"), "{}").unwrap();
        fs::write(
            assets.join("index.html"),
            r#"<script src="main.js"></script><link href="https://example.com/style.css">"#,
        )
        .unwrap();
        fs::write(assets.join("main.js"), "ready").unwrap();
        assert!(!frontend_is_current(&root).unwrap());
        fs::write(
            root.join("web/dist/explorer/.typeql-build.json"),
            serde_json::json!({"revision":frontend_revision(&root).unwrap()}).to_string(),
        )
        .unwrap();
        assert!(frontend_is_current(&root).unwrap());
        fs::remove_file(assets.join("main.js")).unwrap();
        assert!(!frontend_is_current(&root).unwrap());
        fs::write(assets.join("main.js"), "ready").unwrap();
        fs::write(root.join("web/package.json"), "changed").unwrap();
        assert!(!frontend_is_current(&root).unwrap());
        fs::remove_dir_all(root).unwrap();
    }
}
