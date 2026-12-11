//! Bounded debug artifacts, with Cargo's profile locks held throughout pruning.
//! Release/install artifacts and un-hashed executable entry points are retained.
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions, TryLockError},
    io,
    path::{Path, PathBuf},
    time::SystemTime,
};

pub const BUDGET: u64 = 10 * 1024 * 1024 * 1024;

#[derive(Default)]
struct Unit {
    paths: Vec<PathBuf>,
    bytes: u64,
    newest: Option<SystemTime>,
}

fn inventory(path: &Path) -> io::Result<(u64, SystemTime)> {
    let meta = fs::symlink_metadata(path)?;
    // Refuse redirected caches before deleting anything. Never walk a link.
    if meta.file_type().is_symlink() {
        return Err(io::Error::other(format!(
            "cache contains symlink: {}",
            path.display()
        )));
    }
    let mut bytes = if meta.is_file() { meta.len() } else { 0 };
    let mut newest = if meta.is_dir() {
        SystemTime::UNIX_EPOCH
    } else {
        meta.modified()?
    };
    if meta.is_dir() {
        for entry in fs::read_dir(path)? {
            let (size, time) = inventory(&entry?.path())?;
            bytes += size;
            newest = newest.max(time);
        }
    }
    Ok((bytes, newest))
}

fn artifact_hash(name: &str) -> Option<&str> {
    let stem = name.split('.').next()?;
    let (_, hash) = stem.rsplit_once('-')?;
    (hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit())).then_some(hash)
}

fn add(units: &mut BTreeMap<String, Unit>, key: String, path: PathBuf) -> io::Result<()> {
    let (bytes, newest) = inventory(&path)?;
    let unit = units.entry(key).or_default();
    unit.paths.push(path);
    unit.bytes += bytes;
    unit.newest = Some(unit.newest.map_or(newest, |time| time.max(newest)));
    Ok(())
}

fn collect(profile: &Path, units: &mut BTreeMap<String, Unit>) -> io::Result<()> {
    for directory in [".fingerprint", "deps", "examples", "build", "incremental"] {
        let path = profile.join(directory);
        if !path.exists() {
            continue;
        }
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_string_lossy();
            // Preserve this running tool on Windows as well as Unix, and its
            // incremental cache. Other compilation units are independently evictable.
            if name.starts_with("typeql_dev-") {
                continue;
            }
            let key = if directory == "incremental" {
                format!("{}:incremental:{name}", profile.display())
            } else if let Some(hash) = artifact_hash(&name) {
                format!("{}:{hash}", profile.display())
            } else {
                // Keep current un-hashed example executables, just as we keep
                // debug/typeql-lsp. Hashed historical variants remain evictable.
                continue;
            };
            add(units, key, entry.path())?;
        }
    }
    Ok(())
}

/// Shared 10 GiB budget across the SDK's native debug directories. Cargo/rustc
/// use the same whole-file OS locks. If any compiler owns one, remove nothing.
pub fn prune(sdk: &Path) -> io::Result<()> {
    let profiles: Vec<_> = ["app", "core", "protocol"]
        .into_iter()
        .flat_map(|project| {
            ["debug", "full-debug"].map(|profile| sdk.join(project).join("target").join(profile))
        })
        .collect();
    prune_profiles(&profiles, BUDGET)
}

fn prune_profiles(profiles: &[PathBuf], budget: u64) -> io::Result<()> {
    let mut locks: Vec<File> = Vec::new();
    let mut existing = Vec::new();
    for profile in profiles {
        // Check every path component between SDK root and debug before opening
        // the lock, not just the final component.
        for path in profile.ancestors().take(3) {
            match fs::symlink_metadata(path) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    return Err(io::Error::other(format!(
                        "redirected cache: {}",
                        path.display()
                    )));
                }
                Ok(_) => (),
                Err(error) if error.kind() == io::ErrorKind::NotFound => (),
                Err(error) => return Err(error),
            }
        }
        if !profile.exists() {
            continue;
        }
        let lock_path = profile.join(".cargo-lock");
        if fs::symlink_metadata(&lock_path).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(io::Error::other("redirected Cargo lock"));
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?;
        match lock.try_lock() {
            Ok(()) => (),
            Err(TryLockError::WouldBlock) => {
                eprintln!("debug cache: active Cargo build; budget check deferred");
                return Ok(());
            }
            Err(TryLockError::Error(error)) => return Err(error),
        }
        locks.push(lock);
        existing.push(profile);
    }
    let mut total = 0;
    let mut units = BTreeMap::new();
    // Finish the entire inventory before deleting any artifact.
    for profile in &existing {
        total += inventory(profile)?.0;
        collect(profile, &mut units)?;
    }
    let before = total;
    let mut units: Vec<_> = units.into_values().collect();
    units.sort_by_key(|unit| unit.newest);
    for unit in units {
        if total <= budget {
            break;
        }
        // Remove fingerprint before its outputs, forcing Cargo to rebuild if
        // cleanup is interrupted. All paths belong to one artifact hash/unit.
        let mut paths = unit.paths;
        paths.sort_by_key(|path| !path.components().any(|c| c.as_os_str() == ".fingerprint"));
        for path in paths {
            if path.is_dir() {
                fs::remove_dir_all(path)?;
            } else {
                fs::remove_file(path)?;
            }
        }
        total = total.saturating_sub(unit.bytes);
    }
    if before > budget {
        eprintln!(
            "debug cache: {:.2} -> {:.2} GiB (budget {:.2} GiB)",
            before as f64 / 1073741824.0,
            total as f64 / 1073741824.0,
            budget as f64 / 1073741824.0
        );
    }
    if total > budget {
        return Err(io::Error::other("debug cache budget exceeded by retained executable entry points; remove unused examples explicitly"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn fixture() -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "typeql-build-cache-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&path).unwrap();
        path
    }
    fn file(path: &Path, size: usize, time: SystemTime) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![0; size]).unwrap();
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(time))
            .unwrap();
    }
    #[test]
    fn evicts_old_units_across_projects_and_keeps_recent_incremental_and_release() {
        let sdk = fixture();
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1000);
        let new = old + Duration::from_secs(1000);
        let app = sdk.join("app/target/debug");
        let core = sdk.join("core/target/debug");
        file(&app.join("deps/libold-1111111111111111.rlib"), 80, old);
        file(
            &app.join(".fingerprint/old-1111111111111111/lib-old"),
            0,
            old,
        );
        file(&core.join("deps/libnew-2222222222222222.rlib"), 60, new);
        file(&core.join("incremental/new-unit/cache.bin"), 20, new);
        file(&sdk.join("app/target/release/typeql-lsp"), 100, old);
        prune_profiles(&[app.clone(), core.clone()], 100).unwrap();
        assert!(!app.join("deps/libold-1111111111111111.rlib").exists());
        assert!(!app.join(".fingerprint/old-1111111111111111").exists());
        assert!(core.join("deps/libnew-2222222222222222.rlib").exists());
        assert!(core.join("incremental/new-unit/cache.bin").exists());
        assert!(sdk.join("app/target/release/typeql-lsp").exists());
        fs::remove_dir_all(sdk).unwrap();
    }
    #[test]
    fn busy_cargo_lock_removes_nothing() {
        let sdk = fixture();
        let profile = sdk.join("app/target/debug");
        file(
            &profile.join("deps/libold-1111111111111111.rlib"),
            100,
            SystemTime::now(),
        );
        let lock = File::create(profile.join(".cargo-lock")).unwrap();
        lock.lock().unwrap();
        prune_profiles(std::slice::from_ref(&profile), 1).unwrap();
        assert!(profile.join("deps/libold-1111111111111111.rlib").exists());
        drop(lock);
        fs::remove_dir_all(sdk).unwrap();
    }
    #[cfg(unix)]
    #[test]
    fn symlink_refusal_happens_before_any_deletion() {
        let sdk = fixture();
        let profile = sdk.join("app/target/debug");
        file(
            &profile.join("deps/libold-1111111111111111.rlib"),
            100,
            SystemTime::now(),
        );
        let outside = sdk.join("outside");
        file(&outside.join("keep"), 100, SystemTime::now());
        std::os::unix::fs::symlink(&outside, profile.join("incremental")).unwrap();
        assert!(prune_profiles(std::slice::from_ref(&profile), 1).is_err());
        assert!(outside.join("keep").exists());
        assert!(profile.join("deps/libold-1111111111111111.rlib").exists());
        fs::remove_dir_all(sdk).unwrap();
    }
}
