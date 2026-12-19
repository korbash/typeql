//! Physical results and the schema owner's recoverable, sequential cutover.
//! Inputs are approved slot mappings and an independent catalog readback.
//! This module does not connect to a warehouse or grant privileges.
use super::{
    authority::{attestations, Attestation, Mapping},
    Config, Layout, Result,
};
use crate::connectors::snowflake::{inline::physical_name, provision as sql};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use typeql_protocol::refresh::{Address, Definition, Mode};

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Physical {
    pub definition: Definition,
    pub compiler: String,
    pub reads: Vec<Address>,
}
pub(super) fn shareable(d: &Definition) -> bool {
    !d.view && d.input.is_none() && d.mode == Mode::Full && d.every.is_none()
}

// A stable primary key alone is insufficient. Every selected dependency
// must have the same compiler, equations, readers and accepted contract.
// Ordinary sources have no immutable receipt, so they stop this proof.
pub(super) fn eligible(old: &Attestation, new: &Attestation) -> Result<BTreeSet<Address>> {
    let index = |entry: &Attestation| {
        entry
            .bindings
            .iter()
            .map(|m| m.writer.clone())
            .collect::<BTreeSet<_>>()
    };
    if index(old).len() != old.bindings.len() || index(new).len() != new.bindings.len() {
        return Err("duplicate slot binding".into());
    }
    let mut matched = BTreeSet::new();
    loop {
        let before = matched.len();
        for m in &new.bindings {
            if matched.contains(&m.writer) || m.binding.is_none() {
                continue;
            }
            let Some(prior) = old
                .bindings
                .iter()
                .find(|p| p.writer == m.writer && p.binding == m.binding)
            else {
                continue;
            };
            let reads = match (&m.result, &prior.result, &m.view, &prior.view) {
                (Some(a), Some(b), None, None)
                    if a == b
                        && shareable(&a.definition)
                        && a.compiler == typeql_core::ENGINE_HASH =>
                {
                    &a.reads
                }
                (None, None, Some(a), Some(b))
                    if a.definition == b.definition
                        && a.query == b.query
                        && a.check == b.check
                        && a.reads == b.reads
                        && a.formats == b.formats =>
                {
                    if m.history_registry && prior.history_registry && !a.formats.is_empty() {
                        matched.insert(m.writer.clone());
                        continue;
                    }
                    &a.reads
                }
                _ => continue,
            };
            if reads.iter().all(|r| matched.contains(r)) {
                matched.insert(m.writer.clone());
            }
        }
        if before == matched.len() {
            break;
        }
    }
    Ok(matched)
}

pub(super) fn addresses(
    config: &Config,
    layout: &Layout,
    id: &str,
) -> Result<BTreeMap<Address, String>> {
    let mut out = BTreeMap::new();
    if layout.slot().is_none() || config.snowflake_owner.as_ref().is_none_or(|p| !p.is_file()) {
        return Ok(out);
    }
    // During offline planning the new slot is not in the owner's file yet.
    if let Some(entry) = attestations(config)?.remove(id) {
        for m in entry.bindings {
            if m.result.is_some() && m.reader.table != layout.reader_table(&m.writer.table)? {
                if !physical_name(&m.reader.table, &m.writer.table)
                    || !layout.contains(&layout.reader, &m.reader)
                    || out.insert(m.writer, m.reader.table).is_some()
                {
                    return Err("server: invalid retained result".into());
                }
            }
        }
    }
    Ok(out)
}

fn direct(layout: &Layout, m: &Mapping) -> Result<sql::Object> {
    let d = &m
        .result
        .as_ref()
        .ok_or("missing physical contract")?
        .definition;
    if d.view
        || m.view.is_some()
        || d.address != m.writer
        || !layout.contains(&layout.writer, &m.writer)
        || !layout.contains(&layout.reader, &m.reader)
        || !physical_name(&m.reader.table, &m.writer.table)
        || typeql_protocol::read_manifest::stream_key(&m.writer)
    {
        return Err("invalid direct view mapping".into());
    }
    let target = sql::relations(d)?
        .into_iter()
        .find(|r| r.kind == "target")
        .ok_or("missing target")?;
    Ok(target.view(&layout.writer, &m.reader))
}

/// Opt-in before provisioning, on a quiescent input cut. Never issue CREATE
/// TABLE for retained addresses. Verify again against the actual manifest and
/// receipts while reserving and opening. A new write needs a fresh result.
pub fn retain(config: &Config, plan: &mut Value, id: &str) -> Result<()> {
    let old = attestations(config)?
        .remove(id)
        .ok_or("missing prior owner slot")?;
    let mut entries: Vec<Attestation> =
        serde_json::from_value(plan["owner"].clone()).map_err(|e| e.to_string())?;
    for entry in &mut entries {
        if entry.generation == old.generation {
            continue;
        }
        let mut kept = BTreeSet::new();
        let same = eligible(&old, entry)?;
        let slot = plan["slots"]
            .as_array_mut()
            .ok_or("missing slots")?
            .iter_mut()
            .find(|s| s["slot"] == entry.generation)
            .ok_or("missing candidate slot")?;
        for m in &mut entry.bindings {
            let Some(result) = &m.result else { continue };
            if !same.contains(&m.writer) {
                continue;
            }
            let prior = old
                .bindings
                .iter()
                .find(|b| b.writer == m.writer)
                .ok_or("missing old writer")?;
            m.reader = prior.reader.clone();
            let view = direct(&entry.layout, m)?;
            let target = &result.definition.target;
            kept.insert(target.clone());
            let current = slot["views"]
                .as_array_mut()
                .ok_or("missing views")?
                .iter_mut()
                .find(|v| v["target"] == *target)
                .ok_or("missing direct view")?;
            *current = json!(view);
        }
        slot["tables"]
            .as_array_mut()
            .ok_or("missing tables")?
            .retain(|v| v["target"].as_str().is_none_or(|n| !kept.contains(n)));
        slot["retained"] = json!(kept);
    }
    plan["owner"] = json!(entries);
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Path {
    source: Address,
    columns: Vec<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    address: Address,
    actual: Option<Path>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Readback {
    previous: Option<String>,
    candidate: String,
    views: Vec<Observation>,
}
struct Route {
    path: Path,
    ddl: String,
}
type Inventory = BTreeMap<Address, Route>;
fn inventory(entry: &Attestation) -> Result<Inventory> {
    let mut out = Inventory::new();
    for m in entry.bindings.iter().filter(|m| m.view.is_none()) {
        let view = direct(&entry.layout, m)?;
        let path = Path {
            source: m.reader.clone(),
            columns: view.columns.into_keys().collect(),
        };
        if out
            .insert(
                view.address,
                Route {
                    path,
                    ddl: view.ddl,
                },
            )
            .is_some()
        {
            return Err("duplicate direct view".into());
        }
    }
    Ok(out)
}
fn compare(
    old: Inventory,
    new: Inventory,
    observations: Vec<Observation>,
    reverse: bool,
) -> Result<Value> {
    let mut remaining: BTreeSet<_> = new.keys().cloned().collect();
    if old.keys().any(|a| !remaining.contains(a)) {
        return Err("retiring a direct view requires owner migration".into());
    }
    let mut rows = Vec::new();
    let mut pending = BTreeMap::new();
    for obs in observations {
        let a = obs.address;
        if !remaining.remove(&a) {
            return Err("unknown or repeated observed view".into());
        }
        let before = old.get(&a);
        let after = &new[&a];
        if before.is_some_and(|b| b.path.columns != after.path.columns) {
            return Err("changed view columns".into());
        }
        if obs.actual.as_ref() != before.map(|r| &r.path)
            && obs.actual.as_ref() != Some(&after.path)
        {
            return Err("view points outside the approved transition".into());
        }
        let goal = if reverse { before } else { Some(after) };
        let done = obs.actual.as_ref() == goal.map(|r| &r.path);
        if !done {
            let ddl = &goal
                .ok_or("removal of a newly created view requires the owner")?
                .ddl;
            pending.insert(a.clone(), ddl.clone());
        }
        rows.push(json!({"address":a,"before":before.map(|r|&r.path),"after":after.path,"actual":obs.actual,"done":done}));
    }
    if !remaining.is_empty() {
        return Err("incomplete schema readback".into());
    }
    Ok(
        json!({"complete":pending.is_empty(),"remaining":pending.len(),"next":pending.first_key_value().map(|(a,ddl)|json!({"address":a,"ddl":ddl})),"views":rows}),
    )
}
pub fn reconcile_views(config: &Config, bytes: &[u8], reverse: bool) -> Result<Value> {
    let read: Readback =
        serde_json::from_slice(bytes).map_err(|_| "invalid direct view readback")?;
    if read.previous.as_ref() == Some(&read.candidate) {
        return Err("identical cutover slots".into());
    }
    let entries = attestations(config)?;
    let get = |id: &str| inventory(entries.get(id).ok_or("missing owner attestation")?);
    let mut result = compare(
        read.previous
            .as_deref()
            .map(get)
            .transpose()?
            .unwrap_or_default(),
        get(&read.candidate)?,
        read.views,
        reverse,
    )?;
    result["previous"] = json!(read.previous);
    result["candidate"] = json!(read.candidate);
    result["rollback"] = json!(reverse);
    Ok(result)
}
pub(super) fn require_complete(
    config: &Config,
    old: Option<&str>,
    id: &str,
    reverse: bool,
) -> Result<()> {
    if !config
        .snowflake
        .iter()
        .flatten()
        .any(|l| l.slot() == Some(id))
    {
        return Ok(());
    }
    let entries = attestations(config)?;
    let candidate = entries.get(id).ok_or("unknown candidate")?;
    if candidate.bindings.iter().all(|m| m.view.is_some())
        && old.is_none_or(|v| {
            entries
                .get(v)
                .is_some_and(|e| e.bindings.iter().all(|m| m.view.is_some()))
        })
    {
        return Ok(());
    }
    let path = std::env::var_os("TYPEQL_SNOWFLAKE_VIEWS")
        .ok_or("server: schema owner readback required")?;
    if !std::path::Path::new(&path).is_absolute() {
        return Err("server: expected absolute view evidence path".into());
    }
    let bytes = std::fs::read(path).map_err(|_| "server: cannot read view evidence")?;
    let result = reconcile_views(config, &bytes, reverse)?;
    if result["previous"] != json!(old) || result["candidate"] != id || result["complete"] != true {
        return Err("server: incomplete direct view transition".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn paths() -> (Inventory, Inventory) {
        let mut old = Inventory::new();
        let mut new = Inventory::new();
        for n in 0..6 {
            let address = Address {
                database: "DB.PUBLIC".into(),
                table: format!("V{n}"),
            };
            let route = |slot: &str| Route {
                path: Path {
                    source: Address {
                        database: "DB.STORE".into(),
                        table: format!("{slot}_{n}"),
                    },
                    columns: vec!["K".into()],
                },
                ddl: format!("replace {n} with {slot}"),
            };
            old.insert(address.clone(), route("old"));
            new.insert(address, route(if n < 3 { "new" } else { "old" }));
        }
        (old, new)
    }
    #[test]
    fn readback_resumes_after_two_of_three_and_can_restore() {
        let run = |n: usize, reverse: bool, unknown: bool| {
            let (old, new) = paths();
            let rows = old
                .iter()
                .enumerate()
                .map(|(i, (a, r))| {
                    let mut actual = if i < n {
                        new[a].path.clone()
                    } else {
                        r.path.clone()
                    };
                    if unknown && i == 3 {
                        actual.source.table = "foreign".into()
                    }
                    Observation {
                        address: a.clone(),
                        actual: Some(actual),
                    }
                })
                .collect();
            compare(old, new, rows, reverse)
        };
        assert_eq!(run(0, false, false).unwrap()["remaining"], 3);
        let resumed = run(2, false, false).unwrap();
        assert_eq!(resumed["complete"], false);
        assert_eq!(resumed["next"]["ddl"], "replace 2 with new");
        assert_eq!(run(2, true, false).unwrap()["remaining"], 2);
        assert_eq!(run(3, false, false).unwrap()["complete"], true);
        assert!(run(3, false, true).is_err());
        let (old, new) = paths();
        assert!(compare(old, new, vec![], false).is_err());
    }
}
