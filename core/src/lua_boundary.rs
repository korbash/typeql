//! Symbolic messages shared with the Lua executor. The app owns wire encoding.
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
    Address(String),
    Handle(u64),
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SetSyntax {
    #[serde(rename = "$typeql_set")]
    pub(crate) operator: SetOperator,
    pub(crate) left: DimensionInput,
    pub(crate) right: Option<DimensionInput>,
    pub(crate) null: Option<String>,
    #[serde(default)]
    pub(crate) fields: Vec<SetField>,
    #[serde(default)]
    pub(crate) nodes: Vec<crate::sets::Node>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct SetField {
    pub name: String,
    #[serde(rename = "type")]
    pub dimension: DimensionInput,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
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

#[derive(Deserialize)]
pub struct TypeNodeRequest {
    #[serde(flatten)]
    pub(crate) declaration: TypeNodeDeclaration,
}

#[derive(Deserialize)]
#[serde(tag = "kind", content = "parts", rename_all = "kebab-case")]
pub(crate) enum TypeNodeDeclaration {
    NominalDimension {
        name: String,
        module: Option<String>,
        primitive: Option<String>,
        builtin: Option<crate::semantic_plan::identity::BuiltinKind>,
    },
    Refinement {
        name: String,
        module: Option<String>,
        parent: String,
        predicate: Option<String>,
        temporal: Option<String>,
        unit: Option<String>,
        step: Option<f64>,
    },
}

impl TypeNodeDeclaration {
    pub(crate) fn source(&mut self) -> &mut Option<String> {
        match self {
            Self::NominalDimension { module, .. } | Self::Refinement { module, .. } => module,
        }
    }
}

/// Shape declared by an object publication, without evaluating a formula.
#[derive(Debug, Serialize)]
#[serde(tag = "kind", content = "value")]
pub enum NamespaceObject {
    Missing,
    Dimension(CellNameKey),
    Callable(CallableKey),
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct DeclarationLocation {
    pub(crate) path: String,
    pub(crate) line: u64,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ImportFact {
    #[serde(flatten)]
    pub(crate) view: NamespaceView,
    pub(crate) definition: Option<DeclarationLocation>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ExecutedScope {
    pub(crate) imports: Vec<ImportFact>,
}

#[derive(Debug, Deserialize)]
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
    MetricView(MetricViewDeclaration),
    SetSource(SetSourceDeclaration),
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
pub(crate) struct SdkSeed {
    #[serde(default)]
    pub(crate) sets: Vec<crate::sets::Node>,
    #[serde(default)]
    pub(crate) builtins: Vec<BuiltinDeclaration>,
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct ExpressionSite {
    #[serde(rename = "ref")]
    pub(crate) reference: String,
    pub(crate) location: Option<DeclarationLocation>,
    #[serde(default)]
    pub(crate) raw_result: bool,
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
    pub(crate) builtin: Option<String>,
    pub(crate) options: Option<BuiltinOptions>,
    #[serde(default)]
    pub(crate) receiver_argument_normalized: bool,
    #[serde(default)]
    pub(crate) scope: DisplayScope,
}

#[derive(Debug, Deserialize)]
pub(crate) struct BuiltinOptions {
    pub(crate) call: Option<String>,
    pub(crate) returns: Option<DimensionInput>,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(crate) enum LuaArgument {
    Reference(ArgumentReference),
    Dimension(ArgumentDimension),
    Scalar(ScalarSyntax),
    Compound(CompoundArgument),
}

#[derive(Debug, Deserialize)]
pub(crate) struct ArgumentReference {
    pub(crate) reference: DimensionInput,
    pub(crate) dimension: Option<DimensionInput>,
    pub(crate) member_of: Option<DimensionInput>,
    pub(crate) member: Option<DimensionInput>,
    pub(crate) sets: Option<DeclarationSetNodes>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ArgumentDimension {
    pub(crate) dimension: DimensionInput,
    pub(crate) sets: Option<DeclarationSetNodes>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub(crate) enum CompoundArgument {
    Declaration {
        dtype: DimensionInput,
        #[serde(default)]
        unused: bool,
        #[serde(default)]
        unique: bool,
        doc: Option<String>,
        sets: Option<DeclarationSetNodes>,
    },
    Table { entries: std::collections::BTreeMap<String, LuaArgument> },
    Fields { entries: Vec<FieldArgument> },
}

#[derive(Debug, Deserialize)]
pub(crate) struct FieldArgument {
    pub(crate) name: String,
    pub(crate) value: LuaArgument,
    pub(crate) doc: Option<String>,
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
    pub(crate) fn entries(&self) -> Option<&std::collections::BTreeMap<String, LuaArgument>> {
        match self { Self::Compound(CompoundArgument::Table { entries }) => Some(entries), _ => None }
    }
    pub(crate) fn scalar(&self) -> Option<&ScalarSyntax> {
        match self { Self::Scalar(value) => Some(value), _ => None }
    }
    pub(crate) fn inputs(&self, visit: &mut impl FnMut(&DimensionInput)) {
        match self {
            Self::Reference(reference) => {
                for input in [Some(&reference.reference), reference.dimension.as_ref(), reference.member_of.as_ref(), reference.member.as_ref()].into_iter().flatten() { visit(input); }
            }
            Self::Dimension(dimension) => visit(&dimension.dimension),
            Self::Scalar(scalar) => { if let Some(dtype) = &scalar.dtype { visit(dtype); } }
            Self::Compound(CompoundArgument::Declaration { dtype, .. }) => visit(dtype),
            Self::Compound(CompoundArgument::Fields { entries }) => {
                for field in entries { field.value.inputs(visit); }
            }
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
#[serde(tag = "name", rename_all = "snake_case")]
pub(crate) enum SdkOperator {
    Literal { value: ScalarSyntax },
    Duration { value: ScalarSyntax },
    OneOf { alternatives: Vec<DimensionInput> },
    DimensionSum {
        alternatives: Vec<DimensionInput>,
        #[serde(default)]
        columns: Vec<UnionColumn>,
    },
    Enumeration {
        label: Option<String>,
        description: Option<String>,
        entries: Vec<LuaDatum>,
    },
    Pair { values: Vec<ProductComponent>, #[serde(default)] named: bool },
    Tuple { values: Vec<ProductComponent>, #[serde(default)] named: bool },
    CubePopulation { by: LuaArgument },
    CubeAxis { value: DimensionInput, role: String },
    CubeLevel { value: DimensionInput },
    Defined { value: DimensionInput },
    Fact { value: DimensionInput },
    Witness { value: DimensionInput },
    Membership { value: DimensionInput, target: MembershipTarget },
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
pub(crate) struct UnionColumn {
    pub(crate) returns: DimensionInput,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ProductComponent {
    pub(crate) name: Option<String>,
    pub(crate) value: LuaArgument,
}

#[derive(Debug, Deserialize)]
pub(crate) struct MembershipTarget {
    pub(crate) dimension: DimensionInput,
    pub(crate) reference: Option<DimensionInput>,
    pub(crate) sets: Option<DeclarationSetNodes>,
}

impl SdkOperator {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Literal { .. } => "literal",
            Self::Duration { .. } => "duration",
            Self::OneOf { .. } => "one_of",
            Self::DimensionSum { .. } => "dimension_sum",
            Self::Enumeration { .. } => "enumeration",
            Self::Pair { .. } => "pair",
            Self::Tuple { .. } => "tuple",
            Self::CubePopulation { .. } => "cube_population",
            Self::CubeAxis { .. } => "cube_axis",
            Self::CubeLevel { .. } => "cube_level",
            Self::Defined { .. } => "defined",
            Self::Fact { .. } => "fact",
            Self::Witness { .. } => "witness",
            Self::Membership { .. } => "membership",
            Self::BindingSource { .. } => "binding_source",
            Self::BindingCatalog { .. } => "binding_catalog",
            Self::BindingRead { .. } => "binding_read",
            Self::BindingFrom { .. } => "binding_from",
        }
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct TableBinding {
    pub(crate) database: String,
    pub(crate) table: String,
}

#[derive(Debug, Deserialize)]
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
    pub(crate) operator: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct UnaryConstruction {
    #[serde(flatten)]
    pub(crate) site: ExpressionSite,
    pub(crate) value: DimensionInput,
    pub(crate) operator: String,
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
    pub(crate) fn name(self) -> &'static str {
        match self { Self::Nil => "nil", Self::Boolean => "boolean", Self::Number => "number", Self::String => "string" }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct ScalarSyntax {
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
    pub(crate) fn boolean(value: bool) -> Self {
        Self { kind: ScalarKind::Boolean, value: Some(LuaDatum::Scalar(LuaScalar::Boolean(value))), dtype: None, duration_unit: None }
    }
    pub(crate) fn datum(&self) -> serde_json::Value { serde_json::json!(self.value) }
    pub(crate) fn string(&self) -> Option<&str> {
        match &self.value { Some(LuaDatum::Scalar(LuaScalar::String(value))) => Some(value), _ => None }
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct SetSourceDeclaration {
    #[serde(flatten)]
    pub(crate) site: ExpressionSite,
    pub(crate) dtype: DimensionInput,
    pub(crate) name: Option<String>,
    pub(crate) operation: Option<String>,
    pub(crate) identity: Option<String>,
    pub(crate) left: Option<SetSourceOperand>,
    pub(crate) right: Option<SetSourceOperand>,
    pub(crate) scalar_type: Option<DimensionInput>,
    pub(crate) element_type: Option<DimensionInput>,
    #[serde(default)]
    pub(crate) sets: SetSourceMetadata,
}

#[derive(Debug, Deserialize)]
pub(crate) struct SetSourceOperand {
    pub(crate) reference: Option<DimensionInput>,
    pub(crate) dimension: Option<DimensionInput>,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct SetSourceMetadata {
    #[serde(default)]
    pub(crate) nodes: Vec<crate::sets::Node>,
    #[serde(default)]
    pub(crate) names: std::collections::BTreeMap<String, SetSourceLabel>,
    #[serde(default)]
    pub(crate) expression_names: Vec<SetSourceAnnotation>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct SetSourceAnnotation {
    pub(crate) value: DimensionInput,
    pub(crate) metadata: SetSourceLabel,
}

#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct SetSourceLabel {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) name: Option<String>,
    pub(crate) named: bool,
    pub(crate) alias: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) filtered: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) definition: Option<DeclarationLocation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) literal_variants: Option<LuaDatum>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct MetricViewDeclaration {
    #[serde(rename = "ref")]
    pub(crate) reference: String,
    pub(crate) native: u64,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ProjectDeclaration {
    #[serde(rename = "ref")]
    pub(crate) reference: String,
    #[serde(default)]
    pub(crate) model: bool,
    pub(crate) name: Option<String>,
    pub(crate) dialect: Option<String>,
    #[serde(default)]
    pub(crate) sets: Vec<crate::sets::Node>,
    #[serde(default)]
    pub(crate) builtins: Vec<BuiltinDeclaration>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct DimensionDeclaration {
    #[serde(rename = "ref")]
    pub(crate) reference: String,
    pub(crate) name: String,
    pub(crate) namespace: String,
    pub(crate) representation: DimensionInput,
    pub(crate) representation_project: Option<String>,
    pub(crate) parent: Option<DimensionInput>,
    pub(crate) view: Option<DimensionInput>,
    pub(crate) record_type: String,
    pub(crate) null: String,
    pub(crate) location: DeclarationLocation,
    pub(crate) identity_name: Option<String>,
    pub(crate) sets: Option<DeclarationSetNodes>,
    #[serde(default = "true_flag")]
    pub(crate) simple: bool,
    #[serde(default = "true_flag")]
    pub(crate) has_identity: bool,
    #[serde(default)]
    pub(crate) row_fields: bool,
    pub(crate) doc: Option<String>,
}

fn true_flag() -> bool { true }

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct BuiltinDeclaration {
    pub(crate) key: String,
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
    pub(crate) sets: Option<DeclarationSetNodes>,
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
pub(crate) struct DeclarationSetNodes {
    #[serde(default)]
    pub(crate) nodes: Vec<crate::sets::Node>,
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
pub(crate) struct BodyReference {
    pub(crate) reference: DimensionInput,
}

#[derive(Debug, Deserialize)]
pub(crate) struct NamespaceDeclaration {
    #[serde(rename = "ref")]
    pub(crate) reference: String,
    pub(crate) name: String,
    pub(crate) location: DeclarationLocation,
    #[serde(default)]
    pub(crate) borrowed: bool,
}

#[derive(Debug, Deserialize)]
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
pub(crate) struct CallableDeclaration {
    pub(crate) key: CallableKey,
    pub(crate) code: Option<CallableCode>,
}

#[derive(Debug, Deserialize)]
pub struct NamespaceExports {
    pub(crate) value: Option<DimensionInput>,
    pub(crate) callable: Option<CallableKey>,
}

#[derive(Serialize)]
pub struct PublishedExport {
    pub(crate) namespace: String,
    pub(crate) name: String,
    pub(crate) path: String,
    pub(crate) definition: Option<crate::SourceLocation>,
}

#[derive(Debug, Deserialize)]
pub struct ModulePath {
    pub(crate) name: String,
    pub(crate) path: String,
}

#[derive(Debug, Deserialize)]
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
    Fact { dtype: DimensionInput, literal: LuaDatum, unit: bool },
    Namespace(NamespaceView),
    Container { id: u64, entries: Vec<(OutputKey, CallOutput)> },
    Alias(u64),
}

#[derive(Debug, Deserialize)]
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
    Fact { dtype: CellInput, literal: LuaDatum, unit: bool },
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

#[derive(Debug, Deserialize)]
pub struct CompileDimension {
    pub(crate) value: DimensionInput,
    pub(crate) scope: DisplayScope,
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
    Fact { dtype: DimensionInput, literal: LuaDatum, unit: bool },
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
    Fact { dtype: CellInput, literal: LuaDatum, unit: bool },
    Container { id: u64, entries: Vec<(OutputKey, ModuleOutput)> },
    Alias(u64),
}
