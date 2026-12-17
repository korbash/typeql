//! Revision-keyed local store of SDK packages built by the merge gate.
//!
//! Layout (root: `TYPEQL_SDK_STORE`, else `$XDG_DATA_HOME/typeql/sdk`, else
//! `~/.local/share/typeql/sdk`):
//!
//! ```text
//! install.sh             consumer installer; needs no cargo or npm
//! main -> <revision>     last promoted revision (atomic symlink)
//! consumers              typeql.lock paths registered by install.sh
//! .staging/<revision>/   packaged by a successful gate, not yet on main
//! <revision>/            immutable promoted entry
//!   store.json  SHA256SUMS  sdk/{bin,lua,web,editors,sdk.json,checksums.json}
//! ```
//!
//! The gate packages its own artifacts into `.staging` without rebuilding
//! them. Only `promote`, run after the queue has moved `main`, renames the
//! entry into place, so a revision directory always names a commit that
//! became `main`.
use super::{walk, write_package, Result};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    env, fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// Environment variable naming the exact commit being gated.
pub const STAGE_REVISION: &str = "TYPEQL_SDK_STAGE_REVISION";
const DEFAULT_KEEP: usize = 5;
const INSTALLER: &str = include_str!("../sdk-install.sh");
const USAGE: &str = "usage: typeql-dev sdk stage <revision> | promote <revision> [--keep N] | prune [--keep N] | verify <revision> | list";

pub fn run(sdk: &Path, args: &[String]) -> Result<()> {
    let root = root()?;
    let keep = keep_option(args)?;
    match args.first().map(String::as_str) {
        // Packages an already built release without running the gate, for a
        // revision integrated by explicit instruction.
        Some("stage") => stage(sdk, revision_arg(args)?),
        Some("promote") => promote(&root, revision_arg(args)?, keep),
        Some("prune") => prune(&root, keep),
        Some("verify") => {
            let revision = revision_arg(args)?;
            verify(&root.join(revision), revision)?;
            println!("{revision}: ok");
            Ok(())
        }
        Some("list") => list(&root),
        _ => Err(USAGE.into()),
    }
}

fn root() -> Result<PathBuf> {
    if let Some(path) = env::var_os("TYPEQL_SDK_STORE") {
        return Ok(PathBuf::from(path));
    }
    if let Some(path) = env::var_os("XDG_DATA_HOME").filter(|p| !p.is_empty()) {
        return Ok(PathBuf::from(path).join("typeql/sdk"));
    }
    let home = env::var_os("HOME").ok_or("HOME is not set; set TYPEQL_SDK_STORE")?;
    Ok(PathBuf::from(home).join(".local/share/typeql/sdk"))
}

fn keep_option(args: &[String]) -> Result<usize> {
    match args.iter().position(|a| a == "--keep") {
        None => Ok(DEFAULT_KEEP),
        Some(i) => Ok(args
            .get(i + 1)
            .and_then(|v| v.parse().ok())
            .filter(|&n: &usize| n >= 1)
            .ok_or("--keep needs a positive integer")?),
    }
}

fn revision_arg(args: &[String]) -> Result<&str> {
    let revision = args.get(1).ok_or(USAGE)?;
    check_revision(revision)?;
    Ok(revision)
}

pub(crate) fn check_revision(revision: &str) -> Result<()> {
    if revision.len() == 40
        && revision
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        Ok(())
    } else {
        Err(format!("expected a full 40-character lowercase commit id, got {revision:?}").into())
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn sha256(path: &Path) -> Result<String> {
    Ok(format!("{:x}", Sha256::digest(fs::read(path)?)))
}

fn same_bytes(a: &Path, b: &Path) -> Result<()> {
    if fs::read(a).map_err(|e| format!("{}: {e}", a.display()))?
        != fs::read(b).map_err(|e| format!("{}: {e}", b.display()))?
    {
        return Err(format!(
            "{} differs from {}; the gate artifacts are inconsistent",
            a.display(),
            b.display()
        )
        .into());
    }
    Ok(())
}

/// Writes `content` to `path` through a temporary file and rename.
fn write_atomic(path: &Path, content: &[u8]) -> Result<()> {
    let temporary = path.with_extension(format!("tmp-{}", std::process::id()));
    fs::write(&temporary, content)?;
    fs::rename(&temporary, path).inspect_err(|_| {
        let _ = fs::remove_file(&temporary);
    })?;
    Ok(())
}

#[cfg(unix)]
fn set_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))?;
    Ok(())
}
#[cfg(not(unix))]
fn set_executable(_: &Path) -> Result<()> {
    Ok(())
}

fn write_installer(path: &Path) -> Result<()> {
    write_atomic(path, INSTALLER.as_bytes())?;
    set_executable(path)
}

/// `sha256sum -c` compatible listing of every file under `entry/sdk`.
fn sums(entry: &Path) -> Result<String> {
    let sdk = entry.join("sdk");
    let mut files = vec![];
    walk(&sdk, &mut files)?;
    let mut lines = BTreeSet::new();
    for path in files {
        let relative = path
            .strip_prefix(entry)?
            .to_string_lossy()
            .replace('\\', "/");
        lines.insert(format!("{}  {relative}\n", sha256(&path)?));
    }
    Ok(lines.into_iter().collect())
}

/// Packages the artifacts the gate has just built for `revision` into
/// `.staging/<revision>`. Builds nothing and refuses artifacts that do not
/// match the gate's own build outputs.
pub fn stage(sdk: &Path, revision: &str) -> Result<()> {
    check_revision(revision)?;
    let exe = env::consts::EXE_SUFFIX;
    for (target, installed) in crate::RELEASE_BINARIES {
        same_bytes(
            &sdk.join(format!("app/target/release/{target}{exe}")),
            &sdk.join(format!("bin/{installed}{exe}")),
        )?;
    }
    same_bytes(
        &sdk.join("editors/zed/target/wasm32-wasip2/release/typeql_zed.wasm"),
        &sdk.join("editors/zed/extension.wasm"),
    )?;
    if !typeql_frontend_assets::frontend_is_current(sdk)? {
        return Err("web/dist/explorer is not current for these sources".into());
    }
    let root = root()?;
    let staging = root.join(".staging");
    fs::create_dir_all(&staging)?;
    let temporary = staging.join(format!(".tmp-{revision}-{}", std::process::id()));
    if temporary.exists() {
        fs::remove_dir_all(&temporary)?;
    }
    let result = (|| -> Result<()> {
        write_package(sdk, &temporary.join("sdk"), revision)?;
        fs::write(temporary.join("SHA256SUMS"), sums(&temporary)?)?;
        let metadata = serde_json::json!({
            "revision": revision,
            "platform": format!("{}-{}", env::consts::OS, env::consts::ARCH),
            "staged_at": now(),
        });
        fs::write(
            temporary.join("store.json"),
            serde_json::to_vec_pretty(&metadata)?,
        )?;
        let target = staging.join(revision);
        if target.exists() {
            // A previous gate attempt of the same commit; contents are equivalent.
            fs::remove_dir_all(&target)?;
        }
        fs::rename(&temporary, &target)?;
        write_installer(&root.join("install.sh"))?;
        eprintln!("sdk store: staged {}", target.display());
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&temporary);
    }
    result
}

/// Checks that `entry` holds exactly the files listed in its SHA256SUMS with
/// matching digests, and that the package is stamped with `revision`.
fn verify(entry: &Path, revision: &str) -> Result<()> {
    let listed = fs::read_to_string(entry.join("SHA256SUMS"))
        .map_err(|e| format!("{}: {e}", entry.join("SHA256SUMS").display()))?;
    if sums(entry)? != listed {
        return Err(format!("{}: files do not match SHA256SUMS", entry.display()).into());
    }
    let metadata: serde_json::Value =
        serde_json::from_slice(&fs::read(entry.join("sdk/sdk.json"))?)?;
    if metadata["revision"] != revision {
        return Err(format!(
            "{}: sdk.json revision {} is not {revision}",
            entry.display(),
            metadata["revision"]
        )
        .into());
    }
    Ok(())
}

/// Moves a staged revision into the store after the queue has moved `main`
/// to it, points `main` at it and prunes old revisions.
fn promote(root: &Path, revision: &str, keep: usize) -> Result<()> {
    let entry = root.join(revision);
    if !entry.exists() {
        let staged = root.join(".staging").join(revision);
        if !staged.is_dir() {
            return Err(format!(
                "revision {revision} was not staged by a gate in {}",
                root.join(".staging").display()
            )
            .into());
        }
        verify(&staged, revision)?;
        let path = staged.join("store.json");
        let mut metadata: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
        metadata["promoted_at"] = serde_json::json!(now());
        fs::write(&path, serde_json::to_vec_pretty(&metadata)?)?;
        fs::rename(&staged, &entry)?;
    }
    point_main(root, revision)?;
    write_installer(&root.join("install.sh"))?;
    eprintln!("sdk store: {revision} is main");
    prune(root, keep)
}

#[cfg(unix)]
fn point_main(root: &Path, revision: &str) -> Result<()> {
    let temporary = root.join(format!(".main-tmp-{}", std::process::id()));
    let _ = fs::remove_file(&temporary);
    std::os::unix::fs::symlink(revision, &temporary)?;
    fs::rename(&temporary, root.join("main"))?;
    Ok(())
}
#[cfg(not(unix))]
fn point_main(root: &Path, revision: &str) -> Result<()> {
    write_atomic(&root.join("main"), revision.as_bytes())
}

fn main_revision(root: &Path) -> Option<String> {
    let main = root.join("main");
    fs::read_link(&main)
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
        .or_else(|| fs::read_to_string(&main).ok())
        .map(|s| s.trim().to_owned())
}

fn promoted(root: &Path) -> Result<Vec<(u64, String)>> {
    let mut revisions = vec![];
    if !root.is_dir() {
        return Ok(revisions);
    }
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if check_revision(&name).is_err() || !entry.file_type()?.is_dir() {
            continue;
        }
        let at = fs::read(entry.path().join("store.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .and_then(|m| m["promoted_at"].as_u64())
            .unwrap_or(0);
        revisions.push((at, name));
    }
    revisions.sort_by(|a, b| b.cmp(a));
    Ok(revisions)
}

/// Revisions pinned by the typeql.lock files that install.sh registered.
fn pinned(root: &Path) -> BTreeSet<String> {
    let Ok(list) = fs::read_to_string(root.join("consumers")) else {
        return BTreeSet::new();
    };
    list.lines()
        .filter_map(|line| fs::read(line.trim()).ok())
        .filter_map(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .filter_map(|lock| lock["revision"].as_str().map(str::to_owned))
        .collect()
}

fn remove_entry(path: &Path) -> Result<()> {
    // Rename first so an interrupted removal never leaves a partial entry
    // under a revision name.
    let trash = path.with_file_name(format!(
        ".trash-{}-{}",
        path.file_name().unwrap().to_string_lossy(),
        std::process::id()
    ));
    fs::rename(path, &trash)?;
    fs::remove_dir_all(&trash)?;
    eprintln!("sdk store: removed {}", path.display());
    Ok(())
}

/// Keeps `main`, the `keep` most recently promoted revisions and every
/// revision pinned by a registered consumer lock.
fn prune(root: &Path, keep: usize) -> Result<()> {
    let mut retained = pinned(root);
    retained.extend(main_revision(root));
    let revisions = promoted(root)?;
    retained.extend(revisions.iter().take(keep).map(|(_, r)| r.clone()));
    for (_, revision) in &revisions {
        if !retained.contains(revision) {
            remove_entry(&root.join(revision))?;
        }
    }
    // Staged entries whose submit never reached main, and interrupted work.
    let day = 86_400;
    for directory in [root.to_path_buf(), root.join(".staging")] {
        let Ok(entries) = fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let stale = entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|m| m.elapsed().ok())
                .is_some_and(|age| age.as_secs() > day);
            let leftover = name.starts_with(".tmp-") || name.starts_with(".trash-");
            let staged = directory.ends_with(".staging") && check_revision(&name).is_ok();
            if stale && (leftover || staged) && entry.file_type().is_ok_and(|t| t.is_dir()) {
                remove_entry(&entry.path())?;
            }
        }
    }
    Ok(())
}

fn list(root: &Path) -> Result<()> {
    let main = main_revision(root);
    let pinned = pinned(root);
    for (_, revision) in promoted(root)? {
        let mut tags = vec![];
        if main.as_deref() == Some(revision.as_str()) {
            tags.push("main");
        }
        if pinned.contains(&revision) {
            tags.push("pinned");
        }
        println!("{revision} {}", tags.join(","));
    }
    if let Ok(entries) = fs::read_dir(root.join(".staging")) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if check_revision(&name).is_ok() {
                println!("{name} staged");
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(root: &Path, revision: &str, at: u64) {
        let path = root.join(revision);
        fs::create_dir_all(path.join("sdk")).unwrap();
        fs::write(
            path.join("sdk/sdk.json"),
            serde_json::to_vec(&serde_json::json!({ "revision": revision })).unwrap(),
        )
        .unwrap();
        fs::write(path.join("SHA256SUMS"), sums(&path).unwrap()).unwrap();
        fs::write(
            path.join("store.json"),
            serde_json::to_vec(&serde_json::json!({ "promoted_at": at })).unwrap(),
        )
        .unwrap();
    }

    fn scratch(name: &str) -> PathBuf {
        let root = env::temp_dir().join(format!("typeql-sdk-store-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn revisions_must_be_full_commit_ids() {
        assert!(check_revision(&"a".repeat(40)).is_ok());
        assert!(check_revision("main").is_err());
        assert!(check_revision(&"A".repeat(40)).is_err());
        assert!(check_revision(&"a".repeat(12)).is_err());
    }

    #[test]
    fn promote_moves_a_verified_staged_entry_and_points_main() {
        let root = scratch("promote");
        let revision = "1".repeat(40);
        fs::create_dir_all(root.join(".staging")).unwrap();
        entry(&root.join(".staging"), &revision, 0);
        promote(&root, &revision, 5).unwrap();
        assert!(root.join(&revision).join("sdk/sdk.json").is_file());
        assert!(!root.join(".staging").join(&revision).exists());
        assert_eq!(main_revision(&root).as_deref(), Some(revision.as_str()));
        verify(&root.join(&revision), &revision).unwrap();
        // Promotion is idempotent for an existing immutable entry.
        promote(&root, &revision, 5).unwrap();
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn promote_rejects_unstaged_and_tampered_entries() {
        let root = scratch("tamper");
        let revision = "2".repeat(40);
        assert!(promote(&root, &revision, 5).is_err());
        fs::create_dir_all(root.join(".staging")).unwrap();
        entry(&root.join(".staging"), &revision, 0);
        fs::write(root.join(".staging").join(&revision).join("sdk/extra"), "x").unwrap();
        assert!(promote(&root, &revision, 5).is_err());
        assert!(!root.join(&revision).exists());
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn prune_keeps_recent_main_and_pinned_revisions() {
        let root = scratch("prune");
        let revisions: Vec<String> = (0..6).map(|i| format!("{i}").repeat(40)).collect();
        for (i, revision) in revisions.iter().enumerate() {
            entry(&root, revision, i as u64 + 1);
        }
        let lock = root.join("consumer.lock");
        fs::write(
            &lock,
            serde_json::to_vec(&serde_json::json!({ "revision": revisions[0] })).unwrap(),
        )
        .unwrap();
        fs::write(
            root.join("consumers"),
            format!("{}\n/missing/typeql.lock\n", lock.display()),
        )
        .unwrap();
        point_main(&root, &revisions[1]).unwrap();
        prune(&root, 2).unwrap();
        let left: BTreeSet<_> = promoted(&root)
            .unwrap()
            .into_iter()
            .map(|(_, r)| r)
            .collect();
        let expected: BTreeSet<_> = [0, 1, 4, 5].iter().map(|&i| revisions[i].clone()).collect();
        assert_eq!(left, expected);
        fs::remove_dir_all(&root).unwrap();
    }
}
