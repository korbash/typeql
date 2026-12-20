use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DeclarationPhase {
    Module,
    Factory,
}

impl DeclarationPhase {
    pub(crate) fn from_factory(factory: bool) -> Self {
        if factory {
            Self::Factory
        } else {
            Self::Module
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum NameKind {
    DimensionDeclaration,
    MetricDeclaration,
    Export,
    Function,
    /// Which field was appended at this local descriptor's definition.
    PreparedField(String),
    /// An object whose implicit fields can change as a symbolic provider
    /// resolves. Preserve the chosen field namespace, including with_fields_in.
    PreparedExport(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum DiagnosticCode {
    LuaSyntax,
    LuaSyntaxDependency,
    ModuleFailure,
    SqlPlannerDefect,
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
        Self {
            location,
            name: None,
        }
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
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub related: Vec<RelatedLocation>,
}

impl From<DeclarationLocation> for DiagnosticSite {
    fn from(location: DeclarationLocation) -> Self {
        Self {
            location,
            range: None,
            code: None,
            metric: None,
            related: Vec::new(),
        }
    }
}

/// The message is read from the error cell; its source context belongs to the Name.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct CellDiagnostic {
    #[serde(flatten)]
    pub(crate) site: DiagnosticSite,
    pub message: String,
}

impl std::fmt::Display for CellDiagnostic {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}:{}: {}",
            self.site.location.path, self.site.location.line, self.message
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum DiagnosticSubject {
    #[default]
    Unnamed,
    Site {
        scope: String,
        name: String,
    },
    Name(CellNameKey),
    ExportWait { namespace: String, name: String },
}
impl DiagnosticSubject {
    pub(crate) fn member(&self) -> Option<(&str, &str)> {
        match self {
            Self::Site { scope, name } => Some((scope, name)),
            Self::Name(key) => key
                .member()
                .and_then(|(namespace, name)| Some((namespace.public()?, name))),
            Self::Unnamed | Self::ExportWait { .. } => None,
        }
    }
    pub(crate) fn matches(&self, key: &CellNameKey) -> bool {
        match self {
            Self::Name(origin) => {
                origin == key
                    || origin
                        .member()
                        .is_some_and(|member| Some(member) == key.member())
            }
            _ => self.member().is_some_and(|(scope, name)| {
                key.member().is_some_and(|(namespace, member)| {
                    namespace.public() == Some(scope) && member == name
                })
            }),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ImportLocation {
    pub namespace: super::NameNamespace,
    pub definition: Option<DeclarationLocation>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct NameOwner {
    pub(crate) declared_by: String,
    phase: DeclarationPhase,
}

impl NameOwner {
    pub(crate) fn new(declared_by: String, factory: bool) -> Self {
        Self {
            declared_by,
            phase: DeclarationPhase::from_factory(factory),
        }
    }

    pub(crate) fn from_module(declared_by: impl Into<String>) -> Self {
        Self::new(declared_by.into(), false)
    }

    pub(crate) fn is_factory(&self) -> bool {
        self.phase == DeclarationPhase::Factory
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NameMetadata {
    #[serde(flatten)]
    pub(super) origin: NameOwner,
    pub(crate) provenance: NameProvenance,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) construction: Option<DeclarationLocation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) blocked_metric_key: Option<CellNameKey>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Publication {
    pub definition: DeclarationLocation,
    pub doc: PublicationDoc,
    #[serde(default)]
    pub anchor: PublicationAnchor,
}

/// Presentation only. A line from an older row or an uninstrumented call
/// cannot identify a declaration once formatting splits its tokens apart.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum PublicationAnchor {
    #[default]
    Line,
    Token(usize),
    Unresolved,
}

impl From<Option<usize>> for PublicationAnchor {
    fn from(token: Option<usize>) -> Self {
        token.map_or(Self::Line, Self::Token)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum PublicationDoc {
    #[default]
    Undocumented,
    Source(String),
    Explicit(String),
}

impl PublicationDoc {
    pub(crate) fn source(doc: Option<String>) -> Self {
        doc.map_or(Self::Undocumented, Self::Source)
    }

    fn text(&self) -> Option<&str> {
        match self {
            Self::Undocumented => None,
            Self::Source(text) | Self::Explicit(text) => Some(text),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum NameProvenance {
    Declaration {
        kind: NameKind,
        reference: String,
        publication: Publication,
        exported_at: Option<DeclarationLocation>,
    },
    Export {
        kind: NameKind,
        publication: Publication,
    },
    Diagnostic {
        site: DiagnosticSite,
        subject: DiagnosticSubject,
    },
    CallResult {
        declaration: Option<Box<NameProvenance>>,
    },
    Scope {
        definition: DeclarationLocation,
        imports: Vec<ImportLocation>,
    },
    Namespace(DeclarationLocation),
    DefaultNamespace(DeclarationLocation),
    Include(DeclarationLocation),
    MetricValidation(DeclarationLocation),
    ModuleReturn(DeclarationLocation),
    Composition,
    DisplayValue(DeclarationLocation),
    BaseKey(DeclarationLocation),
    PhysicalBinding {
        kind: super::bindings::BindingKind,
        definition: Option<DeclarationLocation>,
    },
    RecoveryDeclaration(Option<DeclarationLocation>),
    /// A column formula of a published table, at its `t.NAME = ...` line.
    TableColumn(DeclarationLocation),
    ImplementationInput,
    Builtin {
        definition: Option<DeclarationLocation>,
    },
    MemberRead,
    LocalValidation(DeclarationLocation),
    /// Retains an escaped Lua value. The original source access owns diagnostics.
    ClosureCapture,
    #[cfg(test)]
    Fixture(super::test_support::FixtureName),
}

#[derive(Serialize)]
pub(super) struct ReportedNameMetadata<'a> {
    declared_by: &'a str,
    declaration_phase: DeclarationPhase,
    #[serde(skip_serializing_if = "Option::is_none")]
    definition: Option<&'a DeclarationLocation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    doc: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    diagnostic: Option<&'a DiagnosticSite>,
    #[serde(skip_serializing_if = "Option::is_none")]
    scope: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<&'a str>,
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    import_locations: &'a [ImportLocation],
    #[serde(skip_serializing_if = "Option::is_none")]
    export_definition: Option<&'a DeclarationLocation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    kind: Option<&'static str>,
}

impl NameMetadata {
    pub(crate) fn is_function(&self) -> bool {
        let mut provenance = &self.provenance;
        while let NameProvenance::CallResult {
            declaration: Some(declaration),
        } = provenance
        {
            provenance = declaration;
        }
        matches!(
            provenance,
            NameProvenance::Export {
                kind: NameKind::Function,
                ..
            }
        )
    }
    /// The published build report predates the graph's provenance enum.
    pub(super) fn report(&self) -> ReportedNameMetadata<'_> {
        let mut provenance = &self.provenance;
        while let NameProvenance::CallResult {
            declaration: Some(declaration),
        } = provenance
        {
            provenance = declaration;
        }
        let kind = match provenance {
            NameProvenance::Declaration { kind, .. } | NameProvenance::Export { kind, .. } => {
                Some(match kind {
                    NameKind::DimensionDeclaration => "dimension-declaration",
                    NameKind::MetricDeclaration => "metric-declaration",
                    NameKind::Export | NameKind::PreparedField(_) | NameKind::PreparedExport(_) => {
                        "export"
                    }
                    NameKind::Function => "function",
                })
            }
            NameProvenance::CallResult { .. } => Some("call-output"),
            NameProvenance::PhysicalBinding { .. } => Some("physical-binding"),
            NameProvenance::ImplementationInput => Some("implementation-input"),
            _ => None,
        };
        let export = match provenance {
            NameProvenance::Declaration {
                exported_at: Some(_),
                ..
            }
            | NameProvenance::Export { .. } => self.definition(),
            _ => None,
        };
        ReportedNameMetadata {
            declared_by: self.owner(),
            declaration_phase: self.origin.phase,
            definition: self.definition(),
            doc: self.doc(),
            diagnostic: self.diagnostic(),
            scope: self
                .diagnostic_subject()
                .and_then(DiagnosticSubject::member)
                .filter(|(scope, _)| !scope.is_empty())
                .map(|(scope, _)| scope),
            name: self
                .diagnostic_subject()
                .and_then(DiagnosticSubject::member)
                .filter(|(scope, _)| !scope.is_empty())
                .map(|(_, name)| name),
            import_locations: self.imports(),
            export_definition: export,
            kind,
        }
    }

    pub(crate) fn new(origin: NameOwner, provenance: NameProvenance) -> Self {
        Self {
            origin,
            provenance,
            construction: None,
            blocked_metric_key: None,
        }
    }

    pub(crate) fn owner(&self) -> &str {
        &self.origin.declared_by
    }

    pub(crate) fn with_owner(mut self, owner: NameOwner) -> Self {
        self.origin = owner;
        self
    }

    pub(crate) fn owner_origin(&self) -> NameOwner {
        self.origin.clone()
    }

    pub(crate) fn is_factory(&self) -> bool {
        self.origin.phase == DeclarationPhase::Factory
    }

    /// The transport node of the declaration in the current execution. It
    /// only matches a later statement of the same run and is never saved.
    pub(crate) fn declaration_ref(&self) -> Option<&str> {
        match &self.provenance {
            NameProvenance::Declaration { reference, .. } if !reference.is_empty() => {
                Some(reference)
            }
            _ => None,
        }
    }

    /// Saved Names do not depend on which modules executed in one run:
    /// the run-local node address is dropped.
    pub(crate) fn forget_declaration_ref(&mut self) {
        let mut provenance = &mut self.provenance;
        loop {
            match provenance {
                NameProvenance::Declaration { reference, .. } => {
                    reference.clear();
                    return;
                }
                NameProvenance::CallResult {
                    declaration: Some(declaration),
                } => provenance = declaration,
                _ => return,
            }
        }
    }

    pub(crate) fn is_exported(&self) -> bool {
        matches!(
            &self.provenance,
            NameProvenance::Declaration {
                exported_at: Some(_),
                ..
            } | NameProvenance::Export { .. }
        )
    }

    pub fn definition(&self) -> Option<&DeclarationLocation> {
        self.provenance.definition()
    }

    pub(crate) fn definition_token(&self) -> Option<usize> {
        let mut provenance = &self.provenance;
        loop {
            match provenance {
                NameProvenance::CallResult {
                    declaration: Some(inner),
                } => provenance = inner,
                NameProvenance::Declaration { publication, .. }
                | NameProvenance::Export { publication, .. } => {
                    return match publication.anchor {
                        PublicationAnchor::Token(token) => Some(token),
                        _ => None,
                    };
                }
                _ => return None,
            }
        }
    }

    pub fn doc(&self) -> Option<&str> {
        self.provenance.doc()
    }

    pub(crate) fn refresh_source_doc(&mut self, next: Option<String>) -> bool {
        self.provenance.refresh_source_doc(next)
    }

    pub(crate) fn diagnostic(&self) -> Option<&DiagnosticSite> {
        match &self.provenance {
            NameProvenance::Diagnostic { site, .. } => Some(site),
            _ => None,
        }
    }

    pub(crate) fn diagnostic_subject(&self) -> Option<&DiagnosticSubject> {
        match &self.provenance {
            NameProvenance::Diagnostic { subject, .. } => Some(subject),
            _ => None,
        }
    }

    pub(crate) fn diagnostic_name(
        origin: NameOwner,
        site: DiagnosticSite,
        subject: DiagnosticSubject,
    ) -> Self {
        Self::new(origin, NameProvenance::Diagnostic { site, subject })
    }

    pub(crate) fn imports(&self) -> &[ImportLocation] {
        match &self.provenance {
            NameProvenance::Scope { imports, .. } => imports,
            _ => &[],
        }
    }

    pub(crate) fn related(&self, name: Option<String>) -> Option<RelatedLocation> {
        self.definition()
            .cloned()
            .map(|location| RelatedLocation { location, name })
    }

    pub(crate) fn construction(&self) -> Option<&DeclarationLocation> {
        self.construction.as_ref().or_else(|| self.definition())
    }

    pub(crate) fn with_construction(mut self, construction: Option<DeclarationLocation>) -> Self {
        self.construction = construction;
        self
    }

    pub(crate) fn attach_export(&mut self, publication: Publication) {
        match &mut self.provenance {
            NameProvenance::Declaration {
                publication: declaration,
                exported_at,
                ..
            } => {
                *exported_at = Some(publication.definition);
                declaration.anchor = publication.anchor;
                declaration.doc = publication.doc;
            }
            _ => {
                self.provenance = NameProvenance::Export {
                    kind: NameKind::Export,
                    publication,
                }
            }
        }
    }

    pub(crate) fn cache_result(&mut self) {
        let previous = std::mem::replace(
            &mut self.provenance,
            NameProvenance::CallResult { declaration: None },
        );
        self.provenance = NameProvenance::CallResult {
            declaration: Some(Box::new(previous)),
        };
    }

    pub(crate) fn restore_declaration(&mut self) -> Result<()> {
        let NameProvenance::CallResult { declaration } = &mut self.provenance else {
            return Err("memo declaration has invalid provenance".into());
        };
        self.provenance = *declaration
            .take()
            .ok_or("memo declaration has no publication")?;
        Ok(())
    }
}

impl NameProvenance {
    fn definition(&self) -> Option<&DeclarationLocation> {
        match self {
            Self::Declaration { publication, .. } | Self::Export { publication, .. }
                if publication.anchor == PublicationAnchor::Unresolved =>
            {
                None
            }
            Self::Declaration {
                publication,
                exported_at,
                ..
            } => Some(exported_at.as_ref().unwrap_or(&publication.definition)),
            Self::Export { publication, .. } => Some(&publication.definition),
            Self::Scope { definition, .. }
            | Self::Namespace(definition)
            | Self::DefaultNamespace(definition)
            | Self::Include(definition)
            | Self::DisplayValue(definition)
            | Self::BaseKey(definition)
            | Self::MetricValidation(definition)
            | Self::LocalValidation(definition)
            | Self::TableColumn(definition)
            | Self::ModuleReturn(definition) => Some(definition),
            Self::Builtin { definition, .. }
            | Self::PhysicalBinding { definition, .. }
            | Self::RecoveryDeclaration(definition) => definition.as_ref(),
            Self::CallResult { declaration } => declaration.as_deref().and_then(Self::definition),
            #[cfg(test)]
            Self::Fixture(fixture) => fixture.definition.as_ref(),
            _ => None,
        }
    }

    fn doc(&self) -> Option<&str> {
        match self {
            Self::Declaration { publication, .. } | Self::Export { publication, .. } => {
                publication.doc.text()
            }
            Self::CallResult { declaration } => declaration.as_deref().and_then(Self::doc),
            #[cfg(test)]
            Self::Fixture(fixture) => fixture.doc.as_deref(),
            _ => None,
        }
    }

    fn refresh_source_doc(&mut self, next: Option<String>) -> bool {
        match self {
            Self::Declaration { publication, .. } | Self::Export { publication, .. } => {
                let next = PublicationDoc::source(next);
                if matches!(publication.doc, PublicationDoc::Explicit(_)) || publication.doc == next
                {
                    return false;
                }
                publication.doc = next;
                true
            }
            Self::CallResult {
                declaration: Some(declaration),
            } => declaration.refresh_source_doc(next),
            _ => false,
        }
    }

    pub(crate) fn visit_locations(
        &mut self,
        visit: &mut impl FnMut(&mut DeclarationLocation) -> Result<()>,
        publication_site: &mut impl FnMut(
            &mut DeclarationLocation,
            &mut PublicationAnchor,
        ) -> Result<()>,
    ) -> Result<()> {
        match self {
            Self::Declaration {
                publication,
                exported_at,
                ..
            } => {
                if let Some(location) = exported_at {
                    if *location == publication.definition {
                        publication_site(location, &mut publication.anchor)?;
                        publication.definition.clone_from(location);
                    } else {
                        visit(&mut publication.definition)?;
                        publication_site(location, &mut publication.anchor)?;
                    }
                } else {
                    publication_site(&mut publication.definition, &mut publication.anchor)?;
                }
            }
            Self::Export { publication, .. } => {
                publication_site(&mut publication.definition, &mut publication.anchor)?;
            }
            Self::Diagnostic { site, .. } => {
                visit(&mut site.location)?;
                for related in &mut site.related {
                    visit(&mut related.location)?;
                }
            }
            // The scope itself always denotes the start of the file, even
            // if a trivia edit moves the first statement. Only imports move.
            Self::Scope { imports, .. } => {
                for import in imports {
                    if let Some(location) = &mut import.definition {
                        visit(location)?;
                    }
                }
            }
            Self::MetricValidation(location) => {
                // A validation follows its declaration when all tokens on
                // this line moved together. Preserve the ordinary fallback
                // if trivia split the line and no token identifies the check.
                let mut anchor = PublicationAnchor::Line;
                publication_site(location, &mut anchor)?;
                if anchor == PublicationAnchor::Unresolved {
                    visit(location)?;
                }
            }
            Self::Namespace(location)
            | Self::DefaultNamespace(location)
            | Self::Include(location)
            | Self::LocalValidation(location)
            | Self::TableColumn(location)
            | Self::ModuleReturn(location) => visit(location)?,
            Self::RecoveryDeclaration(Some(location))
            | Self::PhysicalBinding {
                definition: Some(location),
                ..
            }
            | Self::Builtin {
                definition: Some(location),
                ..
            } => visit(location)?,
            Self::CallResult {
                declaration: Some(declaration),
            } => declaration.visit_locations(visit, publication_site)?,
            #[cfg(test)]
            Self::Fixture(fixture) => {
                if let Some(location) = &mut fixture.definition {
                    visit(location)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

impl Store {
    pub(crate) fn name_owner(&self, site: Option<&DeclarationLocation>) -> Result<NameOwner> {
        if let Some((module, factory)) = self.saved_name_context() {
            return Ok(NameOwner::new(module, factory));
        }
        site.map(|site| NameOwner::from_module(self.module_namespace(&site.path)))
            .ok_or_else(|| {
                crate::CoreError::Internal("name publication has no module owner".into())
            })
    }
}
