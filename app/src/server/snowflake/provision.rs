//! Offline proposal for the schema owner. Running the server still requires
//! the separately provisioned area and the owner's explicit attestation.
use super::{
    authority::{self, Attestation, Mapping},
    Build, Config, Layout, Live, Result, Server,
};
use crate::{connectors::snowflake::provision as sql, release};
use serde::Serialize;
use serde_json::{json, Value};
use std::{collections::BTreeSet, path::Path};
use typeql_protocol::refresh::{Address, Definition};

#[derive(Serialize)]
struct Slot {
    slot: String,
    tables: Vec<sql::Object>,
}

pub fn provision(config: &Config, commit: &str, root: &Path) -> Result<Value> {
    let first = authority::admit(config, |k| std::env::var(k).ok())?;
    if std::env::var("TYPEQL_SERVER_LOADERS").as_deref() != Ok("trusted") || first.slot().is_none()
    {
        return Err(
            "server: offline provisioning requires production slots and trusted loaders".into(),
        );
    }
    let (build, model, copy) = release::attested_model(root, commit, config)?;
    let server = Server::with(
        config,
        first,
        Live {
            config: config.clone(),
        },
    );
    let result = server.owner_plan(&model, &build)?;
    if release::tree_digest(root)? != build.tree || release::tree_digest(&copy)? != build.tree {
        return Err("stale: export changed while planning".into());
    }
    Ok(result)
}

impl<B: super::Bridge> Server<B> {
    pub(super) fn owner_plan(&self, model: &B::Model, build: &Build) -> Result<Value> {
        let layouts = self.config.snowflake.as_deref().unwrap_or_default();
        Layout::validate_all(layouts)?;
        let first = layouts
            .first()
            .and_then(Layout::slot)
            .ok_or("server: expected production slots")?;
        let spec = self.planned_spec(model, build, first)?;
        render(
            build,
            &spec.request.ordinary,
            spec.definitions.values(),
            layouts,
            self.config.snowflake_queue,
        )
    }
}

pub(super) fn render<'a>(
    build: &Build,
    ordinary: &BTreeSet<Address>,
    definitions: impl Iterator<Item = &'a Definition>,
    layouts: &[Layout],
    queue: bool,
) -> Result<Value> {
    let first = layouts.first().ok_or("server: expected production slots")?;
    let tech = format!("{}.{}", first.database, first.control);
    let mut slots = Vec::new();
    let mut owner = Vec::new();
    for layout in layouts {
        let slot = layout
            .slot()
            .ok_or("server: expected a named slot")?
            .to_owned();
        slots.push(Slot {
            slot: slot.clone(),
            tables: vec![sql::archive(&tech, &layout.reader_table("_TQ_RUNS")?)?],
        });
        owner.push(Attestation {
            layout: layout.clone(),
            generation: slot,
            bindings: vec![],
        });
    }
    let mut views = Vec::new();
    let mut targets = Vec::new();
    let mut inputs = BTreeSet::new();
    for d in definitions {
        if d.history.is_some() {
            let input = d
                .input
                .as_ref()
                .ok_or("server: missing input for history")?;
            if !inputs.insert(input.scan()) {
                return Err("server: ambiguous source owner".into());
            }
        }
        let relations = sql::relations(d)?;
        let target = relations
            .iter()
            .find(|r| r.kind == "target")
            .ok_or("server: missing physical target")?;
        targets.push(
            json!({"name":d.target,"address":d.address,"key":d.key,"mode":d.mode,
        "input":d.input,"history":d.history,"columns":target.columns}),
        );
        for relation in relations {
            let mut branches = Vec::new();
            for (slot, entry) in slots.iter_mut().zip(&mut owner) {
                let physical = relation
                    .physical(&tech, entry.layout.reader_table(&relation.address.table)?)?;
                if physical.kind == "target" {
                    entry.bindings.push(Mapping {
                        writer: d.address.clone(),
                        reader: physical.address.clone(),
                        history_registry: d.history.is_some(),
                    });
                }
                branches.push((slot.slot.clone(), physical.address.clone()));
                slot.tables.push(physical);
            }
            if relation.kind != "changes" {
                views.push(relation.view(&first.writer, &tech, &branches));
            }
        }
    }
    if targets.is_empty() {
        return Err("server: no managed targets in the export".into());
    }
    Ok(
        json!({"version":1,"build":build,"ordinary":ordinary,"targets":targets,
        "input_registries":sql::registries(&first.source)?,"control":sql::control(&tech,queue)?,
        "slots":slots,"owner":owner,"views":views}),
    )
}
