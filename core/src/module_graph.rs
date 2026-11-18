//! Ordered symbolic declarations and the saved graph views used by inspection.
use crate::{
    storage::{CellFormula, CellId, CellName},
    CoreError,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
type Result<T> = std::result::Result<T, CoreError>;
mod arithmetic;
mod builtins;
mod bindings;
pub(crate) use bindings::compile as compile_dimension;
mod formula_inputs;
mod formulas;
#[cfg(test)]
mod identity_tests;
mod set_sources;

#[derive(Default)]
pub(crate) struct Graph {
    builtins: std::cell::RefCell<Option<builtins::Metadata>>,
    values: BTreeMap<String, AddressValue>,
    project: Option<Project>,
    cells: BTreeMap<u64, CellId>,
    // Compiler references only; never persisted or included in cell identities.
    projections: BTreeMap<u64, String>,
    named_types: BTreeMap<String, CellId>,
    type_facades: BTreeMap<String, u64>,
    expressions: BTreeMap<u64, formulas::Expression>,
}
struct Project {
    display_sequence: u64,
    native: u64,
    facade: u64,
    dimensions: BTreeMap<String, Dimension>,
}
#[derive(Clone)]
enum AddressValue {
    Handle(u64),
    RawMetric(u64),
    Type(String),
    Namespace(String),
    Physical(String),
}
impl AddressValue {
    fn as_u64(&self) -> Option<u64> {
        match self { Self::Handle(id) | Self::RawMetric(id) => Some(*id), _ => None }
    }
    fn as_type(&self) -> Option<&str> {
        match self { Self::Type(key) => Some(key), _ => None }
    }
    fn wire(&self) -> Value {
        match self {
            Self::Handle(id) | Self::RawMetric(id) => json!(id),
            Self::Type(key) | Self::Namespace(key) => json!(key),
            Self::Physical(key) => json!({"$typeql_binding":key}),
        }
    }
}
struct Dimension {
    name: String,
    doc: Value,
    source_name: String,
    key: String,
    cell: CellId,
    facade: u64,
    plan: u64,
    identity: Option<String>,
    alias: bool,
    parent: Option<u64>,
    row_fields: bool,
    representation: u64,
    row_type: String,
    location: Value,
}
mod cell_facades;
mod native_view;
mod dimensions;
mod executor;
pub(crate) use executor::advance_saved_wave;
mod fields;
mod project;
mod references;
#[cfg(test)]
mod tests;
use cell_facades::*;
pub(crate) use cell_facades::cell_evaluator;
pub(crate) use executor::{execute, single};
pub(crate) use references::{check_references, resolve};
