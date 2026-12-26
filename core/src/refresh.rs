//! Published physical contracts for managed tables. No positions or other
//! execution state belong to the semantic model.
use serde::{Deserialize, Serialize};
pub use typeql_protocol::refresh::{Address, HistoryContract};

pub mod migration;
mod plan;
pub(crate) use plan::{history_definition, ReadPin};
pub(crate) mod states;
pub mod transitions;

/// The accepted states that two release slots of one history read differently,
/// up to the last delivery accepted by the older slot.
pub fn reread_sql(
    old: (&Address, &typeql_protocol::refresh::Definition),
    new: (&Address, &typeql_protocol::refresh::Definition),
    last: u64,
) -> Result<String, String> {
    crate::sql::refresh_input::differences(old, new, last).map_err(|e| e.to_string())
}

/// Jobs for a single transaction on the selected history.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryDelivery {
    pub jobs: Vec<typeql_protocol::refresh::Job>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Fill {
    #[default]
    Unmanaged,
    Changes(Changes),
    Refresh(Refresh),
}

impl Fill {
    pub(crate) fn view(&self) -> bool {
        matches!(
            self,
            Self::Changes(Changes { view: true, .. })
                | Self::Refresh(Refresh {
                    mode: RefreshMode::View,
                    ..
                })
        )
    }

    pub(crate) fn unmanaged(&self) -> bool {
        matches!(self, Self::Unmanaged)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Changes {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub view: bool,
    pub input: Address,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Refresh {
    pub mode: RefreshMode,
    /// Maximum time between successful completions in seconds. Independent
    /// of the end-to-end maximum lag of ordinary reads.
    pub every: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefreshMode {
    View,
    Full,
    Incremental,
}
