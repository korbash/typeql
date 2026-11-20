//! Symbolic messages shared with the Lua executor. The app owns wire encoding.
use crate::storage::cell_operation::TableKey;
use serde::{Deserialize, Serialize};

pub use crate::scope::{Import as NamespaceView, View as ViewOptions};
pub use crate::storage::{CellId, CellInput, CellNameKey};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum DimensionInput {
    Name {
        #[serde(rename = "$typeql_name")]
        key: CellNameKey,
    },
    Cell {
        #[serde(rename = "$typeql_cell")]
        cell: CellId,
    },
    Set(Box<SetSyntax>),
    Builtin {
        #[serde(rename = "$typeql_builtin")]
        builtin: BuiltinName,
    },
    Refinement(Box<RefinementSyntax>),
    Bound { #[serde(rename = "$typeql_bound")] bound: SetBound },
    Literal {
        #[serde(rename = "$typeql_literal")]
        literal: Box<ScalarSyntax>,
    },
    Address(String),
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SetSyntax {
    #[serde(rename = "$typeql_set")]
    pub(crate) operator: SetOperator,
    pub(crate) left: DimensionInput,
    pub(crate) right: Option<DimensionInput>,
    #[serde(default)]
    pub(crate) fields: Vec<SetField>,
}

pub use crate::semantic_plan::identity::BuiltinKind as BuiltinName;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub enum SetBound { Empty, Any }

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RefinementSyntax {
    #[serde(rename = "$typeql_refinement")]
    pub(crate) parent: DimensionInput,
    pub(crate) predicate: Option<String>,
    pub(crate) temporal: Option<String>,
    pub(crate) unit: Option<String>,
    pub(crate) step: Option<f64>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SetField {
    pub name: String,
    #[serde(rename = "type")]
    pub dimension: DimensionInput,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SetOperator {
    Union,
    PublicUnion,
    Intersection,
    Negate,
    Product,
    NamedProduct,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum LuaScalar {
    Boolean(bool),
    Integer(i64),
    Number(f64),
    String(String),
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DeclarationLocation {
    pub path: String,
    pub line: u64,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ImportFact {
    #[serde(flatten)]
    pub(crate) view: NamespaceView,
    pub(crate) definition: Option<DeclarationLocation>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExecutedScope {
    pub(crate) imports: Vec<ImportFact>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeclarationBatch {
    pub(crate) records: Vec<NameUpdate>,
    pub(crate) builtin_context: Option<SdkSeed>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct NameUpdate {
    #[serde(rename = "project")]
    pub(crate) store: Option<String>,
    #[serde(default, rename = "builtin_context")]
    pub(crate) seed_sdk: bool,
    #[serde(flatten)]
    pub(crate) fact: NameFact,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum NameFact {
    Project(ProjectDeclaration),
    Dimension(DimensionDeclaration),
    Binary(BinaryConstruction),
    Unary(UnaryConstruction),
    Member(MemberConstruction),
    Call(CallConstruction),
    Sdk(SdkConstruction),
    FileScope { path: String, scope: ExecutedScope },
    DefaultNamespace { path: String, namespace: String, location: DeclarationLocation },
    NamespaceInclude { namespace: String, view: NamespaceView, location: DeclarationLocation },
    Export(ExportDeclaration),
    Namespace(NamespaceDeclaration),
    Field(FieldPublication),
    Formula(FormulaPublication),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SdkSeed {
    #[serde(default)]
    pub(crate) builtins: Vec<BuiltinDeclaration>,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct ExpressionSite {
    #[serde(rename = "ref")]
    pub(crate) reference: String,
    pub(crate) location: Option<DeclarationLocation>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct MemberConstruction {
    #[serde(flatten)]
    pub(crate) site: ExpressionSite,
    pub(crate) receiver: DimensionInput,
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) scope: DisplayScope,
    pub(crate) access: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CallConstruction {
    #[serde(flatten)]
    pub(crate) site: ExpressionSite,
    pub(crate) callee: DimensionInput,
    pub(crate) arguments: Vec<LuaArgument>,
    pub(crate) builtin: Option<BuiltinCall>,
    #[serde(default)]
    pub(crate) receiver_argument_normalized: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum BuiltinCall { Filter }

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(crate) enum LuaArgument {
    Reference(ArgumentReference),
    Dimension(ArgumentDimension),
    Scalar(ScalarSyntax),
    Compound(CompoundArgument),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ArgumentReference {
    pub(crate) reference: DimensionInput,
    pub(crate) dimension: Option<DimensionInput>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ArgumentDimension {
    pub(crate) dimension: DimensionInput,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub(crate) enum CompoundArgument {
    Table {
        #[serde(deserialize_with = "argument_entries")]
        entries: std::collections::BTreeMap<TableKey, LuaArgument>,
    },
}

fn argument_entries<'de, D: serde::Deserializer<'de>>(deserializer: D)
    -> Result<std::collections::BTreeMap<TableKey, LuaArgument>, D::Error>
{
    use std::collections::BTreeMap;
    let entries = BTreeMap::<String, LuaArgument>::deserialize(deserializer)?;
    Ok(entries.into_iter().map(|(key, value)| {
        let key = if let Some(name) = key.strip_prefix("s:") {
            TableKey::Name(name.into())
        } else if let Some(index) = key.strip_prefix("n:").and_then(|index| index.parse().ok()) {
            TableKey::Index(index)
        } else {
            TableKey::Other(key)
        };
        (key, value)
    }).collect())
}

impl LuaArgument {
    pub(crate) fn reference(&self) -> Option<&DimensionInput> {
        match self { Self::Reference(value) => Some(&value.reference), _ => None }
    }
    pub(crate) fn dimension(&self) -> Option<&DimensionInput> {
        match self {
            Self::Reference(value) => value.dimension.as_ref(),
            Self::Dimension(value) => Some(&value.dimension),
            _ => None,
        }
    }
    pub(crate) fn entries(&self) -> Option<&std::collections::BTreeMap<TableKey, LuaArgument>> {
        match self { Self::Compound(CompoundArgument::Table { entries }) => Some(entries), _ => None }
    }
    pub(crate) fn scalar(&self) -> Option<&ScalarSyntax> {
        match self { Self::Scalar(value) => Some(value), _ => None }
    }
    pub(crate) fn inputs(&self, visit: &mut impl FnMut(&DimensionInput)) {
        match self {
            Self::Reference(reference) => {
                visit(&reference.reference);
                if let Some(dimension) = &reference.dimension { visit(dimension); }
            }
            Self::Dimension(dimension) => visit(&dimension.dimension),
            Self::Scalar(scalar) => { if let Some(dtype) = &scalar.dtype { visit(dtype); } }
            Self::Compound(CompoundArgument::Table { entries }) => {
                for entry in entries.values() { entry.inputs(visit); }
            }
        }
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct SdkConstruction {
    #[serde(flatten)]
    pub(crate) site: ExpressionSite,
    #[serde(default)]
    pub(crate) scope: DisplayScope,
    #[serde(flatten)]
    pub(crate) operation: SdkOperator,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "name", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum SdkOperator {
    Literal { value: ScalarSyntax },
    Duration { value: ScalarSyntax },
    OneOf { alternatives: Vec<DimensionInput> },
    Pair { values: Vec<ProductComponent>, #[serde(default)] named: bool },
    Tuple { values: Vec<ProductComponent>, #[serde(default)] named: bool },
    CubePopulation { by: LuaArgument },
    CubeAxis { value: DimensionInput, role: String },
    CubeLevel { value: DimensionInput },
    Defined { value: DimensionInput },
    Fact { value: DimensionInput },
    Witness { value: DimensionInput },
    BindingSource {
        domain: DimensionInput,
        storage: TableBinding,
    },
    BindingCatalog {
        domain: DimensionInput,
        #[serde(deserialize_with = "physical_rows")]
        rows: Vec<std::collections::BTreeMap<String, crate::storage::bindings::PhysicalLiteral>>,
        label: Option<String>,
    },
    BindingRead {
        source: PhysicalInput,
    },
    BindingFrom {
        target: DimensionInput,
        target_scope: DisplayScope,
        decoded: DimensionInput,
        decoded_scope: DisplayScope,
        sources: Vec<NamedSource>,
        identity: String,
    },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProductComponent {
    pub(crate) name: Option<String>,
    pub(crate) value: LuaArgument,
}

impl SdkOperator {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Literal { .. } => "literal",
            Self::Duration { .. } => "duration",
            Self::OneOf { .. } => "one_of",
            Self::Pair { .. } => "pair",
            Self::Tuple { .. } => "tuple",
            Self::CubePopulation { .. } => "cube_population",
            Self::CubeAxis { .. } => "cube_axis",
            Self::CubeLevel { .. } => "cube_level",
            Self::Defined { .. } => "defined",
            Self::Fact { .. } => "fact",
            Self::Witness { .. } => "witness",
            Self::BindingSource { .. } => "binding_source",
            Self::BindingCatalog { .. } => "binding_catalog",
            Self::BindingRead { .. } => "binding_read",
            Self::BindingFrom { .. } => "binding_from",
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TableBinding {
    pub(crate) database: String,
    pub(crate) table: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NamedSource {
    pub(crate) name: String,
    pub(crate) value: PhysicalInput,
}

fn physical_rows<'de, D: serde::Deserializer<'de>>(deserializer: D)
    -> Result<Vec<std::collections::BTreeMap<String, crate::storage::bindings::PhysicalLiteral>>, D::Error>
{
    use std::collections::BTreeMap;
    use crate::storage::bindings::PhysicalLiteral;
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Literal {
        Null,
        Bool(bool),
        Integer(i64),
        Unsigned(u64),
        Number(f64),
        String(String),
    }
    let rows = Vec::<BTreeMap<String, Literal>>::deserialize(deserializer)?;
    Ok(rows.into_iter().map(|row| row.into_iter().map(|(name, literal)| {
        let value = match literal {
            Literal::Null => PhysicalLiteral::Null,
            Literal::Bool(value) => PhysicalLiteral::Bool(value),
            Literal::Integer(value) => PhysicalLiteral::Integer(value),
            Literal::Unsigned(value) => PhysicalLiteral::Unsigned(value),
            Literal::Number(value) => PhysicalLiteral::Number(value),
            Literal::String(value) => PhysicalLiteral::String(value),
        };
        (name, value)
    }).collect()).collect())
}

#[derive(Debug, Deserialize)]
pub(crate) struct BinaryConstruction {
    #[serde(flatten)]
    pub(crate) site: ExpressionSite,
    pub(crate) left: ArithmeticOperand,
    pub(crate) right: ArithmeticOperand,
    pub(crate) operator: crate::formula::Operator,
}

#[derive(Debug, Deserialize)]
pub(crate) struct UnaryConstruction {
    #[serde(flatten)]
    pub(crate) site: ExpressionSite,
    pub(crate) value: DimensionInput,
    pub(crate) operator: crate::formula::Operator,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(crate) enum ArithmeticOperand {
    Reference { reference: DimensionInput },
    Scalar(ScalarSyntax),
    Dimension { dimension: DimensionInput },
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ScalarKind {
    Nil,
    Boolean,
    Number,
    String,
}

impl ScalarKind {
    pub(crate) fn builtin(self) -> &'static str {
        match self { Self::Nil => "Null", Self::Boolean => "Bool", Self::Number => "Number", Self::String => "String" }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ScalarSyntax {
    pub(crate) kind: ScalarKind,
    pub(crate) value: Option<LuaDatum>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) dtype: Option<DimensionInput>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) duration_unit: Option<String>,
}

impl ScalarSyntax {
    pub(crate) fn null() -> Self {
        Self { kind: ScalarKind::Nil, value: None, dtype: None, duration_unit: None }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ProjectDeclaration {
    #[serde(rename = "ref")]
    pub(crate) reference: String,
    #[serde(default)]
    pub(crate) model: bool,
    #[serde(default)]
    pub(crate) builtins: Vec<BuiltinDeclaration>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DimensionDeclaration {
    #[serde(rename = "ref")]
    pub(crate) reference: String,
    pub(crate) name: String,
    pub(crate) namespace: String,
    pub(crate) representation: DimensionInput,
    pub(crate) representation_project: Option<String>,
    pub(crate) parent: Option<DimensionInput>,
    pub(crate) view: Option<DimensionInput>,
    pub(crate) location: DeclarationLocation,
    pub(crate) identity_name: Option<String>,
    #[serde(default = "true_flag")]
    pub(crate) has_identity: bool,
    pub(crate) doc: Option<String>,
}

fn true_flag() -> bool { true }

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BuiltinDeclaration {
    pub(crate) input: DimensionInput,
    pub(crate) name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) definition: Option<DeclarationLocation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) description: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct MetricPublication {
    #[serde(rename = "ref")]
    pub(crate) reference: String,
    pub(crate) namespace: Option<String>,
    pub(crate) access_path: Option<String>,
    pub(crate) name: String,
    pub(crate) domain: DimensionInput,
    pub(crate) doc: Option<String>,
    pub(crate) location: DeclarationLocation,
}

#[derive(Debug, Deserialize)]
pub(crate) struct FieldPublication {
    #[serde(flatten)]
    pub(crate) declaration: MetricPublication,
    pub(crate) returns: DimensionInput,
    pub(crate) returns_project: Option<String>,
    #[serde(default)]
    pub(crate) nullable: bool,
    #[serde(default)]
    pub(crate) identity: bool,
    #[serde(default)]
    pub(crate) inverse_alias: bool,
    #[serde(default)]
    pub(crate) unique: bool,
    #[serde(default)]
    pub(crate) unused: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct FormulaPublication {
    #[serde(flatten)]
    pub(crate) declaration: MetricPublication,
    pub(crate) formula: BodyReference,
    pub(crate) returns: Option<DimensionInput>,
    #[serde(default)]
    pub(crate) unique: bool,
    #[serde(default)]
    pub(crate) cube_measure: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BodyReference {
    pub(crate) reference: DimensionInput,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NamespaceDeclaration {
    #[serde(rename = "ref")]
    pub(crate) reference: String,
    pub(crate) name: String,
    pub(crate) location: DeclarationLocation,
    #[serde(default)]
    pub(crate) borrowed: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ExportDeclaration {
    #[serde(rename = "ref")]
    pub(crate) reference: String,
    pub(crate) namespace: String,
    pub(crate) name: Option<String>,
    pub(crate) source: Option<CellNameKey>,
    pub(crate) value: Option<DimensionInput>,
    pub(crate) callable: Option<CallableDeclaration>,
    pub(crate) doc: Option<String>,
    pub(crate) location: DeclarationLocation,
    #[serde(default)]
    pub(crate) invalid: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CallableDeclaration {
    pub(crate) key: CallableKey,
    pub(crate) code: Option<CallableCode>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModulePath {
    pub(crate) name: String,
    pub(crate) path: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleWorkRequest {
    pub(crate) modules: Option<Vec<ModulePath>>,
    #[serde(default)]
    pub(crate) roots: Vec<ModulePath>,
    #[serde(default)]
    pub(crate) exclude: std::collections::BTreeSet<String>,
    #[serde(default)]
    pub(crate) finalize: bool,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ModuleWork {
    pub name: String,
    pub path: String,
    pub inputs: Vec<String>,
}

#[derive(Debug, Default, Serialize)]
pub struct ModuleInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) output: Option<ModuleOutput>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) policy: Option<typeql_protocol::lua::ModulePolicy>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleSave {
    pub(crate) name: String,
    pub(crate) path: String,
    pub(crate) output: ModuleInput,
    pub(crate) callables: std::collections::BTreeMap<String, CallableCode>,
    pub(crate) requires: Vec<String>,
    pub(crate) conservative: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
pub enum OutputKey {
    Return(usize),
    String(String),
    Number(String),
}

/// Lua data and symbolic leaves of an executed exported function.
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", content = "value")]
pub enum CallOutput {
    Literal(Option<LuaScalar>),
    Symbolic { input: DimensionInput, shape: LogicalShape, view: Option<NamespaceView> },
    Fact { dtype: DimensionInput, literal: LuaDatum, unit: bool, #[serde(default)] annotated: bool },
    Namespace(NamespaceView),
    Container { id: u64, entries: Vec<(OutputKey, CallOutput)> },
    Alias(u64),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallFinish {
    pub(crate) key: String,
    pub(crate) results: Vec<CallOutput>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", content = "value")]
pub enum CallArgument {
    Literal(Option<LuaScalar>),
    Object { input: DimensionInput, view: Option<NamespaceView> },
    Namespace(NamespaceView),
    List(Vec<CallArgument>),
    Map(std::collections::BTreeMap<String, CallArgument>),
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallStart {
    pub(crate) code: CallableKey,
    pub(crate) arguments: Vec<CallArgument>,
    pub(crate) reason: Option<String>,
}

#[derive(Clone, Serialize)]
#[serde(untagged)]
pub enum ArgumentKey {
    Index(usize),
    Field(String),
}

#[derive(Serialize)]
pub struct ArgumentHandle {
    pub(crate) path: Vec<ArgumentKey>,
    pub(crate) input: CellInput,
    pub(crate) view: Option<NamespaceView>,
}

#[derive(Serialize)]
#[serde(tag = "kind", content = "value")]
pub enum ProjectedCallOutput {
    Literal(Option<LuaScalar>),
    Fact { dtype: CellInput, literal: LuaDatum, unit: bool, annotated: bool },
    Namespace(NamespaceView),
    Symbolic { input: CellInput, shape: LogicalShape, view: Option<NamespaceView> },
    Argument(Vec<ArgumentKey>),
    Container { path: Vec<OutputKey>, entries: Vec<(OutputKey, ProjectedCallOutput)> },
    Alias(Vec<OutputKey>),
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum CallMemo {
    Bypass { bypass: bool, reason: String },
    Miss { key: String, hit: bool },
    Hit {
        key: String,
        hit: bool,
        outputs: Vec<ProjectedCallOutput>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum LogicalShape {
    Dimension,
    Metric,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub enum PhysicalInput {
    Key { #[serde(rename = "$typeql_binding")] key: String },
    Address(String),
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct DisplayScope {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) namespace: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) views: Option<Vec<ViewOptions>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) source: Option<PhysicalInput>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CallableKey {
    pub(crate) module: String,
    pub(crate) selector: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum LuaDatum {
    Scalar(LuaScalar),
    List(Vec<LuaDatum>),
    Record(std::collections::BTreeMap<String, LuaDatum>),
    Null,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct CallableDescription {
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(default)]
    parameters: std::collections::BTreeMap<String, CallableParameter>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct CallableParameter {
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(default, deserialize_with = "present_lua_default", skip_serializing_if = "Option::is_none")]
    default: Option<LuaDatum>,
    #[serde(default)]
    optional: bool,
}

fn present_lua_default<'de, D: serde::Deserializer<'de>>(de: D)
    -> Result<Option<LuaDatum>, D::Error>
{
    LuaDatum::deserialize(de).map(Some)
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CallableCode {
    pub(crate) path: String,
    pub(crate) line: u64,
    pub(crate) last: u64,
    pub(crate) parameters: Vec<String>,
    pub(crate) vararg: bool,
    #[serde(default)]
    pub(crate) fallbacks: std::collections::BTreeMap<String, bool>,
    pub(crate) documentation: Option<CallableDescription>,
    #[serde(default)]
    pub(crate) opaque: bool,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", content = "value")]
pub enum ModuleInput {
    Scalar(LuaScalar),
    Symbolic { input: DimensionInput, shape: LogicalShape, view: Option<NamespaceView> },
    Namespace(NamespaceView),
    Physical(PhysicalInput),
    Callable(CallableKey),
    Fact { dtype: DimensionInput, literal: LuaDatum, unit: bool, #[serde(default)] annotated: bool },
    Container { id: u64, entries: Vec<(OutputKey, ModuleInput)> },
    Alias(u64),
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(tag = "kind", content = "value")]
pub enum ModuleOutput {
    Scalar(LuaScalar),
    Symbolic { input: CellInput, shape: LogicalShape, view: Option<NamespaceView> },
    Namespace(NamespaceView),
    Physical(String),
    Callable(CallableKey),
    Fact { dtype: CellInput, literal: LuaDatum, unit: bool, #[serde(default)] annotated: bool },
    Container { id: u64, entries: Vec<(OutputKey, ModuleOutput)> },
    Alias(u64),
}

#[cfg(test)]
mod declaration_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn consumed_declaration_packets_reject_unknown_fields() {
        let packet = json!({
            "records": [{
                "kind": "sdk", "ref": "@typeql:pair", "project": "@typeql:project",
                "location": {"path": "example.lua", "line": 1}, "name": "pair",
                "values": [{"value": {"kind": "number", "value": 0}}],
            }]
        });
        assert!(serde_json::from_value::<DeclarationBatch>(packet.clone()).is_ok());
        let mut extra = packet.clone();
        extra["records"][0]["label"] = json!("stale Lua facade label");
        assert!(serde_json::from_value::<DeclarationBatch>(extra).is_err());

        let mut extra = packet;
        extra["records"][0]["values"][0]["value"]["other"] = json!(true);
        assert!(serde_json::from_value::<DeclarationBatch>(extra).is_err());
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CodeFileMode {
    Bytes,
    Source,
}

#[derive(Default)]
pub enum EnvironmentObservation {
    #[default]
    Current,
    /// An explicitly observed digest, including an explicitly unset variable.
    Digest(Option<String>),
}

impl<'de> Deserialize<'de> for EnvironmentObservation {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Option::<String>::deserialize(deserializer).map(Self::Digest)
    }
}

#[derive(Serialize)]
pub struct SyntaxState {
    pub source: Option<String>,
    pub errors: Vec<typeql_protocol::lua::SyntaxError>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleFailure {
    pub path: String,
    pub name: Option<String>,
    pub message: Option<String>,
    pub(crate) code: Option<crate::storage::DiagnosticCode>,
    pub dependency: Option<String>,
}

/// Operations on the Lua executor wire. The app consumes these at ingress
/// and calls the typed engine methods.
#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum LuaRequest {
    Allocate {},
    Diagnostics { enabled: Option<bool> },
    Storage(StorageRequest),
    ModuleGraph(GraphRequest),
}

#[derive(Deserialize)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
pub enum StorageRequest {
    Begin { script_path: Option<String> },
    Commit {},
    Abort {},
    Flush {},
    Stats {},
    File { path: String, loaded_source: Option<String> },
    FileBytes { path: String },
    LuaCodeFile { path: String },
    Environment { name: String, #[serde(default)] hash: EnvironmentObservation },
    RuntimeSource { path: String, source: String },
    SyntaxState { path: String },
    InputVersions {},
    ModuleRequire { name: String },
    ModuleGet { name: String, path: String },
    ModuleSave(ModuleSave),
    ModuleWork(ModuleWorkRequest),
    ModuleCallable { key: CallableKey },
    NamespaceCallable { namespace: String, name: String },
    ExportedCallStart(CallStart),
    ExportedCallCancel { key: String },
    ExportedCallFinish(CallFinish),
}

#[derive(Deserialize)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
pub enum GraphRequest {
    Append(DeclarationBatch),
    NamesBegin {},
    NamesFinish {},
    ModuleFailure(ModuleFailure),
    Diagnostics { path: Option<String>, #[serde(default)] all: bool },
    Validate {},
    Check { references: Vec<String> },
}
