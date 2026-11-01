//! Stable native failure codes, assigned at the source of a failure.
use std::{any::Any, fmt};
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CoreError {
    Preparing,
    InputConflict(String),
    Storage(String),
    Invalid(String),
    Internal(String),
    Limit(String),
}
impl CoreError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Preparing => "preparing",
            Self::InputConflict(_) => "input-conflict",
            Self::Storage(_) => "storage",
            Self::Invalid(_) => "invalid-request",
            Self::Internal(_) => "internal",
            Self::Limit(_) => "resource-limit",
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
        Self::Invalid(message)
    }
}
impl From<&str> for CoreError {
    fn from(message: &str) -> Self {
        Self::Invalid(message.into())
    }
}
impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Preparing => f.write_str("Model is preparing; waiting for the saved builder"),
            Self::InputConflict(s)
            | Self::Storage(s)
            | Self::Invalid(s)
            | Self::Internal(s)
            | Self::Limit(s) => f.write_str(s),
        }
    }
}
impl std::error::Error for CoreError {}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn messages_cannot_impersonate_control_errors() {
        for message in [
            "model binding required",
            "source changed during a semantic command",
            "storage failure",
            "restart its Lua owner",
        ] {
            assert_eq!(CoreError::from(message).code(), "invalid-request");
        }
        assert_eq!(
            CoreError::InputConflict("changed".into()).code(),
            "input-conflict"
        );
    }
}
