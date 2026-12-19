//! One input inventory and bounded, parallel content scan for SDK owners.
//! This module is also compiled by the application: parent and native owners
//! exchange hashes, never a second copy of source contents.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::{Duration, Instant, SystemTime},
};

pub const THREADS: usize = 4;

fn check_cancelled(cancel: Option<&AtomicBool>) -> Result<(), String> {
    if cancel.is_some_and(|cancel| cancel.load(Ordering::Acquire)) {
        Err("input scan cancelled".into())
    } else {
        Ok(())
    }
}

fn absent(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory | io::ErrorKind::IsADirectory
    )
}

fn optional<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if absent(&error) => Ok(None),
        Err(error) => Err(error),
    }
}

fn input_metadata(path: &Path, root: Option<&Path>) -> io::Result<Option<fs::Metadata>> {
    if path.extension().is_none_or(|ext| ext != "lua") {
        return optional(fs::metadata(path)).map(|metadata| metadata.filter(|m| !m.is_dir()));
    }
    if let Some(root) = root.filter(|root| !root.as_os_str().is_empty() && path.starts_with(root)) {
        for parent in path.ancestors().skip(1).take_while(|parent| *parent != root) {
            if !optional(fs::symlink_metadata(parent))?.is_some_and(|meta| meta.is_dir()) {
                return Ok(None);
            }
        }
    }
    optional(fs::symlink_metadata(path)).map(|metadata| metadata.filter(fs::Metadata::is_file))
}

pub fn open_input(path: &Path, root: Option<&Path>) -> io::Result<Option<fs::File>> {
    if input_metadata(path, root)?.is_none() {
        return Ok(None);
    }
    optional(fs::File::open(path))
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    identity: (u64, u64, i64, i64),
}
impl Stamp {
    fn metadata(m: &fs::Metadata) -> Self {
        Self {
            len: m.len(),
            modified: m.modified().ok(),
            #[cfg(unix)]
            identity: {
                use std::os::unix::fs::MetadataExt;
                (m.dev(), m.ino(), m.ctime(), m.ctime_nsec())
            },
        }
    }
    pub fn at(path: &Path) -> Option<Self> {
        fs::metadata(path).ok().map(|m| Self::metadata(&m))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct File {
    pub stamp: Option<Stamp>,
    pub hash: Option<String>,
    #[serde(default)]
    pub semantic_hash: Option<String>,
}
impl File {
    pub fn unchanged(&self, path: &Path) -> bool {
        self.unchanged_in(path, None)
    }
    pub fn unchanged_in(&self, path: &Path, root: Option<&Path>) -> bool {
        match input_metadata(path, root) {
            Ok(Some(metadata)) => self.stamp.as_ref() == Some(&Stamp::metadata(&metadata)),
            Ok(None) => self.stamp.is_none() && self.hash.is_none(),
            Err(_) => false,
        }
    }
    pub fn read(path: &Path, root: Option<&Path>) -> Result<Self, String> {
        Self::read_cancellable(path, root, None, None)
    }
    fn read_cancellable(path: &Path, root: Option<&Path>, cancel: Option<&AtomicBool>, previous: Option<&Self>) -> Result<Self, String> {
        check_cancelled(cancel)?;
        let Some(mut input) = open_input(path, root).map_err(|e| format!("{}: {e}", path.display()))? else {
            return Ok(Self { stamp: None, hash: None, semantic_hash: None });
        };
        let before = Stamp::metadata(&input.metadata().map_err(|e| e.to_string())?);
        let mut hash = Sha256::new();
        let mut source = path
            .extension()
            .is_some_and(|ext| ext == "lua")
            .then(Vec::new);
        let mut buffer = [0u8; 64 * 1024];
        loop {
            check_cancelled(cancel)?;
            let n = input
                .read(&mut buffer)
                .map_err(|e| format!("{}: {e}", path.display()))?;
            if n == 0 {
                break;
            }
            hash.update(&buffer[..n]);
            if let Some(source) = source.as_mut() {
                source.extend_from_slice(&buffer[..n]);
            }
        }
        if input_metadata(path, root).ok().flatten().map(|m| Stamp::metadata(&m)).as_ref() != Some(&before)
            || Stamp::metadata(&input.metadata().map_err(|e| e.to_string())?) != before
        {
            return Err(format!(
                "source changed during input scan: {}",
                path.display()
            ));
        }
        let hash = format!("{:x}", hash.finalize());
        let semantic_hash = previous
            .filter(|file| file.hash.as_ref() == Some(&hash))
            .and_then(|file| file.semantic_hash.clone())
            .or_else(|| {
                source.and_then(|s| String::from_utf8(s).ok())
                    .map(|s| crate::lua::fingerprint(&s))
            });
        Ok(Self { stamp: Some(before), hash: Some(hash), semantic_hash })
    }
}

/// Relative to the selected library's lua directory. A checkout can
/// contain both the SDK and ordinary model modules under this directory.
pub fn sdk_path(relative: &Path) -> bool {
    relative.starts_with("typeql") || relative == Path::new("typeql.lua")
}

/// Only the SDK is precompiled and retained for the life of a Lua worker.
/// Prune other directories before visiting their files.
pub fn sdk_sources(library: &Path) -> Result<Vec<PathBuf>, String> {
    let lua = library.join("lua");
    let mut files = Vec::new();
    inventory(&lua, &lua, 1, &mut files, true)?;
    Ok(files.into_iter().map(|(_, _, path)| path).collect())
}

fn inventory(
    path: &Path,
    base: &Path,
    group: u8,
    entries: &mut Vec<(u8, PathBuf, PathBuf)>,
    sdk_only: bool,
) -> Result<(), String> {
    if !sdk_only && !path.is_dir() {
        return Ok(());
    }
    let mut children = fs::read_dir(path)
        .map_err(|e| format!("{}: {e}", path.display()))?
        .collect::<std::io::Result<Vec<_>>>()
        .map_err(|e| e.to_string())?;
    children.sort_by_key(|entry| entry.file_name());
    for entry in children {
        let name = entry.file_name();
        if matches!(
            name.to_str(),
            Some(".git" | ".jj" | ".typeql" | "node_modules" | ".angular")
        ) || name == "target" && path.join("Cargo.toml").is_file()
        {
            continue;
        }
        let child = entry.path();
        if sdk_only && !sdk_path(child.strip_prefix(base).map_err(|e| e.to_string())?) {
            continue;
        }
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        if kind.is_dir() {
            inventory(&child, base, group, entries, sdk_only)?;
        } else if kind.is_file() && child.extension().is_some_and(|ext| ext == "lua") {
            entries.push((
                group,
                child
                    .strip_prefix(base)
                    .map_err(|e| e.to_string())?
                    .to_owned(),
                child,
            ));
        }
    }
    Ok(())
}

fn paths(root: &Path, library: Option<&Path>) -> Result<Vec<(u8, PathBuf, PathBuf)>, String> {
    let mut result = Vec::new();
    inventory(root, root, 0, &mut result, false)?;
    if let Some(library) = library {
        let lua = library.join("lua");
        inventory(&lua, &lua, 1, &mut result, false)?;
    }
    Ok(result)
}

/// Cheap owner-generation checks. These are never proof of model freshness;
/// the native owner performs a content scan before using/committing its model.
#[allow(dead_code)] // Used by the application build of this shared module.
pub fn stamps(
    root: &Path,
    library: Option<&Path>,
    extra: &[PathBuf],
) -> Result<BTreeMap<PathBuf, Option<Stamp>>, String> {
    let mut result: BTreeMap<_, _> = paths(root, library)?
        .into_iter()
        .map(|(_, _, path)| {
            let stamp = Stamp::at(&path);
            (path, stamp)
        })
        .collect();
    for path in extra {
        result
            .entry(path.clone())
            .or_insert_with(|| Stamp::at(path));
    }
    Ok(result)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Snapshot {
    pub root: PathBuf,
    pub library: Option<PathBuf>,
    pub files: BTreeMap<PathBuf, File>,
    pub tree_hash: String,
    #[serde(default)]
    pub layout_hash: String,
    pub content_reads: usize,
}
impl Snapshot {
    /// `hint` comes from a full startup scan. Its digests are reused only after
    /// checking inventory and file identity again. Later command boundaries use
    /// full content scans; only unchanged engine binaries reuse their hashes.
    pub fn scan(
        root: &Path,
        library: Option<&Path>,
        extra: &[PathBuf],
        hint: Option<&Self>,
        artifacts_only: &[PathBuf],
    ) -> Result<Self, String> {
        Self::scan_cancellable(root, library, extra, hint, artifacts_only, None)
    }
    pub fn scan_cancellable(
        root: &Path,
        library: Option<&Path>,
        extra: &[PathBuf],
        hint: Option<&Self>,
        artifacts_only: &[PathBuf],
        cancel: Option<&AtomicBool>,
    ) -> Result<Self, String> {
        Self::scan_with(root, library, extra, hint, Some(artifacts_only), cancel)
    }

    /// Recheck every byte. Only reuse Lua fingerprints from this owner's
    /// previous scan, after the content hash has been recomputed.
    pub fn rescan(&self, root: &Path, library: Option<&Path>) -> Result<Self, String> {
        Self::scan_with(root, library, &[], Some(self), None, None)
    }

    /// Check one observed input at a command boundary. Reuse its Lua
    /// fingerprint only after re-reading the bytes and matching the digest.
    pub fn rescan_file(&self, path: &Path) -> Result<File, String> {
        File::read_cancellable(path, Some(&self.root), None, self.files.get(path))
    }

    fn scan_with(
        root: &Path,
        library: Option<&Path>,
        extra: &[PathBuf],
        hint: Option<&Self>,
        artifacts_only: Option<&[PathBuf]>,
        cancel: Option<&AtomicBool>,
    ) -> Result<Self, String> {
        check_cancelled(cancel)?;
        let begin = Instant::now();
        let entries = paths(root, library)?;
        // Interleave project, SDK and external inputs rather than queuing one
        // entire tree behind the other. All readers share the same small pool.
        let mut project = entries
            .iter()
            .filter(|(group, _, _)| *group == 0)
            .map(|(_, _, path)| path);
        let mut sdk = entries
            .iter()
            .filter(|(group, _, _)| *group == 1)
            .map(|(_, _, path)| path);
        let mut external = extra.iter();
        let mut seen = BTreeSet::new();
        let mut paths = Vec::new();
        loop {
            let batch = [project.next(), sdk.next(), external.next()];
            if batch.iter().all(Option::is_none) {
                break;
            }
            for path in batch.into_iter().flatten() {
                if seen.insert(path.clone()) {
                    paths.push(path.clone());
                }
            }
        }
        let hint = hint.filter(|s| s.root == root && s.library.as_deref() == library);
        let next = AtomicUsize::new(0);
        let reads = AtomicUsize::new(0);
        let count = THREADS.min(paths.len());
        let parse_work = crate::lua::ParseWork::current();
        let parts = std::thread::scope(|scope| {
            let mut workers = Vec::new();
            for _ in 0..count {
                workers.push(scope.spawn(|| {
                    let _parse_scope = parse_work.as_ref().map(crate::lua::ParseWork::enter);
                    let mut results = Vec::new();
                    loop {
                        if let Err(error) = check_cancelled(cancel) {
                            results.push(Err(error));
                            break;
                        }
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(path) = paths.get(i) else {
                            break;
                        };
                        let previous = hint.and_then(|s| s.files.get(path));
                        let cached = previous.filter(|file| {
                            // ctime/inode are needed to accept a cross-process
                            // digest even if a writer restores size and mtime.
                            cfg!(unix)
                                && artifacts_only.is_some_and(|paths| paths.is_empty() || paths.contains(path))
                                && file.unchanged_in(path, Some(root))
                        });
                        let file = match cached {
                            Some(file) => Ok(file.clone()),
                            None => {
                                reads.fetch_add(1, Ordering::Relaxed);
                                File::read_cancellable(path, Some(root), cancel, previous.filter(|_| artifacts_only.is_none()))
                            }
                        };
                        results.push(file.map(|file| (path.clone(), file)));
                    }
                    results
                }));
            }
            workers
                .into_iter()
                .map(|worker| {
                    worker
                        .join()
                        .map_err(|_| "input scanner panicked".to_string())
                })
                .collect::<Result<Vec<_>, _>>()
        })?;
        let files: BTreeMap<_, _> = parts.into_iter().flatten().collect::<Result<_, _>>()?;
        // Catch inventory changes and writes after an individual reader
        // finished, without reading any file contents twice in this phase.
        if entries != self::paths(root, library)?
            || files.iter().any(|(path, file)| !file.unchanged_in(path, Some(root)))
        {
            return Err("source changed during input scan".into());
        }
        let mut hash = Sha256::new();
        hash.update(b"typeql-file-digests-v1");
        let mut layout = Sha256::new();
        layout.update(b"typeql-resolution-layout-v1");
        for (group, relative, path) in entries {
            let sdk = group == 1 && sdk_path(&relative);
            let relative = relative.to_string_lossy();
            // A consumer can use the SDK checkout itself as its library. Its
            // own lua/ modules must not turn every edit into an SDK reset.
            if sdk {
                layout.update((relative.len() as u64).to_le_bytes());
                layout.update(relative.as_bytes());
                layout.update(
                    files[&path]
                        .semantic_hash
                        .as_ref()
                        .or(files[&path].hash.as_ref())
                        .map(String::as_bytes)
                        .unwrap_or(b"missing"),
                );
            }
            hash.update([group]);
            hash.update((relative.len() as u64).to_le_bytes());
            hash.update(relative.as_bytes());
            hash.update(
                files[&path]
                    .semantic_hash
                    .as_ref()
                    .or(files[&path].hash.as_ref())
                    .map(String::as_bytes)
                    .unwrap_or(b"missing"),
            );
        }
        let snapshot = Self {
            root: root.to_owned(),
            library: library.map(Path::to_owned),
            files,
            tree_hash: format!("{:x}", hash.finalize()),
            layout_hash: format!("{:x}", layout.finalize()),
            content_reads: reads.load(Ordering::Relaxed),
        };
        if std::env::var_os("TYPEQL_STORAGE_TRACE").is_some() {
            eprintln!(
                "typeql-inputs: files={} content_reads={} threads={count} elapsed_ms={:.3}",
                snapshot.files.len(),
                reads.load(Ordering::Relaxed),
                begin.elapsed().as_secs_f64() * 1000.
            );
        }
        Ok(snapshot)
    }
    pub fn hash(&self, path: &Path) -> Option<&str> {
        self.files.get(path).and_then(|file| file.hash.as_deref())
    }
    pub fn wait(path: &Path) -> Result<Self, String> {
        let start = Instant::now();
        loop {
            let bytes =
                fs::read(path).map_err(|e| format!("input snapshot {}: {e}", path.display()))?;
            if !bytes.is_empty() {
                return serde_json::from_slice::<Result<Self, String>>(&bytes)
                    .map_err(|e| format!("input snapshot {}: {e}", path.display()))?;
            }
            if start.elapsed() > Duration::from_secs(600) {
                return Err("input scan timed out".into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancelled_scans_never_publish_a_partial_or_reused_snapshot() {
        let cancel = AtomicBool::new(true);
        assert_eq!(
            File::read_cancellable(Path::new("not-opened.lua"), None, Some(&cancel), None).unwrap_err(),
            "input scan cancelled"
        );
        assert_eq!(
            Snapshot::scan_cancellable(
                Path::new("not-inventoried"),
                None,
                &[],
                None,
                &[],
                Some(&cancel)
            )
            .unwrap_err(),
            "input scan cancelled"
        );
    }
    #[test]
    fn sdk_sources_require_the_library_and_skip_neighboring_project_files() {
        let fixture = Fixture::new();
        let sdk = fixture.0.join("sdk");
        assert!(sdk_sources(&fixture.0.join("missing")).is_err());
        let entry = sdk.join("lua/typeql.lua");
        let nested = sdk.join("lua/typeql/runtime/worker.lua");
        fs::create_dir_all(nested.parent().unwrap()).unwrap();
        fs::create_dir_all(sdk.join("lua/typeql_extra")).unwrap();
        fs::write(sdk.join("lua/typeql_extra/model.lua"), "return 3").unwrap();
        fs::write(&entry, "return 4").unwrap();
        fs::write(&nested, "return 5").unwrap();
        let sources = sdk_sources(&sdk)
            .unwrap()
            .into_iter()
            .collect::<BTreeSet<_>>();
        assert_eq!(sources, BTreeSet::from([entry, nested]));
    }

    struct Fixture(PathBuf);
    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "typeql-inputs-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(path.join("project/lua")).unwrap();
            fs::create_dir_all(path.join("sdk/lua")).unwrap();
            fs::write(path.join("project/lua/model.lua"), "return 1").unwrap();
            fs::write(path.join("sdk/lua/sdk.lua"), "return 2").unwrap();
            fs::write(path.join("engine"), "binary").unwrap();
            Self(path)
        }
        fn scan(&self, hint: Option<&Snapshot>, reuse_artifacts: bool) -> Snapshot {
            let artifact = self.0.join("engine");
            Snapshot::scan(
                &self.0.join("project"),
                Some(&self.0.join("sdk")),
                &[artifact.clone(), artifact.clone(), self.0.join("absent")],
                hint,
                if reuse_artifacts {
                    std::slice::from_ref(&artifact)
                } else {
                    &[]
                },
            )
            .unwrap()
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn rescan_reads_all_content_and_parses_only_changed_lua() {
        let fixture = Fixture::new();
        let root = fixture.0.join("project");
        let sdk = fixture.0.join("sdk");
        let first = fixture.scan(None, false);
        let work = crate::lua::ParseWork::default();
        let changed = {
            let _scope = work.enter();
            let model = root.join("lua/model.lua");
            let verified = first.rescan_file(&model).unwrap();
            assert_eq!(verified.hash.as_deref(), first.hash(&model));
            assert_eq!(work.token_requests(), 0);
            let same = first.rescan(&root, Some(&sdk)).unwrap();
            assert_eq!(same.content_reads, 2);
            assert_eq!(work.token_requests(), 0);
            fs::write(root.join("lua/model.lua"), "return 3").unwrap();
            let changed = same.rescan(&root, Some(&sdk)).unwrap();
            assert_eq!(changed.content_reads, 2);
            assert_eq!(work.token_requests(), 1);
            assert_ne!(same.tree_hash, changed.tree_hash);
            changed
        };
        let clean = Snapshot::scan(&root, Some(&sdk), &[], None, &[]).unwrap();
        assert_eq!(changed.tree_hash, clean.tree_hash);
        assert_eq!(changed.layout_hash, clean.layout_hash);
    }
    #[test]
    fn rescan_matches_cold_after_trivia_rename_sdk_switch_and_deletion() {
        let fixture = Fixture::new();
        let root = fixture.0.join("project");
        let sdk = fixture.0.join("sdk");
        let other = fixture.0.join("other");
        let original = root.join("lua/model.lua");
        let renamed = root.join("lua/renamed.lua");
        fs::rename(sdk.join("lua/sdk.lua"), sdk.join("lua/typeql.lua")).unwrap();
        fs::create_dir_all(other.join("lua")).unwrap();
        fs::write(other.join("lua/typeql.lua"), "return 3").unwrap();

        let rescan = |before: &Snapshot, library: &Path, requests: u64| {
            let work = crate::lua::ParseWork::default();
            let next = {
                let _scope = work.enter();
                before.rescan(&root, Some(library)).unwrap()
            };
            assert_eq!(work.token_requests(), requests);
            let cold = Snapshot::scan(&root, Some(library), &[], None, &[]).unwrap();
            assert_eq!(serde_json::to_value(&next).unwrap(), serde_json::to_value(cold).unwrap());
            next
        };
        let first = Snapshot::scan(&root, Some(&sdk), &[], None, &[]).unwrap();
        fs::write(&original, "-- comment\nreturn  1\n").unwrap();
        let trivia = rescan(&first, &sdk, 1);
        assert_ne!(first.hash(&original), trivia.hash(&original));
        assert_eq!(first.tree_hash, trivia.tree_hash);

        fs::rename(&original, &renamed).unwrap();
        let moved = rescan(&trivia, &sdk, 1);
        assert_eq!(trivia.hash(&original), moved.hash(&renamed));
        assert!(!moved.files.contains_key(&original));
        assert_ne!(trivia.tree_hash, moved.tree_hash);
        assert_eq!(trivia.layout_hash, moved.layout_hash);

        let switched = rescan(&moved, &other, 2);
        assert_ne!(moved.layout_hash, switched.layout_hash);
        fs::remove_file(&renamed).unwrap();
        let deleted = rescan(&switched, &other, 0);
        assert!(!deleted.files.contains_key(&renamed));
        assert_ne!(switched.tree_hash, deleted.tree_hash);
        assert_eq!(switched.layout_hash, deleted.layout_hash);
    }

    #[test]
    fn parallel_scan_attributes_lua_reads_to_the_calling_owner() {
        let fixture = Fixture::new();
        let work = crate::lua::ParseWork::default();
        {
            let _scope = work.enter();
            let first = fixture.scan(None, false);
            assert_eq!(work.token_requests(), 2);
            assert_eq!(work.parser_runs(), 2);
            fixture.scan(Some(&first), false);
            assert_eq!(work.token_requests(), if cfg!(unix) { 2 } else { 4 });
        }
        let before = work.count();
        fixture.scan(None, false);
        assert_eq!(work.count(), before);
    }

    #[test]
    fn shared_hashes_cover_tree_dependencies_and_startup_handoff() {
        let fixture = Fixture::new();
        let first = fixture.scan(None, false);
        assert_eq!(first.files.len(), 4); // duplicate engine input is read once
        assert_eq!(first.content_reads, 4);
        let json = serde_json::to_vec(&first).unwrap();
        let decoded = serde_json::from_slice(&json).unwrap();
        let adopted = fixture.scan(Some(&decoded), false);
        assert_eq!(first.tree_hash, adopted.tree_hash);
        assert_eq!(adopted.content_reads, if cfg!(unix) { 0 } else { 4 });
        let boundary = fixture.scan(Some(&adopted), true);
        assert_eq!(boundary.content_reads, if cfg!(unix) { 3 } else { 4 });
        assert_eq!(boundary.tree_hash, first.tree_hash);
    }
    #[test]
    fn startup_hint_does_not_hide_same_size_preserved_mtime_replacement() {
        let fixture = Fixture::new();
        let first = fixture.scan(None, false);
        let target = fixture.0.join("project/lua/model.lua");
        let old_time = fs::metadata(&target).unwrap().modified().unwrap();
        let replacement = fixture.0.join("replacement");
        fs::write(&replacement, "return 3").unwrap();
        fs::File::options()
            .write(true)
            .open(&replacement)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(old_time))
            .unwrap();
        fs::rename(replacement, &target).unwrap();
        let changed = fixture.scan(Some(&first), false);
        assert_ne!(first.hash(&target), changed.hash(&target));
        assert_ne!(first.tree_hash, changed.tree_hash);
        assert_eq!(changed.content_reads, if cfg!(unix) { 1 } else { 4 });
        fs::write(fixture.0.join("sdk/lua/added.lua"), "return 4").unwrap();
        assert_ne!(
            fixture.scan(Some(&changed), false).tree_hash,
            changed.tree_hash
        );
    }
    #[test]
    fn overlapping_sdk_and_project_inventory_reads_each_file_once() {
        let fixture = Fixture::new();
        let root = fixture.0.join("project");
        let snapshot = Snapshot::scan(&root, Some(&root), &[], None, &[]).unwrap();
        assert_eq!(snapshot.content_reads, 1);
        assert_eq!(snapshot.files.len(), 1);
    }
    #[test]
    fn failed_background_scan_is_an_error_at_the_barrier() {
        let fixture = Fixture::new();
        let path = fixture.0.join("snapshot.json");
        fs::write(
            &path,
            serde_json::to_vec(&Result::<Snapshot, String>::Err("scan failed".into())).unwrap(),
        )
        .unwrap();
        assert_eq!(Snapshot::wait(&path).unwrap_err(), "scan failed");
    }
}
