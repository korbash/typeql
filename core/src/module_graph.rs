//! The module record executor. Legacy requests enter as single-node graphs;
//! declarations enter as ordered notifications from the Lua syntax adapter.
use crate::{
    storage::{CellFormula, CellId, CellName, CellResult},
    CoreError,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
type Result<T> = std::result::Result<T, CoreError>;
mod builtins;
mod formula_inputs;
mod formulas;
#[cfg(test)]
mod identity_tests;
mod restore;
mod set_sources;

#[derive(Default)]
pub(crate) struct Graph {
    builtins: std::cell::RefCell<Option<builtins::Metadata>>,
    values: BTreeMap<String, Value>,
    projects: BTreeMap<String, Project>,
    pending_dimensions: std::collections::BTreeSet<(String, String, String)>,
    pending_projects: std::collections::BTreeSet<String>,
    cells: BTreeMap<u64, CellId>,
    // Compiler references only; never persisted or included in cell identities.
    projections: BTreeMap<u64, String>,
    projection_declarations: BTreeMap<String, String>,
    declaration_bindings: BTreeMap<u64, Vec<Value>>,
    named_types: BTreeMap<String, CellId>,
    type_facades: BTreeMap<String, u64>,
    expressions: BTreeMap<u64, formulas::Expression>,
}
struct Project {
    display_sequence: u64,
    native: u64,
    facade: u64,
    name: String,
    dialect: String,
    dimensions: BTreeMap<String, Dimension>,
    namespaces: BTreeMap<String, Namespace>,
    namespace_order: Vec<String>,
    namespace_facades: BTreeMap<String, u64>,
    inherited_declarations: BTreeMap<String, u64>,
    external_models: BTreeMap<String, u64>,
    materializations: BTreeMap<String, u64>,
    reverse: BTreeMap<String, Value>,
}
struct Namespace {
    native: u64,
    facade: u64,
    name: String,
    members: BTreeMap<String, u64>,
    definitions: BTreeMap<String, Value>,
    imports: Vec<String>,
    presentation: Value,
}
struct Dimension {
    name: String,
    doc: Value,
    source_name: String,
    key: String,
    cell: CellId,
    facade: u64,
    plan: u64,
    row: u64,
    identity: Option<String>,
    alias: bool,
    parent: Option<u64>,
    row_fields: bool,
    representation: u64,
    row_type: String,
    location: Value,
    fields: BTreeMap<String, Field>,
    variants: Vec<BTreeMap<String, String>>,
    constraints: Vec<CellId>,
}
struct Field {
    name: String,
    cell: CellId,
    facade: u64,
    native: u64,
    declaration: u64,
    internal: String,
    returns: String,
    dtype: u64,
    doc: Value,
    unique: bool,
    identity: bool,
    imported: bool,
    unused: bool,
    location: Value,
}
mod cell_facades;
mod dimensions;
mod executor;
mod fields;
mod project;
mod references;
#[cfg(test)]
mod tests;
use cell_facades::*;
pub(crate) use executor::{append, execute, single};
pub(crate) use references::{check_references, resolve};
