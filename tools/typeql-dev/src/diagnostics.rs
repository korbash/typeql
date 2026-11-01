//! Best-effort retention of failed-test artifacts; build caches are never touched.
use std::{
    fs, io,
    path::Path,
    time::{Duration, SystemTime},
};
const RECENT: Duration = Duration::from_secs(600);
const AGE: Duration = Duration::from_secs(3 * 86400);
const BUDGET: u64 = 1024 * 1024 * 1024;

// Include descendants: a long-running test may still write inside an old directory.
fn inventory(path: &Path) -> io::Result<(u64, SystemTime)> {
    let meta = fs::symlink_metadata(path)?;
    let mut result = (meta.len(), meta.modified()?);
    if meta.is_dir() {
        for entry in fs::read_dir(path)? {
            let (size, modified) = inventory(&entry?.path())?;
            result.0 = result.0.saturating_add(size);
            result.1 = result.1.max(modified);
        }
    }
    Ok(result)
}
pub fn prune() {
    if let Err(error) = retain(&std::env::temp_dir(), SystemTime::now(), BUDGET) {
        eprintln!("warning: temporary artifact cleanup: {error}");
    }
}
pub fn retain(root: &Path, now: SystemTime, budget: u64) -> io::Result<()> {
    let mut entries = Vec::new();
    for entry in fs::read_dir(root)? {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                eprintln!("warning: {e}");
                continue;
            }
        };
        if !entry.file_name().to_string_lossy().starts_with("typeql-") {
            continue;
        }
        match inventory(&entry.path()) {
            Ok((size, modified)) => entries.push((entry.path(), size, modified)),
            Err(e) => eprintln!("warning: {}: {e}", entry.path().display()),
        }
    }
    entries.sort_by_key(|e| e.2);
    let mut total: u64 = entries.iter().map(|e| e.1).sum();
    for (path, size, modified) in entries {
        let age = now.duration_since(modified).unwrap_or_default();
        if age < RECENT || (age < AGE && total <= budget) {
            continue;
        }
        // symlink_metadata prevents following a root symlink during deletion too.
        let result = fs::symlink_metadata(&path).and_then(|m| {
            if m.is_dir() {
                fs::remove_dir_all(&path)
            } else {
                fs::remove_file(&path)
            }
        });
        match result {
            Ok(()) => total = total.saturating_sub(size),
            Err(e) => eprintln!("warning: cannot remove {}: {e}", path.display()),
        }
    }
    Ok(())
}
