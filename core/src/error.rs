//! Stable native failure codes, assigned at the source of a failure.
use serde::{Deserialize, Serialize};
use std::{any::Any, fmt};
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CoreError {
    InputConflict(String),
    Storage(String),
    Invalid(String),
    UnavailableReference(String),
    Semantic(SemanticError),
    Internal(String),
    Limit(String),
}
impl CoreError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InputConflict(_) => "input-conflict",
            Self::Storage(_) => "storage",
            Self::Invalid(_) | Self::UnavailableReference(_) | Self::Semantic(_) => {
                "invalid-request"
            }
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
        !matches!(
            self,
            Self::Invalid(_) | Self::UnavailableReference(_) | Self::Semantic(_)
        )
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
            Self::Semantic(error) => f.write_str(&error.message),
            Self::InputConflict(s)
            | Self::Storage(s)
            | Self::Invalid(s)
            | Self::UnavailableReference(s)
            | Self::Internal(s)
            | Self::Limit(s) => f.write_str(s),
        }
    }
}
impl std::error::Error for CoreError {}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SemanticError {
    pub(crate) message: String,
    pub(crate) kind: SemanticErrorKind,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum SemanticErrorKind {
    General,
    DuplicateDeclaration,
    MetricFamily(String),
    InvalidLiteral,
}
impl SemanticError {
    pub(crate) fn new(kind: SemanticErrorKind, message: String) -> Self {
        Self { message, kind }
    }

    pub(crate) fn into_message(self) -> String {
        self.message
    }
    pub(crate) fn as_str(&self) -> &str {
        &self.message
    }
}
impl From<&str> for SemanticError {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}
impl From<String> for SemanticError {
    fn from(message: String) -> Self {
        Self::new(SemanticErrorKind::General, message)
    }
}
impl From<SemanticError> for CoreError {
    fn from(error: SemanticError) -> Self {
        if error.kind == SemanticErrorKind::General {
            Self::Invalid(error.message)
        } else {
            Self::Semantic(error)
        }
    }
}
impl fmt::Display for SemanticError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::ops::Deref for SemanticError {
    type Target = str;
    fn deref(&self) -> &str {
        &self.message
    }
}
#[cfg(test)]
impl PartialEq<&str> for SemanticError {
    fn eq(&self, other: &&str) -> bool {
        self.message == *other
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
        assert_eq!(
            CoreError::InputConflict("changed".into()).code(),
            "input-conflict"
        );
    }
}
