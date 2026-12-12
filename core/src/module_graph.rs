//! Ordered symbolic declarations and the saved graph views used by inspection.
use crate::{
    storage::{
        cell_operation::{self, Operation},
        CellFormula, CellId, CellName, DeclarationLocation, DiagnosticSite, ImportLocation,
        NameKind, NameMetadata, NameOwner, NameProvenance, Publication, PublicationDoc,
        RelatedLocation,
    },
    CoreError,
};
#[cfg(test)]
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
type Result<T> = std::result::Result<T, CoreError>;
mod arithmetic;
mod automatic;
mod bindings;
mod builtins;
mod formulas;
#[cfg(test)]
mod identity_tests;

#[derive(Default)]
pub(crate) struct Graph {
    values: BTreeMap<String, AddressValue>,
    catalog_dependencies: std::cell::RefCell<BTreeSet<crate::storage::CellNameKey>>,
    affected_recoveries: BTreeSet<crate::storage::CellNameKey>,
    saved_name_changes: BTreeSet<crate::storage::CellNameKey>,
}
#[derive(Clone)]
enum AddressValue {
    Cell(CellId),
    Published {
        cell: CellId,
        key: crate::storage::CellNameKey,
    },
    Namespace(String),
    FieldDestination {
        namespace: String,
        fields: String,
    },
}
impl AddressValue {
    fn cell(&self) -> Option<&CellId> {
        match self {
            Self::Cell(cell) | Self::Published { cell, .. } => Some(cell),
            _ => None,
        }
    }
}
mod cell_build;
mod declaration_syntax;
pub(crate) mod derivation;
pub(crate) use derivation::metric_name;
mod dimensions;
mod executor;
mod fields;
mod project;
mod references;
#[cfg(test)]
mod tests;
pub(crate) use cell_build::{cell_evaluator, type_cell_for};
use cell_build::*;
pub(crate) use executor::{
    advance_saved_wave, finish_names, module_failure, stage_saved_bindings, unresolved_call,
};
pub(crate) use references::check_references;
