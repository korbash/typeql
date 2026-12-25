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
    // Carries control through the shared read interfaces. The reason is
    // owned and consumed by the requesting physical trial.
    #[doc(hidden)]
    #[non_exhaustive]
    RetryPhysicalChoice {},
    Limit(String),
    LocatedLimit { message: String, location: String },
    Read(ReadFailure),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReadFailure {
    SqlLowering {
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        location: Option<crate::lua_boundary::DeclarationLocation>,
    },
    SqlPlannerDefect {
        message: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        location: Option<crate::lua_boundary::DeclarationLocation>,
    },
    NoReturnedDimension,
    MissingReturnedName { location: crate::lua_boundary::DeclarationLocation },
    AmbiguousMetric {
        name: String,
        context: AmbiguityContext,
        candidates: Vec<crate::read_model::BindingView>,
    },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AmbiguityContext {
    Expression,
    DimensionDisplay,
}

impl ReadFailure {
    pub(crate) const MISSING_RETURNED_NAME: &str = "returned dimension name no longer exists";
}

impl CoreError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Read(ReadFailure::SqlPlannerDefect { .. }) => "internal",
            Self::InputConflict(_) => "input-conflict",
            Self::Storage(_) => "storage",
            Self::Invalid(_)
            | Self::UnavailableReference(_)
            | Self::Semantic(_)
            | Self::Read(_) => "invalid-request",
            Self::Internal(_) | Self::RetryPhysicalChoice {} => "internal",
            Self::Limit(_) | Self::LocatedLimit { .. } => "resource-limit",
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
    /// The formula does not fit the types of its inputs, so it can be wrong
    /// under the facts of one branch and right elsewhere. A limit, a failed
    /// read or a broken invariant says nothing about types.
    pub(crate) fn is_ill_typed(&self) -> bool {
        use SemanticErrorKind::*;
        match self {
            Self::Invalid(_) => true,
            Self::Semantic(error) => match error.kind {
                General | MissingMetric | InvalidLiteral => true,
                DuplicateDeclaration | MetricFamily(_) | InvalidBaseDimension | NestingDepth | TypeSize => false,
            },
            _ => false,
        }
    }
    pub(crate) fn invalidates_command(&self) -> bool {
        !matches!(
            self,
            Self::Invalid(_) | Self::UnavailableReference(_) | Self::Semantic(_) | Self::Read(_)
        )
    }

    /// A returned view can report a located planner defect as a read
    /// diagnostic. A data test must never present it as missing evidence.
    pub(crate) fn invalidates_data_test(&self) -> bool {
        self.invalidates_command()
            || matches!(self, Self::Read(ReadFailure::SqlPlannerDefect { .. }))
    }

    pub(crate) fn data_test_reason(self) -> Result<String, Self> {
        if self.invalidates_data_test() {
            return Err(self);
        }
        Ok(self.to_string())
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
            Self::LocatedLimit { message, location } => write!(f, "{message} ({location})"),
            Self::Read(error) => error.fmt(f),
            Self::RetryPhysicalChoice {} => f.write_str("unhandled physical planner retry"),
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

impl fmt::Display for ReadFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SqlLowering { message, .. } | Self::SqlPlannerDefect { message, .. } => {
                f.write_str(message)
            }
            Self::NoReturnedDimension => f.write_str("saved file has no returned dimension"),
            Self::MissingReturnedName { location } => write!(
                f,
                "{}:{}: {}",
                location.path,
                location.line,
                Self::MISSING_RETURNED_NAME
            ),
            Self::AmbiguousMetric {
                name,
                context,
                candidates,
            } => {
                write!(f, "ambiguous metric {name}")?;
                if *context == AmbiguityContext::DimensionDisplay {
                    f.write_str(" in dimension display")?;
                }
                for (index, candidate) in candidates.iter().enumerate() {
                    f.write_str(if index == 0 { ": " } else { ", " })?;
                    write!(f, "{}.{}", candidate.namespace, candidate.exported_name)?;
                    if let Some(location) = &candidate.definition {
                        write!(f, " ({}:{})", location.path, location.line)?;
                    }
                }
                Ok(())
            }
        }
    }
}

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
    MissingMetric,
    InvalidLiteral,
    InvalidBaseDimension,
    /// A formula chain beyond `semantic_plan::depth::MAX_FORMULA_DEPTH`.
    NestingDepth,
    /// A result type beyond `semantic_plan::values::MAX_TYPE_NODES`.
    TypeSize,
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
