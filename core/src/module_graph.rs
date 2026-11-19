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
mod formulas;
#[cfg(test)]
mod identity_tests;

#[derive(Default)]
pub(crate) struct Graph {
    builtins: std::cell::RefCell<Option<builtins::Metadata>>,
    values: BTreeMap<String, AddressValue>,
    // Compiler references only; never persisted or included in cell identities.
    named_types: BTreeMap<String, CellId>,
}
#[derive(Clone)]
enum AddressValue {
    Cell(CellId),
    Published { cell: CellId, key: crate::storage::CellNameKey },
    Method { receiver: CellId, name: String },
    Access { receiver: CellId, name: String },
    Namespace(String),
    Physical(String),
}
impl AddressValue {
    fn cell(&self) -> Option<&CellId> {
        match self {
            Self::Cell(cell) | Self::Published { cell, .. } | Self::Method { receiver: cell, .. } | Self::Access { receiver: cell, .. } => Some(cell),
            _ => None,
        }
    }
    fn wire(&self) -> Value {
        match self {
            Self::Cell(cell) | Self::Published { cell, .. } | Self::Method { receiver: cell, .. } | Self::Access { receiver: cell, .. } => json!({"$typeql_cell":cell}),
            Self::Namespace(key) => json!(key),
            Self::Physical(key) => json!({"$typeql_binding":key}),
        }
    }
}
mod cell_facades;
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
pub(crate) use references::check_references;
