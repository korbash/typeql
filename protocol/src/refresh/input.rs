//! The fixed shape of a history input (docs/history-input.md §2) and the
//! registry of its batches. The document is decoded by the planner's SQL.
use super::{acceptance::require, *};
use std::collections::BTreeMap;

pub const BATCH_COLUMN: &str = "_batch_id";
pub const REVISION_COLUMN: &str = "revision";
pub const VERSION_COLUMN: &str = "version";
pub const PARAMS_COLUMN: &str = "params";

/// Columns that a decoded delivery adds to the slots of its history: the
/// first path of a row that fits no branch, otherwise NULL, and a label
/// for diagnostics. A family has no loader label on an undecoded row.
pub const PROBLEM_COLUMN: &str = "_tq_problem";
pub const LABEL_COLUMN: &str = "_tq_label";
pub const MISFIT: &str = "the row fits no declared branch";

/// Deletion is a state. Zero belongs to expected objects, never to rows.
pub const DELETED: i64 = -1;
/// The legacy error label. A family can declare any error label <= -2.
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
    /// The required non-document columns with their logical types.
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
        ];
        if !history.family {
            columns.push((VERSION_COLUMN, "int"));
        }
        for name in &history.key {
            columns.push((name, slot(name)?));
        }
        Ok(columns)
    }

    /// Both validation and provisioning use this profile's document type.
    /// Only a legacy deletion may arrive without a document.
    pub fn input_document(&self, profile: SchemaProfile) -> Result<InputColumn, String> {
        let history = self.history.as_ref().ok_or("missing history contract")?;
        Ok(InputColumn {
            ty: profile.document_type().into(),
            nullable: !history.family,
        })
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
        let document = self.input_document(profile)?;
        let column = columns
            .get(PARAMS_COLUMN)
            .filter(|c| c.ty.eq_ignore_ascii_case(&document.ty))
            .ok_or_else(|| {
                format!(
                    "{source}: requires exact column {PARAMS_COLUMN} of type {}",
                    document.ty
                )
            })?;
        if !document.nullable && column.nullable {
            return Err(format!(
                "{source}: requires NOT NULL column {PARAMS_COLUMN}"
            ));
        }
        Ok(())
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
