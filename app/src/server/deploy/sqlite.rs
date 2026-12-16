//! Use the server's real generation, planner, verification and writer fence.
//! SQLite addresses a whole managed database, so one changed target needs
//! a private snapshot of the file. A report-only PR does not copy it.
use super::{Active, Build, Config, Intent, Journal, Plan, PullRequests, Releases, Result};
use crate::model_builder::ModelBuilder;
use crate::release;
use crate::saved::{SavedReply, SavedRequest};
use crate::server::{generation, scheduler, Runner};
use rusqlite::{Connection, OpenFlags, Transaction};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use typeql_protocol::refresh::{
    fingerprint, Address, Position, RefreshReceipt, RefreshRequest, ReleaseSnapshot,
};

pub(super) struct Driver<'a>(release::Releases<'a>);

impl<'a> Driver<'a> {
    pub fn new(
        config: &'a Config,
        journal: &'a Journal,
        repository: &'a impl PullRequests,
    ) -> Self {
        Self(release::Releases {
            config,
            journal,
            repository,
        })
    }
}

fn active(tx: &Transaction<'_>) -> Result<release::Opened> {
    release::active(tx)?.ok_or_else(|| "deploy: first open a trusted main".into())
}

// An explicit catch-up is ordinary active work. Never redirect a request
// planned for the predecessor to a newer deployment with the same target.
struct Predecessor<'a>(&'a str);
impl scheduler::ActiveRelease for Predecessor<'_> {
    fn current(&self, tx: &Transaction<'_>) -> Result<Option<(Build, String)>> {
        let opened = active(tx)?;
        if opened.manifest.release != self.0 {
            return Err("stale: explicit catch-up requires the same predecessor".into());
        }
        Ok(Some((opened.build, opened.generation)))
    }
    fn model(&self, config: &Config, build: &Build) -> Result<Arc<ModelBuilder>> {
        release::model(config, build)
    }
}

impl Releases for Driver<'_> {
    fn active(&self, tx: &Transaction<'_>) -> Result<Active> {
        // release::active also verifies the installed generation. Its heads
        // may have moved after a successful switch with a lost reply.
        let opened = active(tx)?;
        Ok(Active {
            build: opened.build,
            generation: opened.generation,
            data_run: opened.run_id,
            release: opened.manifest.release,
            slice_id: opened.slice_id,
        })
    }

    fn inputs(&self, _: &Transaction<'_>) -> Result<BTreeMap<String, u64>> {
        let Some(path) = std::env::var_os("TYPEQL_REFRESH_RAW") else {
            return Ok(BTreeMap::new());
        };
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|_| "deploy: cannot read input registry")?;
        let registry =
            std::env::var("TYPEQL_REFRESH_BATCHES").unwrap_or_else(|_| "raw.BATCHES".into());
        let (_, table) = registry
            .split_once('.')
            .ok_or("deploy: invalid registry address")?;
        boundaries(&db, table)
    }

    fn prepare(
        &self,
        build: &Build,
        previous: &str,
        tests: String,
        planned: impl FnOnce(Plan) -> Result<()>,
    ) -> Result<Intent> {
        let publisher = &self.0;
        let config = publisher.config;
        let (old, inputs) = publisher
            .journal
            .transaction(|tx| Ok((active(tx)?, self.inputs(tx)?)))?;
        if old.manifest.release != previous {
            return Err("stale: predecessor changed".into());
        }
        let source = generation(config, &old.generation)?;
        let current = release::model(config, &old.build)?;
        let request = release::request(config, &current, None)?;
        let runner = Runner::new(config, Some(&source))?;
        let snapshot = runner.inspect_release(&request)?;
        if release::request(config, &current, Some(snapshot.clone()))? != request {
            return Err("stale: active model changed".into());
        }
        let model = release::model(config, build)?;
        // Managed definitions alone do not describe unmanaged aliases or
        // new/retired read equations. Compare both saved binding sets before
        // assigning the active file to a report candidate.
        let bindings = |model: &ModelBuilder, expected: &Build| {
            let SavedReply::ReadBindings { build, bindings } = model.execute_saved(
                SavedRequest::ReadBindings {
                    profile: config.profile,
                },
                || false,
            )?
            else {
                return Err("deploy: missing saved read bindings".to_string());
            };
            if build != expected.build_id {
                return Err("stale: build changed while planning bindings".to_string());
            }
            Ok(bindings)
        };
        let changed = bindings(&current, &old.build)? != bindings(&model, build)?;
        let plan = changes(config, &model, &snapshot, &inputs, changed)?;
        let reuse = plan.isolated.is_empty();
        let resets = plan.resets.clone();
        planned(plan)?;
        let candidate = if reuse {
            // The scheduler remains the only writer on the active database.
            refresh_shared(&snapshot.heads, &inputs, |target| {
                let task = scheduler::run_explicit(config, target, &Predecessor(previous))?;
                if let Some(error) = task.error {
                    return Err(format!("deploy: explicit refresh {target} failed: {error}"));
                }
                if task.plan_id.is_none() {
                    return Err(format!("deploy: no receipt for explicit refresh {target}"));
                }
                Ok(())
            })?;
            caught_up(&runner.inspect_release(&request)?, &inputs)?;
            publisher.prepare_reused(build, previous)?
        } else {
            let candidate = publisher.prepare(build, Some(previous))?;
            if candidate.database == source || candidate.reused {
                return Err("deploy: a changed definition requires a private generation".into());
            }
            let prepared = scheduler::prepare_candidate_with_resets(
                config,
                &model,
                build,
                &candidate.database,
                &resets,
            )?;
            caught_up(&prepared, &inputs)?;
            candidate
        };
        let checked = publisher.verify(&candidate)?;
        caught_up(&checked.snapshot, &inputs)?;
        if candidate.reused != reuse
            || checked.generation != candidate.generation
            || checked.build != *build
            || checked.manifest.release != candidate.release
            || checked.run_id.is_empty()
            || checked.slice_id != fingerprint(&checked.snapshot)
        {
            return Err("deploy: incomplete or mismatched release checks".into());
        }
        Ok(Intent {
            release: candidate.release,
            slice_id: checked.slice_id,
            generation: checked.generation,
            reused: candidate.reused,
            project_run: tests,
            data_run: checked.run_id,
            inputs,
        })
    }

    fn switch(
        &self,
        build: &Build,
        intent: &Intent,
        before: impl FnOnce(&Transaction<'_>) -> Result<()>,
    ) -> Result<()> {
        self.0.open_with(&intent.release, |tx, opened| {
            if opened.generation != intent.generation
                || opened.build != *build
                || opened.manifest.release != intent.release
                || opened.slice_id != intent.slice_id
                || opened.run_id != intent.data_run
            {
                return Err("deploy: checked evidence changed".into());
            }
            before(tx)
        })?;
        Ok(())
    }
}

// BATCHES is immutable and journal.transaction excludes all publishers.
// Part completeness, formats, content and history are verified by the
// existing discovery and data-test adapters. Here we pin the upper bounds.
fn boundaries(db: &Connection, table: &str) -> Result<BTreeMap<String, u64>> {
    let name = table.replace('"', "\"\"");
    let mut statement = db
        .prepare(&format!(
            "SELECT source,min(batch_id),max(batch_id),count(DISTINCT batch_id)
         FROM \"{name}\" GROUP BY source"
        ))
        .map_err(|_| "deploy: cannot read BATCHES")?;
    let rows = statement
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })
        .map_err(|_| "deploy: cannot read input bounds")?;
    let mut result = BTreeMap::new();
    for row in rows {
        let (source, first, last, count) = row.map_err(|_| "deploy: malformed input bound")?;
        if first != 1 || last != count {
            return Err(format!("deploy: gap in published batches for {source}"));
        }
        result.insert(source, last as u64);
    }
    Ok(result)
}

// Head receipts include transitive positions. Sorting by cut size puts
// upstream targets first even when their names sort after consumers.
fn refresh_shared(
    heads: &[RefreshReceipt],
    inputs: &BTreeMap<String, u64>,
    mut run: impl FnMut(&str) -> Result<()>,
) -> Result<()> {
    let mut ordered = heads.iter().collect::<Vec<_>>();
    ordered.sort_by_key(|head| head.positions.len() + head.ancestors.len());
    let mut advanced = BTreeSet::new();
    for head in ordered {
        head.validate_history_evidence()?;
        let pending = if let Some(source) = &head.definition.input {
            let name = format!("{}.{}", source.database, source.table);
            let latest = inputs
                .get(&name)
                .ok_or_else(|| format!("deploy: missing published input {name}"))?;
            let applied = head
                .positions
                .iter()
                .find(|p| p.address == *source)
                .ok_or("deploy: missing applied source position")?;
            if applied.version > *latest {
                return Err("stale: published inputs advanced during preparation".into());
            }
            applied.version < *latest
        } else {
            false
        };
        let stale = head.positions.iter().chain(&head.ancestors).any(|p| {
            advanced.contains(&p.address)
                || heads
                    .iter()
                    .any(|h| h.publication.address == p.address && h.publication != *p)
        });
        if pending || stale {
            run(&head.definition.target)?;
            advanced.insert(head.publication.address.clone());
        }
    }
    Ok(())
}

fn caught_up(snapshot: &ReleaseSnapshot, inputs: &BTreeMap<String, u64>) -> Result<()> {
    refresh_shared(&snapshot.heads, inputs, |target| {
        Err(format!(
            "stale: {target} has not reached the verified inputs"
        ))
    })
}

pub(super) fn pause() -> Option<Position> {
    std::env::var("TYPEQL_REFRESH_PAUSED_AT")
        .ok()
        .and_then(|v| serde_json::from_str(&v).ok())
}

fn plan_transition(
    plan: &mut Plan,
    head: &RefreshReceipt,
    next: Option<&Address>,
    inputs: &BTreeMap<String, u64>,
    pause: Option<Position>,
) -> Result<()> {
    let source = head
        .definition
        .input
        .as_ref()
        .ok_or("deploy: missing old source")?;
    let pause = pause.ok_or("deploy: changed input requires a coordinated supplier pause")?;
    let name = format!("{}.{}", source.database, source.table);
    if pause.address != *source
        || !head.positions.contains(&pause)
        || inputs.get(&name) != Some(&pause.version)
        || plan.paused_at.as_ref().is_some_and(|p| p != &pause)
    {
        return Err("deploy: pause does not match applied input".into());
    }
    let next = next.ok_or("deploy: cannot reset history to a derived target")?;
    if next != source {
        let name = format!("{}.{}", next.database, next.table);
        if !inputs.contains_key(&name) {
            return Err(format!("deploy: missing initial snapshot for {name}"));
        }
        plan.resets.insert(head.definition.target.clone());
    }
    plan.paused_at = Some(pause);
    Ok(())
}

fn changes(
    config: &Config,
    model: &ModelBuilder,
    active: &ReleaseSnapshot,
    inputs: &BTreeMap<String, u64>,
    bindings_changed: bool,
) -> Result<Plan> {
    let request = release::request(config, model, None)?;
    let mut changed = BTreeSet::<Address>::new();
    let mut dependencies = BTreeMap::<Address, BTreeSet<Address>>::new();
    let mut plan = Plan {
        bindings_changed,
        ..Plan::default()
    };
    for applied in &active.heads {
        let address = &applied.publication.address;
        if request.targets.get(&applied.definition.target) != Some(address) {
            changed.insert(address.clone());
            plan.retired.push(applied.definition.target.clone());
        }
        dependencies.entry(address.clone()).or_default().extend(
            applied
                .positions
                .iter()
                .chain(&applied.ancestors)
                .map(|p| p.address.clone()),
        );
    }
    for (target, address) in &request.targets {
        let request = RefreshRequest {
            target: target.clone(),
            scope: Some(config.scope.clone()),
            dialect: config.profile.as_str().into(),
            full: false,
            reset: false,
            discovery: None,
        };
        let SavedReply::RefreshPlan(next) = model.execute_saved(
            SavedRequest::RefreshPlan {
                request: Box::new(request.clone()),
                base_only: false,
            },
            || false,
        )?
        else {
            return Err("deploy: invalid static refresh plan".into());
        };
        next.validate()?;
        if next.request != request
            || next.definition.address != *address
            || next.compiler != typeql_core::ENGINE_HASH
        {
            return Err("deploy: static plan does not match the candidate".into());
        }
        dependencies
            .entry(address.clone())
            .or_default()
            .extend(next.reads.iter().cloned());
        let applied = active
            .heads
            .iter()
            .find(|h| h.publication.address == *address);
        if applied.is_none_or(|h| h.definition != next.definition) {
            changed.insert(address.clone());
        }
        if let Some(head) = applied {
            let old = &head.definition;
            if old.input.is_some()
                && (next.definition.input != old.input
                    || next.definition.contract != old.contract
                    || next.definition.fact != old.fact
                    || next.definition.history != old.history
                    || ((old.fact.is_some() || old.history.is_some())
                        && next.definition.slots != old.slots))
            {
                plan_transition(
                    &mut plan,
                    head,
                    next.definition.input.as_ref(),
                    inputs,
                    pause(),
                )?;
            }
        }
    }
    propagate(&dependencies, &mut changed);
    for (target, address) in &request.targets {
        if changed.contains(address) {
            plan.affected.push(target.clone());
        }
    }
    placement(&mut plan, request.targets.into_keys());
    Ok(plan)
}

fn placement(plan: &mut Plan, targets: impl Iterator<Item = String>) {
    if !plan.bindings_changed && plan.affected.is_empty() && plan.retired.is_empty() {
        plan.reused.extend(targets);
    } else {
        plan.isolated.extend(targets);
    }
}

fn propagate(dependencies: &BTreeMap<Address, BTreeSet<Address>>, changed: &mut BTreeSet<Address>) {
    loop {
        let prior = changed.len();
        for (target, reads) in dependencies {
            if !reads.is_disjoint(changed) {
                changed.insert(target.clone());
            }
        }
        if changed.len() == prior {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn position(table: &str, version: u64) -> Position {
        Position {
            address: Address {
                database: if table == "RAW" || table == "NEW" {
                    "raw".into()
                } else {
                    "dwh".into()
                },
                table: table.into(),
            },
            generation: "initial".into(),
            version,
        }
    }

    fn head(target: &str, version: u64, from: Position) -> RefreshReceipt {
        use serde_json::json;
        let raw = from.address.database == "raw";
        let publication = position(target, version);
        serde_json::from_value(json!({
            "version":typeql_protocol::refresh::VERSION,"plan_id":"plan",
            "scope":{"connection":"sqlite","role":"writer","policy":"all"},
            "definition":{"target":target,"address":publication.address,
                "key":["id"],"domain":"domain","slots":[],"contract":"contract",
                "input":raw.then_some(&from.address),"mode":if raw {"ingest"}else{"full"}},
            "publication":publication,"positions":[from],"ancestors":[],
            "completed_at":1,"breaking":false,"counters":typeql_protocol::refresh::Counters::default(),"results":[]
        })).unwrap()
    }

    #[test]
    fn report_catches_up_unscheduled_consumers_through_the_active_writer() {
        let mut final_head = head("A", 1, position("B", 1));
        final_head.ancestors = vec![position("H", 1), position("RAW", 1)];
        let mut late = head("B", 1, position("H", 1));
        late.ancestors = vec![position("RAW", 1)];
        let history = head("H", 2, position("RAW", 2));
        let heads = [final_head, late, history];
        assert!(heads[1].definition.every.is_none());
        for (latest, expected) in [(2, vec!["B", "A"]), (3, vec!["H", "B", "A"])] {
            let mut scheduled = Vec::new();
            refresh_shared(&heads, &[("raw.RAW".into(), latest)].into(), |t| {
                scheduled.push(t.to_owned());
                Ok(())
            })
            .unwrap();
            assert_eq!(scheduled, expected);
        }
        let failed = refresh_shared(&heads, &[("raw.RAW".into(), 2)].into(), |t| {
            Err(format!("failed {t}"))
        });
        assert_eq!(failed.unwrap_err(), "failed B");
    }

    #[test]
    fn only_a_moved_source_at_the_exact_paused_boundary_can_reset() {
        let old = position("RAW", 4);
        let receipt = head("H", 4, old.clone());
        let next = position("NEW", 1);
        let inputs = [("raw.RAW".into(), 4), ("raw.NEW".into(), 1)].into();
        let mut plan = Plan::default();
        for pause in [None, Some(next.clone()), Some(position("RAW", 3))] {
            assert!(
                plan_transition(&mut plan, &receipt, Some(&next.address), &inputs, pause).is_err()
            );
        }
        let pending = [("raw.RAW".into(), 5), ("raw.NEW".into(), 1)].into();
        assert!(plan_transition(
            &mut plan,
            &receipt,
            Some(&next.address),
            &pending,
            Some(old.clone())
        )
        .is_err());
        plan_transition(
            &mut plan,
            &receipt,
            Some(&old.address),
            &inputs,
            Some(old.clone()),
        )
        .unwrap();
        assert!(plan.resets.is_empty());
        plan_transition(
            &mut plan,
            &receipt,
            Some(&next.address),
            &inputs,
            Some(old.clone()),
        )
        .unwrap();
        assert_eq!(plan.paused_at, Some(old));
        assert_eq!(plan.resets, ["H".to_owned()].into());
    }

    #[test]
    fn retiring_a_target_or_changing_an_alias_prevents_reuse() {
        for mut plan in [
            Plan {
                retired: vec!["retired".into()],
                ..Plan::default()
            },
            Plan {
                bindings_changed: true,
                ..Plan::default()
            },
        ] {
            placement(&mut plan, std::iter::once("kept".to_owned()));
            assert!(plan.reused.is_empty());
            assert_eq!(plan.isolated, ["kept"]);
        }
    }

    #[test]
    fn multipart_registry_pins_complete_prefix_and_detects_gaps() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE BATCHES(source,batch_id,version);
            INSERT INTO BATCHES VALUES('raw.X',1,1),('raw.X',2,0),('raw.X',2,1);",
        )
        .unwrap();
        assert_eq!(boundaries(&db, "BATCHES").unwrap()["raw.X"], 2);
        db.execute("INSERT INTO BATCHES VALUES('raw.X',4,1)", [])
            .unwrap();
        assert!(boundaries(&db, "BATCHES").is_err());
    }
    #[test]
    fn changes_reach_transitive_consumers_but_not_siblings() {
        let a = |table: &str| Address {
            database: "dwh".into(),
            table: table.into(),
        };
        let dependencies = [
            (a("A"), [a("B")].into()),
            (a("B"), [a("C")].into()),
            (a("X"), [a("Y")].into()),
        ]
        .into();
        let mut changed = [a("C")].into();
        propagate(&dependencies, &mut changed);
        assert_eq!(changed, [a("A"), a("B"), a("C")].into());
    }
}
