//! Metadata for immutable metric results.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Properties {
    pub nullable: bool,
}
