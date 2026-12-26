//! What a saved table cell knows about its row key. Only data: the proof is
//! made and read by `storage::bindings::row_key`.
use crate::{datum::Datum, semantic_plan::Type, storage::CellId};

/// How a row key was obtained.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum RowKeyRule {
    /// A stored total injective metric of the represented dimension.
    InjectiveMetric,
    /// Stored projections of the fact values of an image, a grouping or a
    /// cube: one column per role of the `by` key.
    Projections,
    /// Unit, singleton nominal roots and empty history keys have at most one fact.
    SingleRow,
    /// `materialized_as { key = {...} }`: a trusted uniqueness condition.
    Explicit,
    /// A finite catalog: the record number, written into SQL as a literal.
    Ordinal,
    /// A union of bases with overlapping IDs: the stored branch
    /// discriminators and the common key decoded per branch.
    BranchDiscriminator,
}

/// A role fixed by a filter: the fingerprinted fields of `FixedRole` and the
/// witness it leaves out.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct ProvedRole {
    pub metric: CellId,
    pub role: String,
    pub literal: [u8; 32],
    pub index: usize,
    pub value: Datum,
    pub dtype: Type,
}

/// The row key a table was published with, as its cell keeps it. Readers take
/// the key from here and never infer it again. The cells it names are inputs of
/// the table or were read while its key was proved from them.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct KeyProof {
    pub rule: RowKeyRule,
    pub null_excludes_row: bool,
    /// Column, stored metric, role path and shown role of each key column.
    pub parts: Vec<(String, CellId, Vec<String>, String)>,
    pub fixed: Vec<ProvedRole>,
    pub premises: Vec<CellId>,
}
