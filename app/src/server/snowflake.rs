//! Service for one owner-provisioned Snowflake project. Every
//! controller serializes derived refreshes. The local
//! working directory holds only attested trees and ephemeral model caches.
mod api;
mod authority;
pub(in crate::server) use authority::{downstream_checks, view_proof};
mod bridge;
mod checks;
mod deploy;
mod provision;
mod routing;
pub use provision::provision;
pub use routing::{reconcile_views, retain};
mod record;
mod schedule;
#[cfg(test)]
mod tests;

use super::{
    deploy::snowflake::Layout,
    scheduler::{self, Task, Writer},
    Build, Config, Result,
};
use crate::{
    connectors::snowflake::publish::{Input, Release},
    release::Opened,
};
pub(crate) use api::{confirmed_bindings, Bindings};
use api::{Change, Store};
use bridge::{Bridge, Live};
use checks::Cut;
use record::{Operation, Record};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, MutexGuard},
};
use typeql_protocol::refresh::{
    fingerprint, Discovery, RefreshPlan, RefreshReceipt, ReleaseRequest,
};

pub const MODE: &str = "TYPEQL_SERVER_SNOWFLAKE";
// Administrative recovery must be able to inspect a release from the prior
// SDK. A serving process must only act on the build its image can run.
fn serving_build(record: &Record) -> Result<&Build> {
    let build = record.current().ok_or("server: no pinned build")?;
    if super::deploy::managed()
        && (crate::workspace::Workspace::BUILD_REVISION != Some(build.sdk.as_str())
            || std::env::var("TYPEQL_RELEASE_SDK").as_deref() != Ok(build.sdk.as_str()))
    {
        return Err("server: active Snowflake release requires a different SDK".into());
    }
    Ok(build)
}

const RETRIES: usize = 3;
const MOVED: &str = "stale: Snowflake writer, build or slice changed";

pub(crate) struct Server<B> {
    config: Config,
    context: String,
    bridge: B,
    control: Mutex<()>,
}
pub(crate) type Service = Server<Live>;

impl Service {
    pub(in crate::server) fn validate_bootstrap(&self, build: &Build) -> Result<()> {
        let (_, record) = self.initialized()?;
        if record.current().is_some()
            || record.operation.is_some()
            || !record.inputs.is_empty()
            || record.queue.current().is_some()
            || record.used.len() != 1
        {
            return Err("server: first PR requires an empty initialized generation".into());
        }
        let model = self.bridge.model(build)?;
        self.spec(&model, build, &record.generation)?;
        self.inputs(build, None)?;
        Ok(())
    }

    pub(crate) fn new(config: &Config) -> Result<Self> {
        config.validate()?;
        let first = authority::admit(config, |key| std::env::var(key).ok())?;
        if first.slot().is_some()
            && std::env::var_os("TYPEQL_SNOWFLAKE_OWNER")
                .as_deref()
                .map(std::path::Path::new)
                != config.snowflake_owner.as_deref()
        {
            return Err(
                "server: TYPEQL_SNOWFLAKE_OWNER must match the configured owner path".into(),
            );
        }
        if !config.adapter.is_file() {
            return Err("server: invalid adapter path".into());
        }
        Ok(Self::with(
            config,
            first,
            Live {
                config: config.clone(),
            },
        ))
    }
}

/// A verified active snapshot may cover a legacy supplier's accepted
/// prefix, even if those batches predate the HTTP publication log.
pub(super) fn opened(config: &Config) -> Result<Option<Opened>> {
    Ok(Service::new(config)?.initialized()?.1.active)
}

impl<B> Server<B> {
    fn with(config: &Config, first: Layout, bridge: B) -> Self {
        // Slots can be added later. Used assignments and the owner's exact
        // attestation are checked separately on every load.
        let context = fingerprint(&(
            &config.project,
            config.profile.as_str(),
            &config.scope,
            &config.read_scope,
            first,
        ));
        Self {
            config: config.clone(),
            context,
            bridge,
            control: Mutex::new(()),
        }
    }

    fn lock(&self) -> Result<MutexGuard<'_, ()>> {
        self.control
            .lock()
            .map_err(|_| "server: Snowflake control failed".into())
    }
}

/// A scheduler pass has one build, reader predecessor and writer slot.
/// During bootstrap its only eligible work is an already published source.
struct Fenced<'a, B> {
    server: &'a Server<B>,
    build: &'a Build,
    generation: &'a str,
    layout: &'a Layout,
    predecessor: Option<&'a str>,
    candidate: Option<&'a super::deploy::snowflake::Candidate>,
    bootstrap: bool,
}

impl<B: Store> Writer for Fenced<'_, B> {
    fn bootstrap(&self) -> bool {
        self.bootstrap
    }

    fn discover(&self, plan: &RefreshPlan) -> Result<Option<Discovery>> {
        api::validate(&self.server.config, self.layout, plan)?;
        self.server
            .bridge
            .discover(plan, self.layout.runs_schema.as_deref())
    }

    fn write(&self, plan: &RefreshPlan) -> Result<RefreshReceipt> {
        api::validate(&self.server.config, self.layout, plan)?;
        let fence = self.server.dispatch_for(
            self.build,
            self.generation,
            self.predecessor,
            plan,
            self.candidate,
        )?;
        let result = self.server.bridge.execute(&fence, plan);
        self.server.settle(&fence, plan, result)
    }
}

fn current_inputs(
    snapshot: &typeql_protocol::refresh::ReleaseSnapshot,
    bounds: &BTreeMap<String, u64>,
) -> bool {
    let mut seen = BTreeSet::new();
    for head in &snapshot.heads {
        let Some(input) = &head.definition.input else {
            continue;
        };
        if head.definition.history.is_none() {
            continue;
        }
        let [position] = head.positions.as_slice() else {
            return false;
        };
        if &position.address != input
            || position.generation != fingerprint(input)
            || bounds.get(&input.scan()) != Some(&position.version)
            || !seen.insert(input.scan())
        {
            return false;
        }
    }
    seen.len() == bounds.len()
}

impl<B: Bridge> Server<B> {
    fn request(&self, model: &B::Model, build: &Build) -> Result<ReleaseRequest> {
        let request = self.bridge.release(model, build, None)?;
        if request.scope != self.config.scope || request.build != build.build_id {
            return Err(
                "server: release request belongs to a different writer or saved tree".into(),
            );
        }
        deploy::placement(
            self.config.snowflake.as_deref().unwrap_or_default(),
            &request,
        )?;
        Ok(request)
    }

    fn inputs(&self, build: &Build, release: Option<&str>) -> Result<Vec<Input>> {
        let inputs = self.bridge.inputs(build, release)?;
        let mut sources = BTreeSet::new();
        for input in &inputs {
            if input.contract != release.unwrap_or(&build.build_id)
                || input.bootstrap != release.is_none()
                || input.generation != fingerprint(&input.address)
                || !sources.insert(input.address.scan())
            {
                return Err("server: input bindings differ from the trusted build".into());
            }
        }
        Ok(inputs)
    }

    /// Settle the durable attempt before consulting the export. A restart
    /// serving an already open release does not follow a new main.
    fn ready(&self) -> Result<Record> {
        self.reconcile()?;
        for _ in 0..RETRIES {
            let (revision, mut record) = self.initialized()?;
            if let Some(build) = record.current() {
                let model = self.bridge.model(build)?;
                let request = self.request(&model, build)?;
                let layout = api::layout(&self.config, record.writer(&record.generation)?)?;
                if !request
                    .targets
                    .values()
                    .all(|a| layout.contains(&layout.writer, a))
                {
                    return Err(MOVED.into());
                }
                if let Some(active) = &record.active {
                    if self
                        .bridge
                        .manifest(&model, build, &active.manifest.release, &request)?
                        != active.manifest
                    {
                        return Err(MOVED.into());
                    }
                    self.confirm_check(&record, active)?;
                }
                if self.config.snowflake_queue && !record.publish_queue {
                    record.publish_queue = true;
                    if !self.commit(revision, &record, Change::Save)? {
                        continue;
                    }
                }
                return Ok(record);
            }
            let main = self.bridge.initial_build()?;
            let model = self.bridge.model(&main)?;
            let spec = self.spec(&model, &main, &record.generation)?;
            let writer = record.writer(&record.generation)?;
            if api::layout(&self.config, writer)? != &spec.layout
                || self.bridge.initial_build()? != main
            {
                return Err(MOVED.into());
            }
            let inputs = self.inputs(&main, None)?;
            record.bind(&inputs)?;
            record.pinned = Some(main);
            record.publish_queue = self.config.snowflake_queue;
            if self.commit(revision, &record, Change::Inputs)? {
                return Ok(record);
            }
        }
        Err(MOVED.into())
    }

    pub fn start(&self) -> Result<()> {
        let _guard = self.lock()?;
        self.ready().map(drop)
    }

    /// Prepare all targets, including unscheduled ones, in the closed slot.
    /// Always confirm the saved tree, the measured cut and the owner views
    /// before the single atomic activation visible to readers.
    pub fn open_first(&self) -> Result<Opened> {
        self.open_checked(None, |_| self.bridge.main())
    }

    pub(in crate::server) fn open_checked(
        &self,
        candidate: Option<&Build>,
        confirm: impl FnOnce(&Opened) -> Result<Build>,
    ) -> Result<Opened> {
        let _guard = self.lock()?;
        let initial = self.ready()?;
        if let Some(active) = initial.active {
            if active.build != self.bridge.main()?
                || candidate.is_some_and(|c| {
                    c.tree != active.build.tree
                        || c.build_id != active.build.build_id
                        || c.sdk != active.build.sdk
                })
            {
                return Err(MOVED.into());
            }
            return Ok(active);
        }
        let main = match candidate {
            Some(c) => c.clone(),
            None => self.bridge.main()?,
        };
        if initial.current() != Some(&main) {
            return Err(MOVED.into());
        }
        let model = self.bridge.model(&main)?;
        let spec = self.spec(&model, &main, &initial.generation)?;
        let layout = &spec.layout;
        let writer = Fenced {
            server: self,
            build: &main,
            generation: &initial.generation,
            layout,
            predecessor: None,
            candidate: None,
            bootstrap: false,
        };
        let tasks = self
            .bridge
            .refresh(&model, &main, &spec.request, &writer, true, None)?;
        for task in &tasks {
            if let Some(error) = &task.error {
                return Err(format!("cannot prepare {}: {error}", task.target));
            }
        }
        let (mut revision, record) = self.initialized()?;
        if record.pinned.as_ref() != Some(&main) || record.generation != initial.generation {
            return Err(MOVED.into());
        }
        let runs = layout.runs_schema.as_deref();
        let snapshot = self.bridge.inspect(&spec.request, runs)?;
        // A bootstrap publisher may already have admitted another batch
        // after Stage. A release must have consumed the whole guarded prefix.
        if !record.inputs.is_empty() {
            let bounds = self.bridge.upper_bounds(revision)?;
            if !bounds.keys().eq(record.inputs.keys()) || !current_inputs(&snapshot, &bounds) {
                return Err("stale: first release needs a newer supplier prefix".into());
            }
        }
        api::attest(
            &self.config,
            record.writer(&record.generation)?,
            &spec.manifest,
            &snapshot,
        )?;
        let check = self.measure_cut(
            &mut revision,
            record,
            Cut {
                model: &model,
                build: &main,
                generation: &initial.generation,
                request: &spec.request,
                snapshot: &snapshot,
                candidate: true,
            },
        )?;
        let mut opened = Opened {
            build: main.clone(),
            generation: initial.generation,
            manifest: spec.manifest.clone(),
            slice_id: fingerprint(&snapshot),
            snapshot,
            run_id: check.accepted()?,
        };
        let (current, mut next) = self.initialized()?;
        if current != revision
            || next.pinned.as_ref() != Some(&main)
            || next.operation.is_some()
            || next.candidate_check.as_ref() != Some(&check)
        {
            return Err(MOVED.into());
        }
        self.confirm_check(&next, &opened)?;
        let current_model = self.bridge.model(&main)?;
        if self.spec(&current_model, &main, &opened.generation)? != spec
            || self
                .bridge
                .release(&current_model, &main, Some(opened.snapshot.clone()))?
                != spec.request
            || self.bridge.inspect(&spec.request, runs)? != opened.snapshot
        {
            return Err(MOVED.into());
        }
        let inputs = self.inputs(&main, Some(&opened.manifest.release))?;
        next.bind(&inputs)?;
        next.retain_owner(&self.config)?;
        next.opening_tasks(&opened, &tasks)?;
        // The merge commit may differ from the tested commit, but the
        // attested export, SDK, saved build and measured cut must not.
        let actual = confirm(&opened)?;
        if candidate.is_some() {
            opened.build.commit = actual.commit.clone();
            opened.manifest.commit = actual.commit.clone();
        }
        if opened.build != actual {
            return Err(MOVED.into());
        }
        next.active = Some(opened.clone());
        next.pinned = None;
        next.opening = next.candidate_check.take();
        next.checks = next.opening.clone();
        let release = Release {
            expected: None,
            generation: &opened.generation,
            manifest: &opened.manifest,
        };
        if self.bridge.main()? != opened.build
            || !self.commit(revision, &next, Change::Open(release, &opened.snapshot))?
        {
            return Err(MOVED.into());
        }
        Ok(opened)
    }

    pub fn tick(&self, explicit: Option<&str>) -> Result<Vec<Task>> {
        self.pass(explicit)
    }

    fn pass(&self, explicit: Option<&str>) -> Result<Vec<Task>> {
        let _guard = self.lock()?;
        let (_, prior) = self.reconcile()?;
        if prior.queue.paused() {
            return scheduler::paused(explicit);
        }
        let build = serving_build(&prior)?;
        let active = prior.active.as_ref();
        if explicit.is_some() && active.is_none() {
            return Err("no active release".into());
        }
        let model = self.bridge.model(build)?;
        let request = self.request(&model, build)?;
        if explicit.is_some_and(|name| !request.targets.contains_key(name)) {
            return Err("unknown refresh target in this release".into());
        }
        let layout = api::layout(&self.config, prior.writer(&prior.generation)?)?;
        let bootstrap = active.is_none();
        let writer = Fenced {
            server: self,
            build,
            generation: &prior.generation,
            layout,
            bootstrap,
            predecessor: active.map(|a| a.manifest.release.as_str()),
            candidate: None,
        };
        let tasks = self
            .bridge
            .refresh(&model, build, &request, &writer, false, explicit)?;
        self.record_tasks(&prior, &tasks)?;

        if let (Some(active), None, Some(interval)) =
            (active, explicit, self.config.data_tests_every)
        {
            // A timer that hasn't expired needs no new database cut.
            // Recheck the due time against the live journal before doing work.
            let due = |record: &Record| -> Result<bool> {
                let last = record.checks.as_ref().filter(|c| {
                    c.generation == prior.generation && c.report.build_id == build.build_id
                });
                let now = scheduler::now()?;
                Ok(last.is_none_or(|c| now.saturating_sub(c.finished_at) >= interval))
            };
            if !due(&prior)? {
                return Ok(tasks);
            }
            let (mut revision, record) = self.initialized()?;
            if record.active.as_ref() != Some(active) {
                return Err(MOVED.into());
            }
            if due(&record)? {
                let snapshot = self
                    .bridge
                    .inspect(&request, layout.runs_schema.as_deref())?;
                let checked = self.measure_cut(
                    &mut revision,
                    record,
                    Cut {
                        model: &model,
                        build,
                        generation: &prior.generation,
                        request: &request,
                        snapshot: &snapshot,
                        candidate: false,
                    },
                )?;
                if !checked.report.outcome.permits_release() {
                    eprintln!(
                        "typeql-server: scheduled data checks {:?} on slice {}",
                        checked.report.outcome, checked.report.slice_id
                    );
                }
            }
        }
        Ok(tasks)
    }
}

impl<B: Store> Server<B> {
    pub fn probe(&self) -> Result<Value> {
        let (revision, record) = self.initialized()?;
        let build = serving_build(&record)?;
        Ok(
            json!({"status":"ready","revision":revision,"release_open":record.active.is_some(),
            "build_id":build.build_id}),
        )
    }

    pub fn status(&self) -> Result<Value> {
        let mode = if self
            .config
            .snowflake
            .iter()
            .flatten()
            .next()
            .is_some_and(|l| l.slot().is_some())
        {
            "production"
        } else {
            "test"
        };
        let (revision, record) = self.load()?;
        let Some(record) = record else {
            return Ok(
                json!({"profile":"snowflake","mode":mode,"revision":revision,"initialized":false}),
            );
        };
        let mut record = record;
        let ingest = record
            .active
            .iter()
            .flat_map(|opened| &opened.snapshot.heads)
            .map(|head| &head.definition)
            .filter(|d| d.history.is_some() && d.input.is_some())
            .map(|d| (d.target.clone(), d.clone()))
            .collect::<BTreeMap<_, _>>();
        if !ingest.is_empty() {
            let writer = record.writer(&record.generation)?;
            let names = ingest.keys().map(String::as_str).collect::<Vec<_>>();
            let heads = self
                .bridge
                .ingest_heads(writer.runs_schema.as_deref(), &names)?;
            if self.load()?.0 != revision {
                return Err(MOVED.into());
            }
            record.observe_ingest(ingest, heads)?;
        }
        let mut summary = record.schedule()?;
        for (key, checked) in [
            ("checks", &record.checks),
            ("candidate_checks", &record.candidate_check),
        ] {
            if let Some(check) = checked
                .as_ref()
                .filter(|c| !c.report.outcome.permits_release())
            {
                summary[key]["issues"] = json!(self.check_issues(check)?);
            }
        }
        let metadata = json!({
            "profile":"snowflake","mode":mode,"revision":revision,"initialized":true,
            "increments_paused": record.queue.paused(),
            "generation":record.generation,"pinned":record.pinned.as_ref().map(|b|&b.build_id),
            "release":record.active.as_ref().map(|a|json!({
                "release":a.manifest.release,"build_id":a.build.build_id,
                "commit":a.build.commit,"slice":a.slice_id,"run_id":a.run_id})),
            "pending":record.operation.as_ref().map(|o|json!({
                "target":o.plan.definition.target,"plan_id":o.plan.plan_id,"generation":o.generation,
                "build_id":o.build.build_id})),
            "last_completed":record.completed,"last_revoked":record.revoked
        });
        if let (Some(summary), Value::Object(metadata)) = (summary.as_object_mut(), metadata) {
            summary.extend(metadata);
        }
        Ok(summary)
    }
}

/// The daemon loop: the tick of `--once` on a blocking thread, because the
/// shared writer state is reached through its own runtime.
pub(crate) async fn run(service: Arc<Service>) {
    loop {
        let server = service.clone();
        let result = tokio::task::spawn_blocking(move || {
            let tasks = server.pass(None);
            if server.config.deployments()
                && !super::deploy::managed()
                && server.deploy(&["--deploy-once"]).is_err()
            {
                eprintln!("typeql-server: Snowflake deployment queue unavailable");
            }
            tasks
        })
        .await;
        let tasks = result.as_ref().ok().and_then(|r| r.as_deref().ok());
        scheduler::rest(&service.config, tasks).await;
    }
}

/// Operator commands for Snowflake. Call them outside an async
/// runtime. Commands without a safe Snowflake path are refused.
pub fn command(config: &Config, options: &[String]) -> Result<()> {
    let options: Vec<&str> = options.iter().map(String::as_str).collect();
    let service = Service::new(config)?;
    let value = match options.as_slice() {
        ["--enqueue-pr", _] | ["--pr-status", _] | ["--deploy-once"] => service.deploy(&options)?,
        ["--init"] => service.initialize()?,
        ["--status"] => service.status()?,
        ["--check"] => {
            super::http::credentials(config)?;
            return service.start();
        }
        ["--open-first"] | ["--open-first-pr", _, _] => {
            let opened = match options.as_slice() {
                [_, number, head] => super::deploy::github::open_pr(
                    config,
                    &service,
                    number.parse().map_err(|_| "invalid PR number")?,
                    head,
                )?,
                _ => service.open_first()?,
            };
            json!({
                "release": opened.manifest.release, "commit": opened.build.commit,
                "slice": opened.slice_id, "run_id": opened.run_id,
            })
        }
        ["--once"] => return scheduler::report(&service.tick(None)?),
        ["--refresh", target] => {
            let target: &str = target;
            let task = scheduler::explicit(service.tick(Some(target))?, target)?;
            serde_json::to_value(task).map_err(|e| e.to_string())?
        }
        _ => return Err("server: this command is not available in this Snowflake profile".into()),
    };
    println!("{value}");
    Ok(())
}
