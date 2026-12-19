//! A trusted queue exports one immutable tree per digest. Its attestation
//! never selects a checkout by a branch name or a path supplied by a caller.
use super::*;
use crate::saved::{SavedReply, SavedRequest};
use crate::workspace::Workspace;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use typeql_protocol::refresh::Address;

fn walk(root: &Path, mut visit: impl FnMut(&Path, &Path) -> Result<()>) -> Result<()> {
    if !root.symlink_metadata().map_err(error)?.is_dir() {
        return Err("release: expected a directory export".into());
    }
    let mut dirs = vec![root.to_owned()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).map_err(error)? {
            let entry = entry.map_err(error)?;
            let path = entry.path();
            let kind = entry.file_type().map_err(error)?;
            if kind.is_symlink() || !(kind.is_dir() || kind.is_file()) {
                return Err("release: expected an exported tree of regular files".into());
            }
            if kind.is_dir() {
                if !matches!(entry.file_name().to_str(), Some(".typeql" | ".git" | ".jj")) {
                    dirs.push(path);
                }
                continue;
            }
            visit(path.strip_prefix(root).map_err(error)?, &path)?;
        }
    }
    Ok(())
}

pub fn tree_digest(root: &Path) -> Result<String> {
    let mut files = BTreeMap::new();
    walk(root, |relative, path| {
        let key = relative
            .to_str()
            .ok_or("release: expected UTF-8 paths")?
            .replace(std::path::MAIN_SEPARATOR, "/");
        let mut sha = Sha256::new();
        std::io::copy(&mut fs::File::open(path).map_err(error)?, &mut sha).map_err(error)?;
        files.insert(key, format!("{:x}", sha.finalize()));
        Ok(())
    })?;
    Ok(fingerprint(&files))
}

/// The repository can be mounted read-only. Only the server's own copy
/// receives a model store, owner socket, locks and logs. A concurrent
/// preparer must have installed the exact same tree.
pub(super) fn working_copy(config: &Config, export: &Path, tree: &str) -> Result<PathBuf> {
    let data = config
        .journal
        .parent()
        .ok_or("release: missing journal directory")?
        .canonicalize()
        .map_err(error)?;
    if data.starts_with(export.canonicalize().map_err(error)?) {
        return Err("release: place the server journal outside the exported tree".into());
    }
    let dir = data.join("projects");
    fs::create_dir_all(&dir).map_err(error)?;
    if !dir.symlink_metadata().map_err(error)?.is_dir() {
        return Err("release: expected a private projects directory".into());
    }
    let root = dir.join(tree);
    if root == export.canonicalize().map_err(error)? {
        return Err("release: place immutable exports outside the owner workspace".into());
    }
    if !root.try_exists().map_err(error)? {
        let temp = dir.join(format!(".prepare-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&temp).map_err(error)?;
        let result = walk(export, |relative, path| {
            let dest = temp.join(relative);
            fs::create_dir_all(dest.parent().ok_or("release: invalid copy path")?)
                .map_err(error)?;
            fs::copy(path, dest).map_err(error)?;
            Ok(())
        })
        .and_then(|_| {
            if tree_digest(&temp)? != tree {
                return Err("stale: export changed while copying".into());
            }
            match fs::rename(&temp, &root) {
                Ok(()) => Ok(()),
                Err(_) if root.is_dir() => Ok(()),
                Err(e) => Err(error(e)),
            }
        });
        let _ = fs::remove_dir_all(&temp);
        result?;
    }
    if !root.symlink_metadata().map_err(error)?.is_dir() || tree_digest(&root)? != tree {
        return Err("stale: owner workspace differs from the attested tree".into());
    }
    Ok(root)
}

fn checked_project(root: &Path) -> Result<(Arc<ModelBuilder>, String)> {
    if root.join("typeql.local.json").try_exists().map_err(error)? {
        return Err("release: local SDK overrides are forbidden".into());
    }
    let project = Workspace::load(root)?;
    if project.store_path() != project.root.join(".typeql/model.redb") {
        return Err("release: a shared TYPEQL_STORE_FILE cannot isolate owners".into());
    }
    if project.root != root.canonicalize().map_err(error)?
        || project.library.starts_with(&project.root)
    {
        return Err("release: expected a standalone project with a separate SDK".into());
    }
    let lock = project.lock(true)?;
    let sdk = lock["revision"]
        .as_str()
        .ok_or("release: missing SDK revision")?
        .to_owned();
    project.verify()?;
    if project.verify_current_selection()?.as_deref() != Some(&sdk) {
        return Err("release: the executable must match the pinned installed SDK".into());
    }
    let model = ModelBuilder::shared(project)?;
    let report = model.check(|| false)?;
    if !report["errors"].as_array().is_some_and(Vec::is_empty) {
        return Err(
            "release: static checks failed, inspect typeql check on the exported tree".into(),
        );
    }
    Ok((model, sdk))
}

pub fn request(
    config: &Config,
    model: &ModelBuilder,
    snapshot: Option<ReleaseSnapshot>,
) -> Result<ReleaseRequest> {
    crate::cli::refresh::release::saved(model, &config.scope, config.profile.as_str(), snapshot)
}

/// Called by the trusted exporter, never by a loader or a branch reader.
pub fn attest(root: &Path, commit: &str, config: &Config) -> Result<Build> {
    attested_model(root, commit, config).map(|(build, _, _)| build)
}

pub(crate) fn attested_model(
    root: &Path,
    commit: &str,
    config: &Config,
) -> Result<(Build, Arc<ModelBuilder>, PathBuf)> {
    let tree = tree_digest(root)?;
    let copy = working_copy(config, root, &tree)?;
    let (model, sdk) = checked_project(&copy)?;
    let build_id = request(config, &model, None)?.build;
    if tree_digest(root)? != tree || tree_digest(&copy)? != tree || commit.trim().is_empty() {
        return Err("release: invalid commit or tree changed during attestation".into());
    }
    let build = Build {
        commit: commit.into(),
        tree,
        sdk,
        build_id,
    };
    build.validate()?;
    Ok((build, model, copy))
}

pub(super) fn checked_tree(config: &Config, build: &Build) -> Result<PathBuf> {
    if build.tree.len() != 64 || !build.tree.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("release: invalid export digest".into());
    }
    let path = config
        .repository
        .parent()
        .ok_or("release: missing export directory")?
        .join(&build.tree);
    if !path.symlink_metadata().map_err(error)?.is_dir() || tree_digest(&path)? != build.tree {
        return Err("stale: exported project differs from the attested tree".into());
    }
    Ok(path)
}

pub fn model(config: &Config, build: &Build) -> Result<Arc<ModelBuilder>> {
    let export = checked_tree(config, build)?;
    let root = working_copy(config, &export, &build.tree)?;
    let (model, sdk) = checked_project(&root)?;
    if sdk != build.sdk || request(config, &model, None)?.build != build.build_id {
        return Err("stale: SDK or saved build differs from the attestation".into());
    }
    Ok(model)
}

pub(super) fn manifest(
    config: &Config,
    candidate: &Candidate,
    model: &ModelBuilder,
    request: &ReleaseRequest,
) -> Result<ReadManifest> {
    let database = format!("tq_release_{}", candidate.generation);
    let locate = |physical: &Address| {
        let mut physical = physical.clone();
        physical.database = database.clone();
        Ok(physical)
    };
    let release = &candidate.release;
    read_manifest(
        config,
        &candidate.build,
        release,
        model,
        request,
        "",
        locate,
    )
}

/// Bind the reader manifest of one release of `build`. `locate` maps the
/// saved physical address of every managed target into that release, and
/// `database` resolves two-part Snowflake paths as execution does.
pub fn read_manifest(
    config: &Config,
    build: &Build,
    release: &str,
    model: &ModelBuilder,
    request: &ReleaseRequest,
    database: &str,
    locate: impl Fn(&Address) -> Result<Address>,
) -> Result<ReadManifest> {
    let profile = config.profile;
    let scope = config
        .read_scope
        .as_ref()
        .ok_or("release: configure a separate reader scope")?;
    let SavedReply::ReadBindings {
        build: saved,
        mut bindings,
    } = model.execute_saved(SavedRequest::ReadBindings { profile }, || false)?
    else {
        return Err("unexpected saved read bindings".into());
    };
    if saved != build.build_id || saved != request.build {
        return Err("stale: cannot mix read bindings with a different build".into());
    }
    let mut missing = request.targets.clone();
    for binding in bindings.iter_mut().filter(|b| b.managed) {
        if missing.remove(&binding.name).as_ref() != Some(&binding.address) {
            return Err(format!(
                "release: unexpected managed target {}",
                binding.name
            ));
        }
        binding.physical = locate(&binding.physical)?;
    }
    if !missing.is_empty() {
        return Err("release: missing managed read bindings".into());
    }
    let manifest = ReadManifest {
        version: typeql_protocol::read_manifest::VERSION,
        sdk: typeql_core::ENGINE_HASH.into(),
        scope: scope.clone(),
        profile,
        release: release.into(),
        commit: build.commit.clone(),
        bindings,
    };
    manifest.validate(scope, profile, typeql_core::ENGINE_HASH, database)?;
    Ok(manifest)
}
