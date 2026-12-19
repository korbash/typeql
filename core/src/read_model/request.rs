use crate::formula::Operator;
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum InspectSelector {
    File { path: String },
    Name { namespace: String, name: String },
}

#[derive(Deserialize, Serialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum InspectTarget {
    Cell {
        cell: String,
    },
    Namespace {
        namespace: String,
        name: Option<String>,
    },
    Diagnostics {
        module: String,
    },
    CallOutput {
        call: String,
        name: Option<String>,
    },
}

/// A source position can identify a saved export for presentation.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ExportSite {
    pub name: String,
    pub line: usize,
}

pub struct ExpressionRead {
    pub path: String,
    pub expression: String,
    pub declaration: Option<ExportSite>,
    pub reference: Option<Reference>,
    pub sdk_callables: Vec<SdkCallable>,
    pub sdk_exports: Vec<String>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Namespace {
    Sdk,
    Global(String),
    File(Option<String>),
}

#[derive(Clone)]
pub struct SdkCallable {
    pub name: String,
    pub parameters: Vec<String>,
    pub variadic: bool,
    pub path: String,
    pub line: usize,
    pub description: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BinaryOperator {
    Scalar(Operator),
    Power,
}

/// A receiver view applies to its next access or to its own completion.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Qualification {
    pub namespace: Namespace,
    pub views: Vec<crate::lua_boundary::ViewOptions>,
}

/// The conservative saved-expression grammar recognized by the editor.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Reference {
    Namespace {
        namespace: Namespace,
        object: Option<String>,
    },
    LuaGlobal(String),
    LocalDimension {
        constructor_line: u64,
        before_line: u64,
    },
    Literal(crate::datum::Datum),
    Unary {
        operand: Box<Reference>,
    },
    Binary {
        operator: BinaryOperator,
        operands: [Box<Reference>; 2],
    },
    Call {
        method: String,
        receiver: Box<Reference>,
        arguments: Vec<Reference>,
    },
    Member {
        receiver: Box<Reference>,
        name: String,
    },
    Qualified {
        receiver: Box<Reference>,
        qualification: Qualification,
    },
    /// `D:materialized_as{database=..., table=...}`: a local table whose
    /// `t.name` reads the metric `name` of `D` (semantics §5.3).
    Table {
        domain: Box<Reference>,
        database: String,
        table: String,
    },
}

impl Reference {
    pub(super) fn qualification(&self) -> Option<&Qualification> {
        match self {
            Self::Qualified { qualification, .. } => Some(qualification),
            _ => None,
        }
    }
}

pub use crate::explorer::Options as ExplorerOptions;
use typeql_protocol::protocol::SavedAddress;

#[derive(Deserialize, Serialize)]
#[serde(
    tag = "kind",
    content = "request",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum ExplorerRequest {
    Open(SavedOpen),
    Display(DisplayRequest),
    Compile(DisplayRequest),
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SavedOpen {
    pub address: SavedAddress,
    pub document_url: Option<String>,
    pub options: Option<ExplorerOptions>,
}

#[derive(Deserialize, Serialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum DisplayTarget {
    File { path: String },
    Name { saved: SavedAddress },
    /// The saved declaration in its own file scope (Explorer).
    Declaration { declaration: SavedAddress },
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SavedDisplayScope {
    pub path: Option<String>,
    pub namespace: Option<String>,
    pub views: Option<Vec<crate::lua_boundary::ViewOptions>>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DisplayRequest {
    /// Maximum end-to-end lag in seconds for compilation only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_lag: Option<u64>,
    pub selector: DisplayTarget,
    #[serde(default)]
    pub scope: Option<SavedDisplayScope>,
}
