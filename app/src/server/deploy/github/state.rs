//! The export volume is the GitHub client's single durable writer. The
//! database queue owns releases. This small log owns only the remote ref,
//! in-flight GitHub request and the operator's stop latch.
use super::{api::Remote, oid, Build, ConsumerRepository, GitHub, Proposal, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::Write,
    path::Path,
};

const IO: &str = "deploy adapter: GitHub control volume unavailable";
pub(super) const STOP: &str = concat!(
    "FATAL: unauthorized main update, TypeQL Server stopped. ",
    "Restore the trusted main and run --github-resume with its SHA"
);

pub(super) fn atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path.parent().ok_or(IO)?;
    let tmp = dir.join(format!(".write-{}", uuid::Uuid::new_v4()));
    let mut file = File::create_new(&tmp).map_err(|_| IO)?;
    let result = file
        .write_all(bytes)
        .and_then(|_| file.sync_all())
        .and_then(|_| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
        return Err(IO.into());
    }
    #[cfg(unix)]
    File::open(dir).and_then(|d| d.sync_all()).map_err(|_| IO)?;
    Ok(())
}

#[derive(Serialize, Deserialize, Clone)]
pub(super) struct Attempt {
    pub proposal: Proposal,
    pub git_tree: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct State {
    pub(super) project: String,
    pub(super) repository_id: u64,
    pub(super) app_id: u64,
    pub trusted: Build,
    pub pending: Option<Attempt>,
    pub last: Option<Proposal>,
    pub stopped: Option<String>,
    pub admitted: BTreeMap<u64, u64>,
    pub published: i64,
}

impl<A: Remote> GitHub<'_, A> {
    fn lock(&self) -> Result<File> {
        let file = File::options()
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.config.repository.with_file_name(".github.lock"))
            .map_err(|_| IO)?;
        file.lock().map_err(|_| IO)?;
        Ok(file)
    }
    pub(super) fn save(&self, state: &State) -> Result<()> {
        atomic(
            &self.config.repository.with_file_name(".github.json"),
            &serde_json::to_vec(state).map_err(|_| IO)?,
        )
    }
    fn read(&self) -> Result<State> {
        let path = self.config.repository.with_file_name(".github.json");
        let s: State = serde_json::from_slice(&fs::read(path).map_err(|_| {
            "deploy adapter: missing GitHub state, initialize or restore the export volume"
        })?)
        .map_err(|_| IO)?;
        if s.project != self.config.project
            || s.repository_id != self.settings.repository_id
            || s.app_id != self.settings.app_id
        {
            return Err("deploy adapter: wrong GitHub installation state".into());
        }
        Ok(s)
    }
    pub(super) fn control<T>(&self, action: impl FnOnce(&mut State) -> Result<T>) -> Result<T> {
        let _lock = self.lock()?;
        let mut state = self.read()?;
        if state.stopped.is_some() {
            return Err(STOP.into());
        }
        let before = serde_json::to_vec(&state).map_err(|_| IO)?;
        let result = action(&mut state);
        let stopped = state.stopped.is_some();
        if serde_json::to_vec(&state).map_err(|_| IO)? != before {
            let saved = self.save(&state);
            if stopped {
                super::STOPPED.notify_one();
            }
            saved?;
        }
        result
    }
    pub(super) fn initialize(&self, sha: &str) -> Result<()> {
        oid(sha)?;
        let _lock = self.lock()?;
        if self
            .config
            .repository
            .with_file_name(".github.json")
            .try_exists()
            .map_err(|_| IO)?
        {
            return Err("deploy: GitHub already initialized".into());
        }
        if self.tip()? != sha {
            return Err("deploy: expected initial main SHA".into());
        }
        let commit = self.commit(sha)?;
        let trusted = self.export(sha, &commit.tree.sha)?;
        if self.tip()? != sha
            || self.config.repository.try_exists().map_err(|_| IO)?
                && self.config.repository.main()? != trusted
        {
            return Err("deploy: initial export or main differs".into());
        }
        atomic(
            &self.config.repository,
            &serde_json::to_vec(&trusted).map_err(|_| IO)?,
        )?;
        self.save(&State {
            project: self.config.project.clone(),
            repository_id: self.settings.repository_id,
            app_id: self.settings.app_id,
            trusted,
            pending: None,
            last: None,
            stopped: None,
            admitted: BTreeMap::new(),
            published: 0,
        })
    }

    pub(super) fn resume(&self, sha: &str) -> Result<()> {
        let _lock = self.lock()?;
        let mut state = self.read()?;
        if state.stopped.is_none()
            || state.trusted.commit != oid(sha)?
            || self.tip()? != sha
            || self.config.repository.main()? != state.trusted
        {
            return Err("deploy: restore and confirm the last trusted main before resuming".into());
        }
        state.stopped = None;
        self.save(&state)
    }

    pub(super) fn observe(&self, state: &mut State) -> Result<()> {
        let tip = self.tip()?;
        let export = self.config.repository.main()?;
        if tip == state.trusted.commit && export == state.trusted {
            return Ok(());
        }
        if let Some(attempt) = &state.pending {
            let p = &attempt.proposal;
            if p.base == state.trusted
                && tip != p.base.commit
                && self.matches_merge(attempt, &tip)?
            {
                let mut actual = p.merge.clone();
                actual.commit = tip.clone();
                if export == p.base || export == actual {
                    // A crash between these two replacements is recovered
                    // from the same authorized request and remote evidence.
                    atomic(
                        &self.config.repository,
                        &serde_json::to_vec(&actual).map_err(|_| IO)?,
                    )?;
                    state.trusted = actual;
                    state.last = Some(p.clone());
                    state.pending = None;
                    return Ok(());
                }
            }
        }
        state.stopped = Some(tip.clone());
        Err(format!(
            "{STOP} (expected {}, observed {tip})",
            state.trusted.commit
        ))
    }
}
