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
pub struct SchemaRegistry {
    /// The original unversioned input has one implicit, direct layout.
    pub direct: bool,
    pub previous: Option<Batch>,
    pub formats: BTreeMap<u64, InputSchema>,
    /// Only confirmations for compatible transitions in this cut.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub confirmations: BTreeSet<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputSchema {
    pub address: Address,
    /// Complete physical layout, including unused and service columns.
    pub columns: BTreeMap<String, SchemaColumn>,
    /// Delivery rules indexed by the name in the accepted representation.
    pub fields: BTreeMap<String, SchemaField>,
}

impl InputSchema {
    pub fn fingerprint(&self, source: &Address, version: u64) -> String {
        fingerprint(&(source, version, self))
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SchemaColumn {
    pub ty: String,
    pub nullable: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum SchemaField {
    Column(String),
    Version(i64),
    Null,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SchemaChange {
    /// Branch label, including zero for Deleted. Absent on operation streams.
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

impl Definition {
    /// Bind every used version to exactly one physical description, including
    /// the predecessor even when the pending interval is empty. Compatibility
    /// with the current slots is checked separately for pending deliveries.
    pub(super) fn schema_registry<'a>(
        &self,
        state: &'a Discovery,
        dialect: &str,
    ) -> Result<Option<(SchemaProfile, &'a SchemaRegistry, &'a Interval)>, String> {
        let Some(source) = &self.input else {
            require(
                state.schemas.is_none(),
                "unexpected schemas on derived refresh",
            )?;
            return Ok(None);
        };
        let raw = state
            .intervals
            .iter()
            .find(|i| &i.to.address == source)
            .ok_or("missing input for schema selection")?;
        let Some(registry) = &state.schemas else {
            require(
                self.fact.is_none()
                    && raw
                        .batches
                        .iter()
                        .all(|b| b.schema_version.is_none() && b.format.is_none()),
                "missing schema registry for versioned input",
            )?;
            return Ok(None);
        };
        // A legacy input without physical format descriptions needs no
        // profile. Interpret registered names and types only after binding
        // them to the same dialect as the plan's executable SQL.
        let profile = SchemaProfile::try_from(dialect)?;
        require(
            registry.previous.as_ref().map(|b| b.batch_id) == raw.from.as_ref().map(|p| p.version),
            "previous schema does not match the accepted position",
        )?;
        if let Some(previous) = &registry.previous {
            validate_batches(
                previous.batch_id.saturating_sub(1),
                std::slice::from_ref(previous),
            )?;
        }
        let mut selected = BTreeMap::new();
        for batch in registry.previous.iter().chain(&raw.batches) {
            let version = batch
                .schema_version
                .ok_or("missing schema_version in registry")?;
            let format = batch.format.as_deref().ok_or("missing delivery format")?;
            require(
                version > 0
                    && selected
                        .insert(version, format)
                        .is_none_or(|old| old == format),
                "inconsistent format for schema_version",
            )?;
        }
        require(
            registry.formats.len() == selected.len(),
            "missing or unused input schema",
        )?;
        for (version, format) in selected {
            let schema = registry
                .formats
                .get(&version)
                .ok_or("missing input schema")?;
            require(
                schema.address.valid()
                    && schema
                        .columns
                        .keys()
                        .chain(schema.fields.keys())
                        .all(|n| !n.trim().is_empty())
                    && schema.fingerprint(source, version) == format,
                "invalid input schema or format fingerprint",
            )?;
            if registry.direct {
                require(
                    self.fact.is_some()
                        && version == 1
                        && &schema.address == source
                        && schema.fields.iter().all(|(name, field)| {
                            matches!(field, SchemaField::Column(column) if profile.identifier(name) == profile.identifier(column))
                        }),
                    "invalid direct input schema",
                )?;
            }
        }
        Ok(Some((profile, registry, raw)))
    }
}

impl RefreshPlan {
    /// Recompute the same ordered decisions as the planner. A static proposal
    /// can receive a blocking discovery, but cannot yet contain decisions.
    pub(super) fn validate_schema_changes(
        &self,
        state: &Discovery,
        validation: Validation,
    ) -> Result<(), String> {
        let expected =
            self.definition
                .schema_changes_for(state, &self.request.dialect, validation)?;
        let confirmations = state
            .schemas
            .as_ref()
            .map(|r| &r.confirmations)
            .or_else(|| state.history.as_ref().map(|r| &r.confirmations));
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
