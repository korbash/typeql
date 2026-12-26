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
    /// Local family descriptors accept input fields until their declaring
    /// Lua scope closes. Only the final immutable histories are published.
    families: BTreeMap<String, (crate::lua_boundary::ExpressionSite, usize)>,
    // Transient output addresses partitioned by module and exported call.
    pending_reads: Vec<Vec<String>>,
    catalog_dependencies: std::cell::RefCell<BTreeSet<crate::storage::CellNameKey>>,
    affected_recoveries: BTreeSet<crate::storage::CellNameKey>,
    saved_name_changes: BTreeSet<crate::storage::CellNameKey>,
    // Immutable recipes: a known reach of an operand and the value of a total
    // at `tq.unit` do not change while one unit executes.
    reaches: std::cell::RefCell<BTreeMap<CellId, totals::Reach>>,
    taken: std::cell::RefCell<BTreeMap<CellId, CellId>>,
    // Local dimensions already given to a `one_of`, which took their fields.
    united: BTreeSet<String>,
}
const REMOVED_VALUE: &str = "_value has been removed. Select id or an explicit metric in the report";

impl Graph {
    pub(crate) fn transport_reference_count(&self) -> usize {
        self.values.len()
    }

    /// One Lua execution unit owns every address in this map. The names
    /// and recomputation wave have separate lifetimes, often spanning units.
    pub(crate) fn finish_transport(&mut self) {
        self.values.clear();
        self.families.clear();
        self.pending_reads.clear();
        self.reaches.borrow_mut().clear();
        self.taken.borrow_mut().clear();
        self.united.clear();
    }
}
#[derive(Clone)]
enum AddressValue {
    Cell(CellId),
    Traced {
        cell: CellId,
        reads: Box<accesses::ReadTrace>,
    },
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
            Self::Cell(cell) | Self::Published { cell, .. } | Self::Traced { cell, .. } => Some(cell),
            _ => None,
        }
    }
}
mod accesses;
mod cell_build;
mod declaration_syntax;
pub(crate) mod derivation;
pub(crate) use derivation::metric_name;
mod dimensions;
mod executor;
mod fields;
mod guarantee;
mod project;
mod references;
#[cfg(test)]
mod tests;
mod totals;
pub(crate) use cell_build::type_cell_for;
use cell_build::*;
pub(crate) use executor::{
    advance_saved_wave, finish_names, module_failure, stage_saved_bindings, unresolved_call,
};
pub(crate) use references::check_references;
