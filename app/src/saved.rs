//! Commands queued after the owner has published all preceding saves.
use crate::{platform, protocol::Explorer, syntax};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use typeql_core::read_model::{
    ExplorerRequest, ExportSite, InspectSelector, InspectTarget, Reference, SavedSource,
    SchemaTable,
};
use typeql_core::statistics::verification::{
    VerificationHistory, VerificationManifest, VerificationRequest,
};
use typeql_core::statistics::{AcceptanceContext, HistoryInput, StatisticsManifest};
use typeql_protocol::lua::{SyntaxPosition, SyntaxRange};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FailureReason {
    InvalidParameters,
    Cancelled,
    InputsChanged,
    TimedOut,
    ResourceLimit,
    Internal,
}

#[derive(Clone, Debug)]
pub struct RequestFailure {
    pub(crate) reason: FailureReason,
    pub(crate) message: String,
    pub(crate) data: Option<typeql_core::ReadFailure>,
}
impl RequestFailure {
    pub(crate) fn new(reason: FailureReason, message: impl Into<String>) -> Self {
        Self {
            reason,
            message: message.into(),
            data: None,
        }
    }
    pub(crate) fn invalid(message: impl Into<String>) -> Self {
        Self::new(FailureReason::InvalidParameters, message)
    }
    pub(crate) fn cancelled() -> Self {
        Self::new(FailureReason::Cancelled, "TypeQL request cancelled")
    }
}
impl std::fmt::Display for RequestFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for RequestFailure {}
impl From<&str> for RequestFailure {
    fn from(message: &str) -> Self {
        Self::new(FailureReason::Internal, message)
    }
}
impl From<String> for RequestFailure {
    fn from(message: String) -> Self {
        Self::new(FailureReason::Internal, message)
    }
}
impl From<RequestFailure> for String {
    fn from(failure: RequestFailure) -> Self {
        failure.message
    }
}
impl From<typeql_core::CoreError> for RequestFailure {
    fn from(error: typeql_core::CoreError) -> Self {
        let message = error.to_string();
        match error {
            typeql_core::CoreError::InputConflict(_) => {
                Self::new(FailureReason::InputsChanged, message)
            }
            typeql_core::CoreError::Limit(_) | typeql_core::CoreError::LocatedLimit { .. } => {
                Self::new(FailureReason::ResourceLimit, message)
            }
            typeql_core::CoreError::Read(data) => Self {
                reason: FailureReason::Internal,
                message,
                data: Some(data),
            },
            _ => Self::from(message),
        }
    }
}

pub(crate) fn catch_request_panic<T>(
    operation: &str,
    execute: impl FnOnce() -> T,
) -> Result<T, RequestFailure> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(execute)).map_err(|payload| {
        let message = payload
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| payload.downcast_ref::<&str>().copied())
            .unwrap_or("unknown error");
        RequestFailure::from(format!("{operation} panicked: {message}"))
    })
}

#[cfg(test)]
#[test]
fn a_panicking_saved_request_returns_an_internal_failure() {
    let error = catch_request_panic("Saved request", || panic!("test failure")).unwrap_err();
    assert_eq!(error.reason, FailureReason::Internal);
    assert_eq!(error.message, "Saved request panicked: test failure");
    assert_eq!(catch_request_panic("Saved request", || 7).unwrap(), 7);
}

/// Send the archive digest first. Only send the actual manifest on a mismatch.
#[derive(Deserialize, Serialize)]
pub(crate) enum OriginalManifest {
    Full(Box<StatisticsManifest>),
    Digest([u8; 32]),
    History(Box<VerificationHistory>),
}

pub(crate) fn verification_context(
    scope: typeql_core::statistics::AccessScope,
    slice: Option<String>,
) -> Result<AcceptanceContext, RequestFailure> {
    use std::time::{SystemTime, UNIX_EPOCH};
    Ok(AcceptanceContext {
        scope,
        slice,
        now: SystemTime::now().duration_since(UNIX_EPOCH)
            .map_err(|error| error.to_string())?.as_secs(),
        max_age: None,
    })
}

pub(crate) fn manifest_digest(manifest: &StatisticsManifest) -> Result<[u8; 32], RequestFailure> {
    use sha2::{Digest, Sha256};
    let bytes = serde_json::to_vec(manifest).map_err(|error| error.to_string())?;
    Ok(Sha256::digest(bytes).into())
}

pub(crate) fn statistics_manifest(
    model: &typeql_core::PublishedModel,
    scope: typeql_core::statistics::AccessScope,
    slice: Option<String>,
    registries: &[HistoryInput],
) -> Result<StatisticsManifest, RequestFailure> {
    if registries.is_empty() {
        Ok(model.statistics_manifest(scope, slice)?)
    } else {
        Ok(model.history_statistics_manifest(scope, slice, registries)?)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StatisticsInput {
    pub scope: typeql_core::statistics::AccessScope,
    pub slice: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub registries: Vec<HistoryInput>,
    pub max_age: Option<u64>,
    pub run: typeql_core::statistics::CompletedRun,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original: Option<OriginalManifest>,
}

impl StatisticsInput {
    pub fn current(
        &self,
        model: &typeql_core::PublishedModel,
    ) -> Result<(StatisticsManifest, AcceptanceContext), RequestFailure> {
        // Check the job results on the recorded slice and the caller's
        // access scope. Eligibility for reuse depends on today's context.
        let manifest = statistics_manifest(
            model,
            self.scope.clone(),
            self.run.slice.clone(),
            &self.registries,
        )?;
        let mut context = verification_context(self.scope.clone(), self.slice.clone())?;
        context.max_age = self.max_age;
        Ok((manifest, context))
    }

    pub fn verification(
        &self,
        model: &typeql_core::PublishedModel,
        history: &VerificationHistory,
    ) -> Result<typeql_core::statistics::verification::VerificationReport, RequestFailure> {
        let context = verification_context(self.scope.clone(), self.slice.clone())?;
        let report = model.accept_verification(history, &context)?;
        if self.run.id() != report.acceptance.run_id {
            return Err(RequestFailure::invalid("verification history ends with another run"));
        }
        Ok(report)
    }
}

#[derive(Deserialize, Serialize)]
#[serde(
    tag = "operation",
    content = "request",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub(crate) enum SavedRequest {
    ReadBindings { profile: typeql_protocol::refresh::SchemaProfile },
    CompileRelease {
        request: Box<typeql_core::read_model::DisplayRequest>,
        manifest: Box<typeql_protocol::read_manifest::ReadManifest>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        predecessors: Vec<typeql_protocol::read_manifest::ReadManifest>,
        database: String,
    },
    Editor(EditorRead),
    Diagnostic { path: String },
    Check,
    ExplorerCatalog,
    LookupObject { namespace: String, name: String },
    Inspect(InspectTarget),
    InspectModel(InspectSelector),
    Schema,
    DataTests,
    RefreshPlan {
        request: Box<typeql_protocol::refresh::RefreshRequest>,
        base_only: bool,
    },
    HistoryDelivery {
        preview: Box<typeql_protocol::refresh::RefreshPlan>,
        generation: String,
        registry: Box<typeql_protocol::refresh::HistoryRegistry>,
    },
    RefreshRelease {
        dialect: String,
        scope: typeql_protocol::refresh::AccessScope,
        snapshot: Option<Box<typeql_protocol::refresh::ReleaseSnapshot>>,
    },
    StatisticsManifest {
        scope: typeql_core::statistics::AccessScope,
        slice: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        registries: Vec<HistoryInput>,
    },
    StatisticsReport(Box<StatisticsInput>),
    VerificationManifest {
        scope: typeql_core::statistics::AccessScope,
        slice: String,
        request: Box<VerificationRequest>,
    },
    CompileSql {
        request: Box<typeql_core::read_model::DisplayRequest>,
        statistics: Option<Box<StatisticsInput>>,
        budget_ms: Option<u64>,
        bind_slot: bool,
    },
    Explorer(Box<ExplorerRequest>),
    Lua(CliRequest),
}

#[derive(Deserialize, Serialize)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub(crate) enum SavedReply {
    Compiled {
        projection: Value,
        reads: Vec<typeql_core::read_model::RelationRead>,
        local: Option<(String, Vec<typeql_protocol::read_manifest::ReadBinding>)>,
    },
    ReadBindings { build: String, bindings: Vec<typeql_protocol::read_manifest::ReadBinding> },
    // Presentation replies are encoded before crossing the workspace-owner channel.
    Editor(Value),
    Diagnostic(DiagnosticReport),
    Checked(Value),
    ObjectLookup(typeql_core::read_model::ObjectLookup),
    Inspection(Value),
    ModelInspection(Value),
    Schema(Vec<SchemaTable>),
    DataTests(Vec<typeql_core::data_tests::DataTest>),
    RefreshPlan(Box<typeql_protocol::refresh::RefreshPlan>),
    HistoryDelivery(typeql_core::refresh::HistoryDelivery),
    RefreshRelease(Box<typeql_protocol::refresh::ReleaseRequest>),
    StatisticsManifest(Box<typeql_core::statistics::StatisticsManifest>),
    StatisticsReport(Value),
    VerificationManifest(Box<VerificationManifest>),
    OriginalManifestRequired,
    Explorer(Value),
    Lua(Value),
}

impl SavedRequest {
    /// CLI and server consume the same complete, framed owner reply.
    /// Check the wire data before serde normalizes it, then check links
    /// across all pages after decoding and verifying job fingerprints.
    pub(crate) fn decode_reply(&self, packet: Value) -> Result<SavedReply, RequestFailure> {
        let decode = |packet| {
            serde_json::from_value(packet).map_err(|e| RequestFailure::from(e.to_string()))
        };
        let Self::StatisticsManifest { scope, slice, .. } = self else {
            return decode(packet);
        };
        typeql_protocol::contract::validate("StatisticsManifest", &packet["value"])?;
        let reply = decode(packet)?;
        let SavedReply::StatisticsManifest(manifest) = &reply else {
            return Err("unexpected statistics manifest reply".into());
        };
        manifest
            .validate_catalog(scope, slice.as_deref())
            .map_err(|reason| format!("invalid statistics manifest: {reason:?}"))?;
        Ok(reply)
    }

    /// Only whole-model inventories use the multi-frame reply protocol.
    pub(crate) fn workspace_method(&self) -> &'static str {
        match self {
            Self::DataTests
            | Self::ExplorerCatalog
            | Self::StatisticsManifest { .. }
            | Self::VerificationManifest { .. }
            | Self::RefreshRelease { .. } => "execute_catalog",
            _ => "execute_saved",
        }
    }

    pub fn original_manifest(&mut self) -> Option<&mut OriginalManifest> {
        match self {
            Self::CompileSql { statistics: Some(input), .. } => input.original.as_mut(),
            _ => None,
        }
    }
}

impl SavedReply {
    pub(crate) fn compiled(
        mut result: typeql_core::read_model::CompiledProjection,
        local: Option<&typeql_core::PublishedModel>,
    ) -> Result<Self, RequestFailure> {
        let reads = std::mem::take(&mut result.query.reads);
        let local = local.map(|model| model.query_bindings(&reads)).transpose()?;
        Ok(Self::Compiled { projection: wire(result)?, reads, local })
    }

    pub(crate) fn wire(self) -> Result<Value, String> {
        match self {
            Self::Compiled { projection: reply, .. }
            | Self::Editor(reply)
            | Self::Lua(reply)
            | Self::Inspection(reply)
            | Self::ModelInspection(reply)
            | Self::StatisticsReport(reply)
            | Self::Explorer(reply)
            | Self::Checked(reply) => Ok(reply),
            Self::Diagnostic(reply) => wire(reply),
            Self::ObjectLookup(reply) => wire(reply),
            Self::Schema(reply) => wire(reply),
            Self::DataTests(reply) => wire(reply),
            Self::RefreshPlan(reply) => wire(reply),
            Self::HistoryDelivery(reply) => wire(reply),
            Self::RefreshRelease(reply) => wire(reply),
            Self::ReadBindings { build, bindings } => Ok(json!({"build": build, "bindings": bindings})),
            Self::StatisticsManifest(reply) => wire(reply),
            Self::VerificationManifest(reply) => wire(reply),
            Self::OriginalManifestRequired => Err("Missing statistics manifest".into()),
        }
    }
}

pub(crate) fn wire<T: Serialize>(value: T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|error| error.to_string())
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum CliRequest {
    Request { client: String, request: Value },
    Close { client: String },
}

#[derive(Clone, Copy)]
pub(crate) enum EditorOperation {
    Hover,
    Definition,
    Completion,
}

impl EditorOperation {
    pub(crate) fn parse(operation: &str) -> Option<Self> {
        match operation {
            "hover" => Some(Self::Hover),
            "definition" => Some(Self::Definition),
            "completion" => Some(Self::Completion),
            _ => None,
        }
    }

    pub(crate) fn empty(self) -> Value {
        match self {
            Self::Completion => json!({"isIncomplete":false,"items":[]}),
            Self::Hover | Self::Definition => Value::Null,
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum EditorPresentation {
    Hover {
        identifier: syntax::Identifier,
        method: bool,
    },
    Definition {
        method: bool,
    },
    Completion {
        prefix: String,
        method_access: bool,
    },
}

impl EditorPresentation {
    pub(crate) fn operation(&self) -> EditorOperation {
        match self {
            Self::Hover { .. } => EditorOperation::Hover,
            Self::Definition { .. } => EditorOperation::Definition,
            Self::Completion { .. } => EditorOperation::Completion,
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EditorRead {
    pub(crate) path: String,
    pub(crate) presentation: EditorPresentation,
    pub(crate) probe: Option<EditorProbe>,
    pub(crate) explorer: Option<EditorExplorer>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EditorExplorer {
    pub(crate) url: String,
    pub(crate) access_token: Option<String>,
}
impl From<&Explorer> for EditorExplorer {
    fn from(explorer: &Explorer) -> Self {
        Self {
            url: explorer.url.clone(),
            access_token: explorer.access_token.clone(),
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EditorProbe {
    pub(crate) expression: String,
    pub(crate) access: Option<typeql_core::read_model::SourceAccess>,
    pub(crate) declaration: Option<ExportSite>,
    pub(crate) reference: Option<Reference>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) call_namespace: Option<typeql_core::read_model::Namespace>,
}

impl EditorRead {
    pub(crate) fn hover_or_definition(
        operation: EditorOperation,
        syntax: &syntax::HoverSyntax,
        path: &std::path::Path,
        source: &str,
        explorer: Option<&Explorer>,
    ) -> Self {
        use syntax::HoverRole;
        let expression = match syntax.role {
            HoverRole::Method => syntax.receiver.as_deref(),
            HoverRole::Identifier | HoverRole::Member => syntax
                .assigned_target
                .as_deref()
                .or(syntax.expression.as_deref()),
        };
        let probe = expression.map(|expression| {
            let (declaration, reference) = match syntax.role {
                HoverRole::Member if syntax.assigned_target.is_some() => (
                    Some(ExportSite {
                        name: syntax.identifier.name.clone(),
                        line: syntax.identifier.range.start.line,
                    }),
                    syntax::saved_namespace_reference(source, syntax.identifier_offset, expression),
                ),
                HoverRole::Identifier if syntax.assigned_local => {
                    let reference = syntax
                        .local_dimension
                        .map(|constructor_line| Reference::LocalDimension {
                            constructor_line,
                            before_line: syntax.identifier.range.start.line as u64 + 1,
                        })
                        .or_else(|| {
                            syntax::saved_namespace_reference(
                                source,
                                syntax.identifier_offset,
                                syntax.expression.as_deref()?,
                            )
                        });
                    (None, reference)
                }
                _ => (
                    None,
                    syntax::saved_namespace_reference(source, syntax.identifier_offset, expression),
                ),
            };
            let call_namespace = syntax.namespace_call.as_deref().and_then(|call| {
                match syntax::saved_namespace_reference(source, syntax.identifier_offset, call)? {
                    Reference::Namespace {
                        namespace,
                        object: None,
                    } => Some(namespace),
                    _ => None,
                }
            });
            EditorProbe {
                call_namespace,
                expression: expression.into(),
                access: syntax::access_offset(source, syntax)
                    .or_else(|| declaration.as_ref().map(|_| syntax.identifier_offset))
                    .and_then(|offset| typeql_core::read_model::SourceAccess::at(source, offset)),
                declaration,
                reference,
            }
        });
        let method = syntax.role == HoverRole::Method;
        let presentation = match operation {
            EditorOperation::Hover => EditorPresentation::Hover {
                identifier: syntax.identifier.clone(),
                method,
            },
            EditorOperation::Definition => EditorPresentation::Definition { method },
            EditorOperation::Completion => unreachable!("completion uses its own syntax"),
        };
        Self {
            path: platform::normalized(path),
            presentation,
            probe,
            explorer: explorer.map(EditorExplorer::from),
        }
    }

    pub(crate) fn completion(
        syntax: syntax::CompletionSyntax,
        path: &std::path::Path,
        source: &str,
        explorer: Option<&Explorer>,
    ) -> Self {
        let reference =
            syntax::saved_namespace_reference(source, syntax.receiver_end, &syntax.receiver);
        // Keep qualified views on their own selection path.
        let access = match &reference {
            Some(Reference::LocalDimension { .. }) => syntax.read_offset.and_then(|offset| {
                typeql_core::read_model::SourceAccess::receiver_at(source, offset)
            }),
            _ => None,
        };
        let probe = Some(EditorProbe {
            call_namespace: None,
            access,
            reference,
            expression: syntax.receiver,
            declaration: None,
        });
        Self {
            path: platform::normalized(path),
            presentation: EditorPresentation::Completion {
                prefix: syntax.prefix,
                method_access: syntax.method_access,
            },
            probe,
            explorer: explorer.map(EditorExplorer::from),
        }
    }
}

#[derive(Deserialize, Serialize)]
pub(crate) struct DiagnosticReport {
    #[serde(flatten)]
    pub(crate) source: Option<SavedSource>,
    pub(crate) items: Vec<DiagnosticItem>,
}

impl DiagnosticReport {
    pub(crate) fn failure(message: String) -> Self {
        Self {
            source: None,
            items: vec![DiagnosticItem::new(message, None, 0)],
        }
    }
}

#[derive(Deserialize, Serialize)]
pub(crate) struct DiagnosticItem {
    range: SyntaxRange,
    severity: u8,
    source: String,
    message: String,
    #[serde(rename = "relatedInformation", default, skip_serializing_if = "Vec::is_empty")]
    related: Vec<DiagnosticRelated>,
}

#[derive(Deserialize, Serialize)]
struct DiagnosticRelated {
    location: DiagnosticLocation,
    message: String,
}

#[derive(Deserialize, Serialize)]
struct DiagnosticLocation {
    uri: String,
    range: SyntaxRange,
}

impl DiagnosticItem {
    pub(crate) fn new(message: String, range: Option<SyntaxRange>, line: usize) -> Self {
        Self {
            range: range.unwrap_or(SyntaxRange {
                start: SyntaxPosition { line, character: 0 },
                end: SyntaxPosition { line, character: 1 },
            }),
            severity: 1,
            source: "TypeQL".into(),
            message,
            related: Vec::new(),
        }
    }

    pub(crate) fn from_saved(diagnostic: typeql_core::read_model::SavedDiagnostic) -> Self {
        let mut item = Self::new(diagnostic.message, diagnostic.range, diagnostic.line.saturating_sub(1));
        item.related = diagnostic.related.into_iter().map(|(location, message)| {
            let line = (location.line as usize).saturating_sub(1);
            DiagnosticRelated {
                location: DiagnosticLocation {
                    uri: crate::platform::file_uri(std::path::Path::new(&location.path)),
                    range: SyntaxRange {
                        start: SyntaxPosition { line, character: 0 },
                        end: SyntaxPosition { line, character: 1 },
                    },
                },
                message: message.unwrap_or_else(|| "Related location".into()),
            }
        }).collect();
        item
    }
}
