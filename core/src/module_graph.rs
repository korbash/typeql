//! Ordered symbolic declarations and the saved graph views used by inspection.
use crate::{
    storage::{
        cell_operation::{self, Operation},
        CellFormula, CellId, CellName, DeclarationLocation, DiagnosticSite, ImportLocation,
        NameKind, NameMetadata, NameOwner, NameProvenance, Publication, RelatedLocation,
    },
    CoreError,
};
#[cfg(test)]
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
type Result<T> = std::result::Result<T, CoreError>;
mod arithmetic;
mod bindings;
mod builtins;
mod formulas;
#[cfg(test)]
mod identity_tests;

#[derive(Default)]
pub(crate) struct Graph {
    builtins: std::cell::RefCell<Option<builtins::Metadata>>,
    values: BTreeMap<String, AddressValue>,
}
#[derive(Clone)]
enum AddressValue {
    Cell(CellId),
    Published {
        cell: CellId,
        key: crate::storage::CellNameKey,
    },
    Method {
        receiver: CellId,
        method: cell_operation::Method,
    },
    Access {
        receiver: CellId,
        name: String,
    },
    Namespace(String),
    Physical(String),
}
impl AddressValue {
    fn cell(&self) -> Option<&CellId> {
        match self {
            Self::Cell(cell)
            | Self::Published { cell, .. }
            | Self::Method { receiver: cell, .. }
            | Self::Access { receiver: cell, .. } => Some(cell),
            _ => None,
        }
    }
}
mod cell_build;
mod dimensions;
mod executor;
mod fields;
mod project;
mod references;
#[cfg(test)]
mod tests;
pub(crate) use cell_build::cell_evaluator;
use cell_build::*;
pub(crate) use executor::{advance_saved_wave, finish_names, module_failure};
pub(crate) use references::check_references;
