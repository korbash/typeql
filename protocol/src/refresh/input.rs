//! The fixed shape of a history input (docs/history-input.md §2) and the
//! registry of its batches. The document is decoded by the planner's SQL.
use super::{acceptance::require, *};
use std::collections::BTreeMap;

pub const BATCH_COLUMN: &str = "_batch_id";
pub const REVISION_COLUMN: &str = "revision";
pub const VERSION_COLUMN: &str = "version";
pub const PARAMS_COLUMN: &str = "params";

/// Columns that a decoded delivery adds to the slots of its history: the
/// first path of a row that fits no branch, otherwise NULL, and the label
/// written by the loader. Diagnostics need it when a row has no branch.
pub const PROBLEM_COLUMN: &str = "_tq_problem";
pub const LABEL_COLUMN: &str = "_tq_label";
pub const MISFIT: &str = "the row fits no declared branch";

/// Labels of the branches that are not live. Live labels are positive, and
/// zero belongs to expected objects, which never arrive as rows. An input
/// row marks a deletion with the same label. The error label is never
/// written by a loader, it is assigned while decoding.
pub const DELETED: i64 = -1;
pub const ERROR: i64 = -2;

/// One physical column as the catalogue of the executor describes it.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct InputColumn {
    #[serde(rename = "type")]
    pub ty: String,
    pub nullable: bool,
}

impl Batch {
    /// One registry row. The loader guarantees that the published rows of a
    /// batch never change, so its identity is this metadata alone.
    pub fn registered(
        source: &Address,
        batch_id: u64,
        breaking: bool,
        published_at: u64,
        published_at_nanos: u32,
        rows: u64,
    ) -> Self {
        Self {
            fingerprint: fingerprint(&(
                "history batch",
                HISTORY_VERSION,
                source,
                batch_id,
                breaking,
                published_at,
                published_at_nanos,
                rows,
            )),
            batch_id,
            breaking,
            published_at,
            published_at_nanos,
            rows,
        }
    }

    pub fn belongs_to(&self, source: &Address) -> bool {
        *self
            == Self::registered(
                source,
                self.batch_id,
                self.breaking,
                self.published_at,
                self.published_at_nanos,
                self.rows,
            )
    }
}

impl Definition {
    /// The required columns of the input table with their logical types. Its
    /// document is the only other one, and the only one with a NULL.
    pub fn input_columns(&self) -> Result<Vec<(&str, &str)>, String> {
        let history = self.history.as_ref().ok_or("missing history contract")?;
        let slot = |name: &str| {
            self.slots
                .iter()
                .find(|s| s.name == name)
                .map(|s| s.ty.as_str())
                .ok_or_else(|| format!("unknown history slot {name}"))
        };
        let mut columns = vec![
            (BATCH_COLUMN, "int"),
            (REVISION_COLUMN, slot(&history.revision)?),
            (VERSION_COLUMN, "int"),
        ];
        for name in &history.key {
            columns.push((name, slot(name)?));
        }
        Ok(columns)
    }

    /// Check the catalogue of the input table before reading any row. Other
    /// columns are ignored, but no spelling variant can stand in for one of
    /// the protocol's columns.
    pub fn validate_input(
        &self,
        columns: &BTreeMap<String, InputColumn>,
        profile: SchemaProfile,
    ) -> Result<(), String> {
        let source = self.input.as_ref().ok_or("missing history input")?.scan();
        let mut names = BTreeMap::new();
        for name in columns.keys() {
            if names.insert(profile.identifier(name), name).is_some() {
                return Err(format!("{source}: ambiguous input column {name}"));
            }
        }
        for (name, ty) in self.input_columns()? {
            let column = columns
                .get(name)
                .filter(|c| !c.nullable)
                .ok_or_else(|| format!("{source}: requires exact NOT NULL column {name}"))?;
            if !profile.lossless(&column.ty, ty) {
                return Err(format!(
                    "{source}: column {name} ({}) cannot supply {ty} without loss",
                    column.ty
                ));
            }
        }
        let document = profile.document_type();
        columns
            .get(PARAMS_COLUMN)
            .filter(|c| c.ty.eq_ignore_ascii_case(document))
            .map(|_| ())
            .ok_or_else(|| {
                format!("{source}: requires exact column {PARAMS_COLUMN} of type {document}")
            })
    }

    /// Batches pinned by a complete audit of one source, from its first one.
    pub fn validate_prefix(&self, position: &Position, batches: &[Batch]) -> Result<(), String> {
        require(
            self.input.as_ref() == Some(&position.address)
                && !position.generation.trim().is_empty()
                && position.version > 0
                && batches.last().map(|b| b.batch_id) == Some(position.version)
                && batches.iter().all(|b| b.belongs_to(&position.address)),
            "invalid full history prefix",
        )?;
        validate_batches(0, batches)
    }
}

#[cfg(test)]
mod tests;
