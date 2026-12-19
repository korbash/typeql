//! Local SQLite deployment of a trusted project. Never expose a mutable
//! checkout, a pending generation, or an unverified partial list of targets.
use crate::{
    model_builder::ModelBuilder,
    server::{
        generation, pinned_generation, scheduler, Build, Config, ConsumerRepository, Journal,
        Runner,
    },
};
use rusqlite::{Connection, OpenFlags, Transaction};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};
use typeql_protocol::{
    read_manifest::ReadManifest,
    refresh::{fingerprint, ReleaseRequest, ReleaseSnapshot, SchemaProfile},
};

#[path = "release/project.rs"]
mod project;
#[path = "release/store.rs"]
mod store;
pub(crate) use project::attested_model;
pub use project::{attest, model, read_manifest, request, tree_digest};
pub use store::active;
pub(crate) use store::confirm_merge;
pub(crate) use store::copy_generation;

type Result<T> = std::result::Result<T, String>;
fn error(e: impl std::fmt::Display) -> String {
    format!("release: {e}")
}

pub struct Releases<'a, R: ConsumerRepository + ?Sized = dyn ConsumerRepository + 'a> {
    pub config: &'a Config,
    pub journal: &'a Journal,
    pub repository: &'a R,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Candidate {
    pub build: Build,
    pub expected: Option<String>,
    pub release: String,
    pub generation: String,
    pub database: PathBuf,
    pub reused: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Opened {
    pub build: Build,
    pub generation: String,
    pub manifest: ReadManifest,
    pub slice_id: String,
    pub snapshot: ReleaseSnapshot,
    pub run_id: String,
}

impl Candidate {
    pub fn model(&self, config: &Config) -> Result<Arc<ModelBuilder>> {
        project::model(config, &self.build)
    }

    /// Readers can still inspect the generation. During cutover the caller
    /// retains this reservation until the journal COMMIT has returned.
    fn reserve(&self, config: &Config, journal: &Journal) -> Result<Connection> {
        if self.database != generation(config, &self.generation)?
            || !self.database.symlink_metadata().map_err(error)?.is_file()
        {
            return Err("release: generation location changed".into());
        }
        let db = Connection::open_with_flags(
            &self.database,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .map_err(error)?;
        db.execute_batch("PRAGMA trusted_schema=OFF; BEGIN IMMEDIATE;")
            .map_err(error)?;
        journal.verify_generation(&db, &self.generation)?;
        Ok(db)
    }

    fn check(&self, tx: &Transaction) -> Result<Option<Opened>> {
        let predecessor = expect(tx, self.expected.as_deref())?;
        if store::load(tx, &self.release)?.as_ref() != Some(self)
            || (self.expected.is_none()
                && (Journal::pinned(tx)?.as_ref() != Some(&self.build)
                    || pinned_generation(tx)? != self.generation))
            || self.reused
                != predecessor
                    .as_ref()
                    .is_some_and(|p| p.generation == self.generation)
        {
            return Err("stale: candidate or its generation changed".into());
        }
        Ok(predecessor)
    }
}

fn expect(tx: &Transaction, expected: Option<&str>) -> Result<Option<Opened>> {
    let previous = active(tx)?;
    if previous.as_ref().map(|o| o.manifest.release.as_str()) != expected {
        return Err("stale: unexpected predecessor release".into());
    }
    Ok(previous)
}

impl<R: ConsumerRepository + ?Sized> Releases<'_, R> {
    /// Bootstrap is resumable. Reuse its original protected file, including
    /// any published first batches and successful partial computations.
    pub fn prepare(&self, build: &Build, expected: Option<&str>) -> Result<Candidate> {
        self.stage(build, expected, false)
    }

    /// A report-only release may reuse a whole generation. No writes or
    /// migrations are permitted there in the candidate phase.
    pub fn prepare_reused(&self, build: &Build, expected: &str) -> Result<Candidate> {
        self.stage(build, Some(expected), true)
    }

    fn stage(&self, build: &Build, expected: Option<&str>, reused: bool) -> Result<Candidate> {
        if self
            .config
            .read_scope
            .as_ref()
            .is_none_or(|s| s.role == self.config.scope.role)
        {
            return Err("release: configure a separate reader role".into());
        }
        if self.config.profile != SchemaProfile::Sqlite {
            return Err("release: local generation storage requires SQLite".into());
        }
        if expected.is_none() && self.repository.main()? != *build {
            return Err("stale: bootstrap requires the attested main build".into());
        }
        project::model(self.config, build)?;
        // Copy the committed database outside the journal's write lock.
        // Confirm the same predecessor again before registering the copy.
        let release_id = uuid::Uuid::new_v4().simple().to_string();
        let copied = if expected.is_some() && !reused {
            let previous = self.journal.transaction(|tx| {
                expect(tx, expected)?;
                pinned_generation(tx)
            })?;
            let old = generation(self.config, &previous)?;
            let new = generation(self.config, &release_id)?;
            Some(store::copy_generation(&old, &new)?)
        } else {
            None
        };
        let stage = |tx: &Transaction| {
            let previous = expect(tx, expected)?;
            let release = if expected.is_none() {
                if self.repository.main()? != *build {
                    return Err("stale: main changed during bootstrap".into());
                }
                pinned_generation(tx)?
            } else {
                release_id.clone()
            };
            let id = if reused {
                previous
                    .ok_or("release: missing generation to reuse")?
                    .generation
            } else {
                release.clone()
            };
            let database = generation(self.config, &id)?;
            let candidate = Candidate {
                build: build.clone(),
                expected: expected.map(str::to_owned),
                release,
                generation: id,
                database,
                reused,
            };
            if expected.is_none() {
                if let Some(saved) = store::load(tx, &candidate.release)? {
                    if saved != candidate {
                        return Err("stale: bootstrap candidate changed".into());
                    }
                    return Ok(saved);
                }
            } else if let Some(copy) = &copied {
                store::register_copy(self.journal, tx, copy, &candidate.generation)?;
            }
            store::record(tx, &candidate)?;
            Ok(candidate)
        };
        if expected.is_some() {
            self.journal.transaction(stage)
        } else {
            let mut first = None;
            self.journal.pin_main_with(build, |tx| {
                first = Some(stage(tx)?);
                Ok(())
            })?;
            first.ok_or_else(|| "release: bootstrap not recorded".into())
        }
    }

    pub fn candidate(&self, release: &str) -> Result<Candidate> {
        self.journal.transaction(|tx| {
            store::load(tx, release)?.ok_or_else(|| "release: unknown candidate".into())
        })
    }

    pub fn verified(&self, release: &str) -> Result<Opened> {
        self.journal.transaction(|tx| store::verified(tx, release))
    }

    fn inspect(
        &self,
        candidate: &Candidate,
        model: &ModelBuilder,
    ) -> Result<(ReadManifest, ReleaseSnapshot)> {
        let request = project::request(self.config, model, None)?;
        let runner = Runner::new(self.config, Some(&candidate.database))?;
        let snapshot = runner.inspect_release(&request)?;
        if project::request(self.config, model, Some(snapshot.clone()))? != request {
            return Err("stale: saved build changed during release verification".into());
        }
        let manifest = project::manifest(self.config, candidate, model, &request)?;
        Ok((manifest, snapshot))
    }

    pub fn verify(&self, candidate: &Candidate) -> Result<Opened> {
        // A later refusal must invalidate an earlier permission to open.
        // Persist an attempt number before starting long read-only work.
        let (previous, attempt) = self.journal.transaction(|tx| {
            let previous = candidate.check(tx)?;
            Ok((previous, store::begin_verification(tx, &candidate.release)?))
        })?;
        let model = candidate.model(self.config)?;
        let reservation = candidate.reserve(self.config, self.journal)?;
        let (manifest, snapshot) = self.inspect(candidate, &model)?;
        if candidate.reused
            && previous
                .as_ref()
                .is_none_or(|old| old.manifest.bindings != manifest.bindings)
        {
            return Err("release: a reused generation requires identical read bindings".into());
        }
        let slice_id = fingerprint(&snapshot);
        let prepared = scheduler::prepare_verification(
            self.config,
            &model,
            &candidate.build,
            &snapshot,
            &candidate.database,
        )?;
        // Opening will take both locks and recheck this complete snapshot.
        drop(reservation);
        self.journal.transaction(|tx| {
            let issues = prepared.issues();
            let report = prepared.save(tx)?;
            if report.build_id != candidate.build.build_id
                || report.slice_id != slice_id
                || !report.outcome.permits_release()
            {
                return Ok(Err(format!(
                    "release: required data checks failed ({:?})\n{}",
                    report.outcome,
                    issues.join("\n")
                )));
            }
            let Some(run_id) = report.run_id.filter(|id| !id.is_empty()) else {
                return Ok(Err("release: missing data check evidence".into()));
            };
            let opened = Opened {
                build: candidate.build.clone(),
                generation: candidate.generation.clone(),
                manifest,
                slice_id,
                snapshot,
                run_id,
            };
            candidate.check(tx)?;
            store::verification(tx, &candidate.release, attempt, &opened)?;
            Ok(Ok(opened))
        })?
    }

    pub fn open(&self, release: &str) -> Result<Opened> {
        self.open_with(release, |_, _| Ok(()))
    }

    /// Keep both locks while the trusted queue confirms the final tree.
    /// The queue records merge intent before entering this method.
    pub fn open_with(
        &self,
        release: &str,
        before_switch: impl FnOnce(&Transaction, &Opened) -> Result<()>,
    ) -> Result<Opened> {
        let current = self.journal.transaction(active)?;
        if let Some(opened) = current.as_ref().filter(|o| o.manifest.release == release) {
            // Recover a lost reply. Refresh may already have moved the heads.
            return Ok(opened.clone());
        }
        let candidate = self.candidate(release)?;
        let verified = self.verified(release)?;
        let model = candidate.model(self.config)?;
        let mut reservation = None;
        self.journal
            .switch(current.as_ref().map(|o| &o.build), &candidate.build, |tx| {
                candidate.check(tx)?;
                if store::verified(tx, release)? != verified {
                    return Err("stale: candidate was verified again".into());
                }
                reservation = Some(candidate.reserve(self.config, self.journal)?);
                let (manifest, snapshot) = self.inspect(&candidate, &model)?;
                if manifest != verified.manifest
                    || candidate.build != verified.build
                    || snapshot != verified.snapshot
                    || verified.slice_id != fingerprint(&snapshot)
                    || candidate.generation != verified.generation
                {
                    return Err("stale: release snapshot changed, verify again".into());
                }
                let export = project::checked_tree(self.config, &candidate.build)?;
                project::working_copy(self.config, &export, &candidate.build.tree)?;
                before_switch(tx, &verified)?;
                let export = project::checked_tree(self.config, &candidate.build)?;
                project::working_copy(self.config, &export, &candidate.build.tree)?;
                if self.repository.main()? != candidate.build {
                    return Err("stale: actual main differs from the verified release".into());
                }
                store::publish(tx, &candidate, &verified)
            })?;
        drop(reservation);
        Ok(verified)
    }

    pub fn open_first(&self) -> Result<Opened> {
        let build = self.repository.main()?;
        if let Some(current) = self.journal.transaction(active)? {
            if current.build == build {
                return Ok(current);
            }
            return Err("release: a different release is already open".into());
        }
        if self.journal.transaction(Journal::pinned)?.as_ref() == Some(&build) {
            crate::server::reconcile(self.config, self.journal)?;
        }
        let candidate = self.prepare(&build, None)?;
        scheduler::prepare_candidate(
            self.config,
            candidate.model(self.config)?.as_ref(),
            &build,
            &candidate.database,
        )?;
        self.verify(&candidate)?;
        self.open(&candidate.release)
    }
}

/// Scheduler inputs are obtained only from the same atomic reader/writer state.
pub struct Active;

impl scheduler::ActiveRelease for Active {
    fn current(&self, tx: &Transaction<'_>) -> Result<Option<(Build, String)>> {
        Ok(active(tx)?.map(|opened| (opened.build, opened.generation)))
    }
    fn model(&self, config: &Config, build: &Build) -> Result<Arc<ModelBuilder>> {
        model(config, build)
    }
}

#[cfg(test)]
pub(crate) use tests::open_fixture;
#[cfg(test)]
#[path = "release/tests.rs"]
mod tests;
