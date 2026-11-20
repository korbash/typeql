use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DeclarationPhase {
    Module,
    Factory,
}

impl DeclarationPhase {
    pub(crate) fn from_factory(factory: bool) -> Self {
        if factory { Self::Factory } else { Self::Module }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum NameKind {
    DimensionDeclaration,
    MetricDeclaration,
    Export,
    Function,
    PhysicalBinding,
    ImplementationColumn,
    ImplementationInput,
    CallOutput,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DiagnosticCode {
    LuaSyntax,
    LuaSyntaxDependency,
    ModuleFailure,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct RelatedLocation {
    #[serde(flatten)]
    pub location: DeclarationLocation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl From<DeclarationLocation> for RelatedLocation {
    fn from(location: DeclarationLocation) -> Self {
        Self { location, name: None }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct DiagnosticSite {
    #[serde(flatten)]
    pub location: DeclarationLocation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<SyntaxRange>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<DiagnosticCode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metric: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub related: Option<Vec<Option<RelatedLocation>>>,
}

impl From<DeclarationLocation> for DiagnosticSite {
    fn from(location: DeclarationLocation) -> Self {
        Self { location, range: None, code: None, metric: None, related: None }
    }
}

/// The message is read from the error cell; its source context belongs to the Name.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct CellDiagnostic {
    #[serde(flatten)]
    pub(crate) site: DiagnosticSite,
    pub message: String,
}

impl std::fmt::Display for CellDiagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}: {}", self.site.location.path, self.site.location.line, self.message)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct DiagnosticSubject {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ImportLocation {
    pub namespace: String,
    pub definition: Option<DeclarationLocation>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NameMetadata {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub definition: Option<DeclarationLocation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub declared_by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) declaration_phase: Option<DeclarationPhase>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub explicit_doc: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) diagnostic: Option<DiagnosticSite>,
    #[serde(flatten)]
    pub(crate) subject: DiagnosticSubject,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) declaration_ref: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) import_locations: Vec<ImportLocation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) export_definition: Option<DeclarationLocation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) kind: Option<NameKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) description: Option<String>,
}

impl NameMetadata {
    pub(crate) fn owner(&self) -> &str {
        self.declared_by.as_deref().unwrap_or("")
    }

    pub(crate) fn is_factory(&self) -> bool {
        self.declaration_phase == Some(DeclarationPhase::Factory)
    }

    pub(crate) fn related(&self, name: Option<String>) -> Option<RelatedLocation> {
        self.definition.clone().map(|location| RelatedLocation { location, name })
    }
}
