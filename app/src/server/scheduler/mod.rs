//! Server-owned refresh loop. The registry and committed heads are the work
//! queue. A wakeup is only a hint, and the status view never drives planning.
mod checks;
mod refresh;
mod status;
#[cfg(test)]
pub(super) use checks::tests::packet;
pub use checks::{prepare_verification, CheckOutcome, CheckReport, PreparedVerification};
pub use status::status;

use super::{
    generation, pinned_generation, Build, Config, Database, Journal, Result, Runner, WAKE,
};
use crate::{cli::refresh::release as barrier, model_builder::ModelBuilder};
pub use refresh::Task;
pub(crate) use refresh::Writer;
use refresh::{Cycle, Local};
use rusqlite::Transaction;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use typeql_protocol::refresh::{ReleaseRequest, ReleaseSnapshot};

pub(crate) fn now() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .map_err(|_| "invalid server clock".into())
}

fn release(
    config: &Config,
    model: &ModelBuilder,
    build: &Build,
    snapshot: Option<ReleaseSnapshot>,
) -> Result<ReleaseRequest> {
    let request = barrier::saved(model, &config.scope, config.profile.as_str(), snapshot)?;
    if request.build != build.build_id {
        return Err("stale: scheduler requires the pinned saved build".into());
    }
    Ok(request)
}

/// Populate and catch up a private generation before its final locked
/// verification. The caller owns the closed file and serializes writers to it.
pub fn prepare_candidate(
    config: &Config,
    model: &ModelBuilder,
    build: &Build,
    db: &Path,
) -> Result<ReleaseSnapshot> {
    prepare_candidate_with_resets(config, model, build, db, &BTreeSet::new())
}

/// Only the release controller may designate changed input addresses for
/// reset. A reset on a pinned or open generation is never implicit.
pub fn prepare_candidate_with_resets(
    config: &Config,
    model: &ModelBuilder,
    build: &Build,
    db: &Path,
    resets: &BTreeSet<String>,
) -> Result<ReleaseSnapshot> {
    let request = release(config, model, build, None)?;
    if resets
        .iter()
        .any(|target| !request.targets.contains_key(target))
    {
        return Err("unknown candidate reset target".into());
    }
    let runner = Runner::new(config, Some(db))?;
    let journal = Journal::open(config)?;
    let bootstrap = journal.transaction(|tx| {
        if generation(config, &pinned_generation(tx)?)? != db {
            return Ok(false);
        }
        if Journal::current(tx)?.is_some() || Journal::pinned(tx)?.as_ref() != Some(build) {
            return Err("server: cannot prepare the active generation as a candidate".into());
        }
        Ok(true)
    })?;
    if bootstrap {
        if !resets.is_empty() {
            return Err("cannot reset the initial generation".into());
        }
        journal.recover(&runner)?;
    }
    let writer = Local {
        config,
        build,
        runner: &runner,
        journal: bootstrap.then_some(&journal),
        bootstrap,
        deliveries_only: false,
        active: None,
    };
    let cycle = Cycle {
        config,
        model,
        build,
        request: &request,
        writer: &writer,
        bootstrap,
        candidate: true,
    };
    cycle.refresh(None, resets)?;
    let snapshot = runner.inspect_release(&request)?;
    if release(config, model, build, Some(snapshot.clone()))? != request {
        return Err("stale: candidate changed while preparing data".into());
    }
    Ok(snapshot)
}

/// The release controller authenticates both the immutable deployment
/// manifest and the exact installed tree/SDK before exposing the model.
pub trait ActiveRelease {
    fn current(&self, tx: &Transaction<'_>) -> Result<Option<(Build, String)>>;
    fn model(&self, config: &Config, build: &Build) -> Result<Arc<ModelBuilder>>;
}

#[derive(PartialEq)]
struct Selection {
    build: Build,
    db: PathBuf,
    bootstrap: bool,
}

fn current(
    tx: &Transaction<'_>,
    config: &Config,
    active: &dyn ActiveRelease,
) -> Result<Option<Selection>> {
    let manifest = active.current(tx)?;
    let (build, bootstrap) = match (Journal::current(tx)?, manifest) {
        (Some(build), Some((confirmed, id)))
            if build == confirmed && id == pinned_generation(tx)? =>
        {
            (build, false)
        }
        (None, None) => match Journal::pinned(tx)? {
            Some(build) => (build, true),
            None => return Ok(None),
        },
        _ => return Err("stale: active manifest and writer disagree".into()),
    };
    Ok(Some(Selection {
        build,
        db: generation(config, &pinned_generation(tx)?)?,
        bootstrap,
    }))
}

fn reconcile(
    config: &Config,
    explicit: Option<&str>,
    active: &dyn ActiveRelease,
    deliveries_only: bool,
) -> Result<Vec<Task>> {
    let journal = Journal::open(config)?;
    let Some(selection) = journal.transaction(|tx| current(tx, config, active))? else {
        return Err("no pinned server build".into());
    };
    let Selection {
        build,
        db,
        bootstrap,
    } = &selection;
    if *bootstrap && explicit.is_some() {
        return Err("no active release".into());
    }
    let runner = Runner::new(config, Some(db))?;
    journal.recover(&runner)?;
    let model = active.model(config, build)?;
    let request = release(config, &model, build, None)?;
    if explicit.is_some_and(|target| !request.targets.contains_key(target)) {
        return Err("unknown refresh target in the active release".into());
    }
    let writer = Local {
        config,
        build,
        runner: &runner,
        journal: Some(&journal),
        bootstrap: *bootstrap,
        deliveries_only,
        active: Some(active),
    };
    let cycle = Cycle {
        config,
        model: &model,
        build,
        request: &request,
        writer: &writer,
        candidate: false,
        bootstrap: *bootstrap,
    };
    let mut tasks = cycle.refresh(explicit, &BTreeSet::new())?;
    journal.transaction(|tx| {
        if current(tx, config, active)?.as_ref() != Some(&selection) {
            return Err("stale: release changed during refresh".into());
        }
        status::record(tx, &selection, &mut tasks)
    })?;
    if !deliveries_only && !*bootstrap && explicit.is_none() && config.data_tests_every.is_some() {
        let checked = checks::scheduled(&journal, config, &model, &selection, &runner, active)?;
        if let Some(report) = checked.filter(|r| !r.outcome.permits_release()) {
            eprintln!(
                "typeql-server: scheduled data checks {:?} on slice {}",
                report.outcome, report.slice_id
            );
        }
    }
    Ok(tasks)
}

/// Refresh a checked release through another write path. The caller owns
/// admission, recovery and the fence of every write.
pub(crate) fn refresh_with(
    config: &Config,
    model: &ModelBuilder,
    build: &Build,
    request: &ReleaseRequest,
    writer: &dyn Writer,
    candidate: bool,
    explicit: Option<&str>,
) -> Result<Vec<Task>> {
    let cycle = Cycle {
        config,
        model,
        build,
        request,
        writer,
        candidate,
        bootstrap: writer.bootstrap(),
    };
    cycle.refresh(explicit, &BTreeSet::new())
}

/// Operator-only. No loader or reader HTTP route can submit this request.
pub fn run_explicit(config: &Config, target: &str, active: &dyn ActiveRelease) -> Result<Task> {
    explicit(reconcile(config, Some(target), active, false)?, target)
}

pub(crate) fn explicit(tasks: Vec<Task>, target: &str) -> Result<Task> {
    let task = tasks
        .into_iter()
        .find(|t| t.target == target)
        .ok_or("missing refresh target")?;
    if let Some(error) = task.error.as_ref() {
        return Err(format!("refresh {}: {error}", task.target));
    }
    Ok(task)
}

pub fn tick(config: &Config, active: &dyn ActiveRelease) -> Result<Vec<Task>> {
    reconcile(config, None, active, false)
}

pub async fn run(config: Config, active: impl ActiveRelease + Send + Sync + 'static) {
    let active = Arc::new(active);
    let mut timer = None;
    loop {
        let settings = config.clone();
        let reader = active.clone();
        let deliveries_only = timer.is_some();
        let result = tokio::task::spawn_blocking(move || {
            reconcile(&settings, None, reader.as_ref(), deliveries_only)
        })
        .await;
        timer = rest(
            &config,
            result.as_ref().ok().and_then(|r| r.as_deref().ok()),
            timer,
        )
        .await;
    }
}

/// A publication wakes only changes. Keep the original deadline of the
/// next complete pass even under uninterrupted delivery notifications.
pub(crate) async fn rest(
    config: &Config,
    tasks: Option<&[Task]>,
    timer: Option<tokio::time::Instant>,
) -> Option<tokio::time::Instant> {
    let mut wait = config.data_tests_every.unwrap_or(10).min(10);
    if tasks.is_none() {
        eprintln!("typeql-server: scheduler reconciliation failed");
    }
    for task in tasks.unwrap_or_default() {
        if task.error.is_some() {
            eprintln!("typeql-server: refresh blocked for {}", task.target);
        } else if let Some(deadline) = task.deadline {
            wait = wait.min(deadline.saturating_sub(now().unwrap_or_default()).max(1));
        }
    }
    let deadline = timer.unwrap_or_else(|| tokio::time::Instant::now() + Duration::from_secs(wait));
    sleep(deadline, &WAKE).await
}

async fn sleep(
    deadline: tokio::time::Instant,
    wake: &tokio::sync::Notify,
) -> Option<tokio::time::Instant> {
    if deadline <= tokio::time::Instant::now() {
        return None;
    }
    tokio::select! {
        biased;
        _=tokio::time::sleep_until(deadline)=>None,
        _=wake.notified()=>Some(deadline),
    }
}

#[cfg(test)]
#[tokio::test]
async fn repeated_publications_keep_the_original_timer_and_cannot_starve_a_full_pass() {
    let wake = tokio::sync::Notify::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    for _ in 0..3 {
        wake.notify_one();
        assert_eq!(sleep(deadline, &wake).await, Some(deadline));
    }
    wake.notify_one();
    assert_eq!(sleep(tokio::time::Instant::now(), &wake).await, None);
}

/// A single operator reconciliation uses exactly the daemon's work path.
pub fn once(config: &Config, active: &dyn ActiveRelease) -> Result<()> {
    report(&tick(config, active)?)
}

pub(crate) fn report(tasks: &[Task]) -> Result<()> {
    println!(
        "{}",
        serde_json::to_string(tasks).map_err(|e| e.to_string())?
    );
    if tasks.iter().any(|t| t.error.is_some()) {
        return Err("one or more refresh jobs are blocked".into());
    }
    Ok(())
}
