//! A registry describes only the last accepted delivery and the selected
//! prefix. Registering another format alone cannot change a plan.
use super::{acceptance::require, *};
use std::collections::{BTreeMap, BTreeSet};

mod decision;
mod history;
mod profile;
pub use profile::{SchemaProfile, BATCHES_SUFFIX};

#[derive(
    Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum SchemaPolicy {
    #[default]
    Compatible,
    Stop,
}

impl SchemaPolicy {
    pub fn is_compatible(&self) -> bool {
        *self == Self::Compatible
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SchemaColumn {
    pub ty: String,
    pub nullable: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SchemaChange {
    /// Branch label, including zero for Deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u64>,
    pub id: String,
    /// Position immediately preceding this change, possibly within the cut.
    pub from: Position,
    pub batch_id: u64,
    pub previous: SchemaRef,
    pub current: SchemaRef,
    pub differences: Vec<String>,
    pub decision: SchemaDecision,
    pub reason: String,
}

impl std::fmt::Display for SchemaChange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}.{} batch {}{} schema {} -> {}: {} ({}, id {})",
            self.from.address.database,
            self.from.address.table,
            self.batch_id,
            self.version
                .map_or_else(String::new, |version| format!(" version {version}")),
            self.previous.schema_version,
            self.current.schema_version,
            self.reason,
            self.differences.join(", "),
            self.id,
        )
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SchemaRef {
    pub schema_version: u64,
    pub format: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SchemaDecision {
    Compatible,
    Confirmed,
    Stop,
    Incompatible,
}

impl SchemaDecision {
    pub fn blocking(self) -> bool {
        matches!(self, Self::Stop | Self::Incompatible)
    }
}

fn check_confirmations(
    changes: &[SchemaChange],
    confirmations: &BTreeSet<String>,
) -> Result<(), String> {
    let confirmed = changes
        .iter()
        .filter(|c| c.decision == SchemaDecision::Confirmed)
        .map(|c| &c.id)
        .collect::<BTreeSet<_>>();
    require(
        confirmed.into_iter().eq(confirmations),
        "schema confirmation does not match a compatible transition in this cut",
    )
}

impl RefreshPlan {
    /// Recompute the same ordered decisions as the planner. A static proposal
    /// can receive a blocking discovery, but cannot yet contain decisions.
    pub(super) fn validate_schema_changes(&self, state: &Discovery) -> Result<(), String> {
        let expected = self
            .definition
            .schema_changes(state, &self.request.dialect)?;
        let confirmations = state.history.as_ref().map(|r| &r.confirmations);
        if let Some(confirmations) = confirmations {
            check_confirmations(&expected, confirmations)?;
        }
        if self.request.discovery.is_some() {
            require(
                self.schema_changes == expected,
                "missing or inconsistent schema decisions",
            )?;
            if expected.iter().any(|c| c.decision.blocking()) {
                require(
                    !self.action.executable() && self.jobs.is_empty(),
                    "cannot execute a blocked schema change",
                )?;
            }
        }
        Ok(())
    }
}
