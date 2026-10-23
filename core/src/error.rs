//! Stable native failure codes, assigned at the source of a failure.
use std::{any::Any, fmt};
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CoreError {
    Busy,
    Restart(String),
    Rebind,
    InputConflict(String),
    Storage(String),
    Invalid(String),
    Internal(String),
    Limit(String),
    ModelPending { binding: bool },
}
impl CoreError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Busy => "database-busy",
            Self::Restart(_) => "restart",
            Self::Rebind => "rebind",
            Self::InputConflict(_) => "input-conflict",
            Self::Storage(_) => "storage",
            Self::Invalid(_) => "invalid-request",
            Self::Internal(_) => "internal",
            Self::Limit(_) => "resource-limit",
            Self::ModelPending { binding: true } => "binding-pending",
            Self::ModelPending { binding: false } => "model-pending",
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
            Self::Busy => f.write_str("semantic database is busy"),
            Self::Rebind => f.write_str("model binding required"),
            Self::Restart(s)
            | Self::InputConflict(s)
            | Self::Storage(s)
            | Self::Invalid(s)
            | Self::Internal(s)
            | Self::Limit(s) => f.write_str(s),
            Self::ModelPending { binding } => f.write_str(if *binding {
                "model binding pending"
            } else {
                "saved model pending"
            }),
        }
    }
}
impl std::error::Error for CoreError {}

impl From<typeql_protocol::owner_lock::LockError> for CoreError {
    fn from(error: typeql_protocol::owner_lock::LockError) -> Self {
        match error {
            typeql_protocol::owner_lock::LockError::Busy => Self::Busy,
            typeql_protocol::owner_lock::LockError::Io(e) => Self::Storage(e),
        }
    }
}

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
        assert_eq!(CoreError::Rebind.code(), "rebind");
    }
}
