use super::{BindingView, PresentedType};
use crate::lua_boundary::{CallableDescription, DeclarationLocation};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// First current publication in each contributing file, keyed by project path.
pub struct NamespaceSources {
    pub name: String,
    pub files: BTreeMap<String, DeclarationLocation>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ExpressionView {
    Fact {
        name: String,
        r#type: PresentedType,
    },
    Dimension(SymbolicView),
    Metric(SymbolicView),
    Namespace {
        name: String,
        members: Vec<NamespaceMember>,
    },
    Function(FunctionView),
    Table(TableView),
}

/// A physical table: its rows are facts of `rows`, and `t.name` reads the
/// metric `name` of that set; columns are not readable through `t`.
#[derive(Debug, Deserialize, Serialize)]
pub struct TableView {
    pub name: String,
    /// `database.table`, or `catalog` for a finite catalog.
    pub storage: String,
    /// `namespace.NAME` of a published table.
    pub binding: Option<String>,
    pub definition: Option<DeclarationLocation>,
    /// Physical column names of a published table, in declaration order.
    pub columns: Vec<String>,
    pub rows: SymbolicView,
    pub methods: Vec<MethodDescription>,
}

impl TableView {
    /// The methods called as `t:name(...)` (reverse-sources.md «Таблица»).
    pub fn methods() -> Vec<MethodDescription> {
        vec![MethodDescription {
            name: "with_inverse".into(),
            kind: MethodKind::Function,
            capability: "typeql.tables".into(),
            capabilities: Vec::new(),
            binding: None,
            description: None,
            signature: Some(MethodSignature {
                result: "table".into(),
                min_arguments: 1,
                max_arguments: Some(1),
            }),
        }]
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct SymbolicView {
    pub name: String,
    pub r#type: PresentedType,
    pub domain: Option<PresentedType>,
    pub invertible: bool,
    /// A typed system identity has built-in projections regardless of its display name.
    #[serde(default, rename = "systemId", skip_serializing_if = "std::ops::Not::not")]
    pub system_id: bool,
    /// Structural fields have no declaration and must not enter the selected metric list.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub roles: BTreeMap<String, String>,
    pub metrics: Vec<MetricMember>,
    pub functions: Vec<MethodDescription>,
    #[serde(rename = "commonFunctions")]
    pub common_functions: Vec<MethodDescription>,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub declaration: Option<SymbolicDeclaration>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct SymbolicDeclaration {
    pub binding: BindingView,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub formula: Option<String>,
    pub definition: Option<DeclarationLocation>,
    pub description: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NamespaceMember {
    pub name: String,
    pub kind: NamespaceMemberKind,
    pub type_label: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub enum NamespaceMemberKind {
    Dimension,
    Function,
    Expression,
    Table,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MetricMember {
    pub name: String,
    pub type_label: String,
    pub definition: Option<DeclarationLocation>,
    pub description: Option<String>,
    pub binding: BindingView,
    pub applicability: Applicability,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Applicability {
    Full,
    Partial,
}

impl Applicability {
    pub fn name(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Partial => "partial",
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct FunctionView {
    pub name: String,
    pub parameters: Vec<String>,
    pub variadic: bool,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub declaration: Option<FunctionDeclaration>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct FunctionDeclaration {
    pub definition: DeclarationLocation,
    pub description: Option<String>,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub details: Option<FunctionDetails>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct FunctionDetails {
    pub fallbacks: BTreeMap<String, bool>,
    pub documentation: Option<CallableDescription>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct MethodDescription {
    pub name: String,
    pub kind: MethodKind,
    pub capability: String,
    pub capabilities: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub binding: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signature: Option<MethodSignature>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum MethodKind {
    Function,
    Operator,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct MethodSignature {
    pub result: String,
    pub min_arguments: usize,
    pub max_arguments: Option<usize>,
}
