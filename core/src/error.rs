//! Stable native failure codes. Legacy internal string errors are classified at
//! this boundary while typed storage failures retain their original category.
use std::{any::Any, fmt};
#[derive(Clone, Debug)]
pub enum CoreError {
    Restart(String),
    Rebind,
    InputConflict(String),
    Storage(String),
    Invalid(String),
    Internal(String),
}
impl CoreError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Restart(_) => "restart",
            Self::Rebind => "rebind",
            Self::InputConflict(_) => "input-conflict",
            Self::Storage(_) => "storage",
            Self::Invalid(_) => "invalid-request",
            Self::Internal(_) => "internal",
        }
    }
    pub(crate) fn storage(message: String) -> Self {
        match Self::from(message) {
            Self::Invalid(message) => Self::Storage(message),
            other => other,
        }
    }
    pub(crate) fn from_panic(failure: Box<dyn Any + Send>) -> Self {
        if let Some(error) = failure.downcast_ref::<Self>() {
            return error.clone();
        }
        let text = failure
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| failure.downcast_ref::<&str>().map(|s| (*s).to_owned()))
            .unwrap_or_else(|| "TypeQL core encountered an internal error".into());
        Self::Internal(text)
    }
    pub(crate) fn invalidates_command(&self) -> bool {
        !matches!(self, Self::Invalid(_))
    }
}
impl From<String> for CoreError {
    fn from(message: String) -> Self {
        if message == "model binding required" {
            Self::Rebind
        } else if message.contains("semantic owner generation changed")
            || message.starts_with("SDK changed during owner startup")
            || message.starts_with("semantic command was rolled back")
        {
            Self::Restart(message)
        } else if message.contains("changed during") || message.starts_with("environment changed") {
            Self::InputConflict(message)
        } else if message.starts_with("storage ") {
            Self::Storage(message)
        } else {
            Self::Invalid(message)
        }
    }
}
impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rebind => f.write_str("model binding required"),
            Self::Restart(s)
            | Self::InputConflict(s)
            | Self::Storage(s)
            | Self::Invalid(s)
            | Self::Internal(s) => f.write_str(s),
        }
    }
}
impl std::error::Error for CoreError {}
