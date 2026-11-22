//! Symbolic messages shared with the Lua executor. The app owns wire encoding.
use crate::datum::Datum;
use crate::storage::cell_operation::TableKey;
use serde::{Deserialize, Serialize};

pub use crate::scope::{Import as NamespaceView, View as ViewOptions};
pub use crate::storage::{CellId, CellInput, CellNameKey};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged, deny_unknown_fields)]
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
    Bound {
        #[serde(rename = "$typeql_bound")]
        bound: SetBound,
    },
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
pub enum SetBound {
    Empty,
    Any,
}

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

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DeclarationLocation {
    pub path: String,
    pub line: u64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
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
    pub(crate) records: Vec<NameFact>,
    #[serde(default)]
    pub(crate) builtins: Vec<BuiltinDeclaration>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum NameFact {
    Dimension(DimensionDeclaration),
    Binary(BinaryConstruction),
    Unary(UnaryConstruction),
    Member(MemberConstruction),
    Call(CallConstruction),
    Sdk(SdkConstruction),
    FileScope {
        path: String,
        scope: ExecutedScope,
    },
    DefaultNamespace {
        path: String,
        namespace: String,
        location: DeclarationLocation,
    },
    NamespaceInclude {
        namespace: String,
        view: NamespaceView,
        location: DeclarationLocation,
    },
    Export(ExportDeclaration),
    Namespace(NamespaceDeclaration),
    Field(FieldPublication),
    Formula(FormulaPublication),
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct ExpressionSite {
    #[serde(rename = "ref")]
    pub(crate) reference: String,
    pub(crate) location: Option<DeclarationLocation>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MemberConstruction {
    #[serde(flatten)]
    pub(crate) site: ExpressionSite,
    pub(crate) receiver: DimensionInput,
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) scope: DisplayScope,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CallConstruction {
    #[serde(flatten)]
    pub(crate) site: ExpressionSite,
    pub(crate) callee: DimensionInput,
    pub(crate) arguments: Vec<LuaArgument>,
    pub(crate) method: Option<String>,
    pub(crate) access_path: Option<String>,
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

fn argument_entries<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<std::collections::BTreeMap<TableKey, LuaArgument>, D::Error> {
    use std::collections::BTreeMap;
    let entries = BTreeMap::<String, LuaArgument>::deserialize(deserializer)?;
    Ok(entries
        .into_iter()
        .map(|(key, value)| {
            let key = if let Some(name) = key.strip_prefix("s:") {
                TableKey::Name(name.into())
            } else if let Some(index) = key.strip_prefix("n:").and_then(|index| index.parse().ok())
            {
                TableKey::Index(index)
            } else {
                TableKey::Other(key)
            };
            (key, value)
        })
        .collect())
}

impl LuaArgument {
    pub(crate) fn reference(&self) -> Option<&DimensionInput> {
        match self {
            Self::Reference(value) => Some(&value.reference),
            _ => None,
        }
    }
    pub(crate) fn dimension(&self) -> Option<&DimensionInput> {
        match self {
            Self::Reference(value) => value.dimension.as_ref(),
            Self::Dimension(value) => Some(&value.dimension),
            _ => None,
        }
    }
    pub(crate) fn entries(&self) -> Option<&std::collections::BTreeMap<TableKey, LuaArgument>> {
        match self {
            Self::Compound(CompoundArgument::Table { entries }) => Some(entries),
            _ => None,
        }
    }
    pub(crate) fn scalar(&self) -> Option<&ScalarSyntax> {
        match self {
            Self::Scalar(value) => Some(value),
            _ => None,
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
    Literal {
        value: ScalarSyntax,
    },
    Duration {
        value: ScalarSyntax,
    },
    OneOf {
        alternatives: Vec<DimensionInput>,
    },
    Pair {
        values: Vec<ProductComponent>,
        #[serde(default)]
        named: bool,
    },
    Tuple {
        values: Vec<ProductComponent>,
        #[serde(default)]
        named: bool,
    },
    CubePopulation {
        by: LuaArgument,
        namespace: String,
    },
    Defined {
        value: DimensionInput,
    },
    Image {
        value: DimensionInput,
        names: Option<LuaArgument>,
        argument_count: usize,
    },
    UnpublishedDimension,
    NamedProduct {
        value: DimensionInput,
    },
    WithFieldsIn {
        namespace: Option<String>,
        fields: Option<String>,
    },
    PrepareField {
        domain: DimensionInput,
        #[serde(rename = "name_field")]
        name: Option<String>,
        value: DimensionInput,
        qualified: bool,
        construction: Option<DeclarationLocation>,
    },
    Witness {
        value: DimensionInput,
    },
    BindingSource {
        domain: DimensionInput,
        storage: TableBinding,
    },
    BindingCatalog {
        domain: DimensionInput,
        #[serde(deserialize_with = "physical_rows")]
        rows: Vec<std::collections::BTreeMap<String, Datum>>,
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
            Self::Defined { .. } => "defined",
            Self::Image { .. } => "image",
            Self::UnpublishedDimension => "unpublished_dimension",
            Self::NamedProduct { .. } => "named_product",
            Self::WithFieldsIn { .. } => "with_fields_in",
            Self::PrepareField { .. } => "prepare_field",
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

fn physical_rows<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<std::collections::BTreeMap<String, Datum>>, D::Error> {
    let rows = Vec::<std::collections::BTreeMap<String, Datum>>::deserialize(deserializer)?;
    if rows
        .iter()
        .flat_map(|row| row.values())
        .any(|value| matches!(value, Datum::List(_) | Datum::Record(_)))
    {
        return Err(serde::de::Error::custom(
            "physical source rows require scalar values",
        ));
    }
    Ok(rows)
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BinaryConstruction {
    #[serde(flatten)]
    pub(crate) site: ExpressionSite,
    pub(crate) left: ArithmeticOperand,
    pub(crate) right: ArithmeticOperand,
    pub(crate) operator: crate::formula::Operator,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UnaryConstruction {
    #[serde(flatten)]
    pub(crate) site: ExpressionSite,
    pub(crate) value: DimensionInput,
    pub(crate) operator: crate::formula::Operator,
}

#[derive(Debug, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub(crate) enum ArithmeticOperand {
    Reference {
        reference: DimensionInput,
    },
    Scalar(ScalarSyntax),
    Dimension {
        #[serde(rename = "dimension")]
        _dimension: DimensionInput,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ScalarSyntax {
    pub(crate) value: LuaDatum,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) dtype: Option<DimensionInput>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) duration_unit: Option<String>,
}

impl ScalarSyntax {
    pub(crate) fn datum(&self) -> Datum {
        if let LuaDatum::Record(fields) = &self.value {
            if fields.len() == 1 && fields.get("nonfinite") == Some(&LuaDatum::Boolean(true)) {
                return Datum::Number(f64::NAN);
            }
        }
        self.value.clone().into()
    }

    pub(crate) fn null() -> Self {
        Self {
            value: LuaDatum::Null,
            dtype: None,
            duration_unit: None,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DimensionDeclaration {
    #[serde(rename = "ref")]
    pub(crate) reference: String,
    pub(crate) name: String,
    pub(crate) namespace: String,
    pub(crate) arguments: usize,
    pub(crate) parent: Option<DimensionInput>,
    pub(crate) parent_location: Option<DeclarationLocation>,
    pub(crate) location: DeclarationLocation,
}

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
#[serde(deny_unknown_fields)]
pub(crate) struct FieldPublication {
    #[serde(flatten)]
    pub(crate) declaration: MetricPublication,
    pub(crate) returns: DimensionInput,
    pub(crate) domain_location: Option<DeclarationLocation>,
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
#[serde(deny_unknown_fields)]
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
    pub(crate) construction: Option<DeclarationLocation>,
    pub(crate) base_reference: Option<String>,
    #[serde(default)]
    pub(crate) local_fields: bool,
    #[serde(default)]
    pub(crate) qualified_local: bool,
    #[serde(default)]
    pub(crate) invalid: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CallableDeclaration {
    pub(crate) key: CallableKey,
    pub(crate) code: Option<CallableCode>,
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

/// Lua values exchanged by module loading and exported callable memoization.
/// Each consumer supplies its symbolic and physical reference types.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(tag = "kind", content = "value", deny_unknown_fields)]
pub enum LuaValue<Input, Physical = PhysicalInput> {
    Literal(Datum),
    Symbolic {
        input: Input,
        shape: LogicalShape,
        view: Option<NamespaceView>,
        #[serde(default, skip_serializing_if = "is_false")]
        local_fields: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        construction: Option<DeclarationLocation>,
    },
    Fact {
        dtype: Input,
        literal: Datum,
        unit: bool,
        #[serde(default)]
        annotated: bool,
    },
    Namespace(NamespaceView),
    Callable(CallableKey),
    Physical(Physical),
    List(Vec<LuaValue<Input, Physical>>),
    Map(std::collections::BTreeMap<String, LuaValue<Input, Physical>>),
    Container {
        path: Vec<OutputKey>,
        entries: Vec<(OutputKey, LuaValue<Input, Physical>)>,
    },
    Alias(Vec<OutputKey>),
    Argument(Vec<ArgumentKey>),
}

fn is_false(value: &bool) -> bool {
    !value
}

pub type ModuleInput = LuaValue<DimensionInput>;
pub type ModuleOutput = LuaValue<CellInput, String>;
pub type MemoValue<Input> = LuaValue<Input>;

#[derive(Default)]
pub(crate) struct OutputTables(std::collections::BTreeSet<Vec<OutputKey>>);

impl OutputTables {
    pub(crate) fn capture<Input, Physical, Saved, Binding>(
        &mut self,
        value: LuaValue<Input, Physical>,
        path: &mut Vec<OutputKey>,
        logical: &mut impl FnMut(
            Input,
            &[OutputKey],
            Option<DeclarationLocation>,
        ) -> Result<Saved, crate::CoreError>,
        physical: &mut impl FnMut(Physical) -> Result<Binding, crate::CoreError>,
        module: bool,
    ) -> Result<LuaValue<Saved, Binding>, crate::CoreError> {
        use LuaValue::*;
        Ok(match value {
            Literal(
                value @ (Datum::Boolean(_)
                | Datum::Integer(_)
                | Datum::Unsigned(_)
                | Datum::Number(_)
                | Datum::String(_)),
            ) => Literal(value),
            Literal(Datum::Null) if !module => Literal(Datum::Null),
            Symbolic {
                input,
                shape,
                view,
                local_fields,
                construction,
            } => Symbolic {
                input: logical(input, path, construction)?,
                shape,
                view,
                local_fields,
                construction: None,
            },
            Fact {
                dtype,
                literal,
                unit,
                annotated,
            } => Fact {
                dtype: logical(dtype, path, None)?,
                literal,
                unit,
                annotated,
            },
            Namespace(view) => Namespace(view),
            Callable(key) if module => Callable(key),
            Physical(input) if module => Physical(physical(input)?),
            Container {
                path: address,
                entries,
            } => {
                if *path != address || !self.0.insert(address.clone()) {
                    return Err("invalid Lua return table address".into());
                }
                let entries = entries
                    .into_iter()
                    .map(|(key, value)| {
                        path.push(key.clone());
                        let value = self.capture(value, path, logical, physical, module);
                        path.pop();
                        Ok((key, value?))
                    })
                    .collect::<Result<Vec<_>, crate::CoreError>>()?;
                Container {
                    path: address,
                    entries,
                }
            }
            Alias(address) if self.0.contains(&address) => Alias(address),
            Alias(_) => return Err("missing Lua return table alias".into()),
            _ => return Err("invalid Lua return value".into()),
        })
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallFinish {
    pub(crate) key: String,
    pub(crate) results: Vec<MemoValue<DimensionInput>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallStart {
    pub(crate) code: CallableKey,
    pub(crate) arguments: Vec<MemoValue<DimensionInput>>,
    pub(crate) reason: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum ArgumentKey {
    Index(usize),
    Field(String),
}

pub(crate) struct ArgumentHandle {
    pub(crate) path: Vec<ArgumentKey>,
    pub(crate) input: CellInput,
    pub(crate) view: Option<NamespaceView>,
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum CallMemo {
    Bypass {
        bypass: bool,
        reason: String,
    },
    Miss {
        key: String,
        hit: bool,
    },
    Hit {
        key: String,
        hit: bool,
        outputs: Vec<MemoValue<CellInput>>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum LogicalShape {
    Dimension,
    Metric,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum PhysicalInput {
    Key {
        #[serde(rename = "$typeql_binding")]
        key: String,
    },
    Address(String),
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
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
    Boolean(bool),
    Integer(i64),
    Unsigned(u64),
    Number(f64),
    String(String),
    List(Vec<LuaDatum>),
    Record(std::collections::BTreeMap<String, LuaDatum>),
    Null,
}

#[cfg(test)]
impl From<serde_json::Value> for Datum {
    fn from(value: serde_json::Value) -> Self {
        use serde_json::Value;
        match value {
            Value::Null => Self::Null,
            Value::Bool(value) => Self::Boolean(value),
            Value::Number(value) => {
                if let Some(value) = value.as_i64() {
                    Self::Integer(value)
                } else if let Some(value) = value.as_u64() {
                    Self::Unsigned(value)
                } else {
                    Self::Number(value.as_f64().expect("JSON number"))
                }
            }
            Value::String(value) => Self::String(value),
            Value::Array(values) => Self::List(values.into_iter().map(Into::into).collect()),
            Value::Object(values) => Self::Record(
                values
                    .into_iter()
                    .map(|(key, value)| (key, value.into()))
                    .collect(),
            ),
        }
    }
}
impl From<crate::lua_boundary::LuaDatum> for Datum {
    fn from(value: crate::lua_boundary::LuaDatum) -> Self {
        use crate::lua_boundary::LuaDatum;
        match value {
            LuaDatum::Null => Self::Null,
            LuaDatum::Boolean(value) => Self::Boolean(value),
            LuaDatum::Integer(value) => Self::Integer(value),
            LuaDatum::Unsigned(value) => Self::Unsigned(value),
            LuaDatum::Number(value) => Self::Number(value),
            LuaDatum::String(value) => Self::String(value),
            LuaDatum::List(values) => Self::List(values.into_iter().map(Into::into).collect()),
            LuaDatum::Record(values) => Self::Record(
                values
                    .into_iter()
                    .map(|(key, value)| (key, value.into()))
                    .collect(),
            ),
        }
    }
}
#[cfg(test)]
impl From<Datum> for serde_json::Value {
    fn from(value: Datum) -> Self {
        match value {
            Datum::Null => Self::Null,
            Datum::Boolean(value) => value.into(),
            Datum::Integer(value) => value.into(),
            Datum::Unsigned(value) => value.into(),
            Datum::Number(value) => value.into(),
            Datum::String(value) => value.into(),
            Datum::List(values) => Self::Array(values.into_iter().map(Into::into).collect()),
            Datum::Record(values) => Self::Object(
                values
                    .into_iter()
                    .map(|(key, value)| (key, value.into()))
                    .collect(),
            ),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CallableDescription {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub parameters: std::collections::BTreeMap<String, CallableParameter>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CallableParameter {
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(
        default,
        deserialize_with = "present_lua_default",
        skip_serializing_if = "Option::is_none"
    )]
    pub default: Option<LuaDatum>,
    #[serde(default)]
    pub optional: bool,
}

fn present_lua_default<'de, D: serde::Deserializer<'de>>(
    de: D,
) -> Result<Option<LuaDatum>, D::Error> {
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

#[cfg(test)]
mod declaration_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn consumed_declaration_packets_reject_unknown_fields() {
        let packet = json!({
            "records": [{
                "kind": "sdk", "ref": "@typeql:pair",
                "location": {"path": "example.lua", "line": 1}, "name": "pair",
                "values": [{"value": {"value": 0}}],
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

#[derive(Clone, Debug, Serialize)]
pub struct NamespaceCallable {
    pub namespace: String,
    pub name: String,
    pub owner: String,
    pub key: CallableKey,
    pub code: CallableCode,
}

/// Operations on the Lua executor wire. The app consumes these at ingress
/// and calls the typed engine methods.
#[derive(Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum LuaRequest {
    Storage(StorageRequest),
    ModuleGraph(GraphRequest),
}

#[derive(Deserialize)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
pub enum StorageRequest {
    Begin {
        script_path: Option<String>,
    },
    Commit {},
    Abort {},
    Stats {},
    File {
        path: String,
        loaded_source: Option<String>,
    },
    FileBytes {
        path: String,
    },
    LuaCodeFile {
        path: String,
    },
    Environment {
        name: String,
        #[serde(default)]
        hash: EnvironmentObservation,
    },
    RuntimeSource {
        path: String,
        source: String,
    },
    InputVersions {},
    ModuleRequire {
        name: String,
    },
    ModuleGet {
        name: String,
        path: String,
    },
    ModuleSave(ModuleSave),
    ModuleCallable {
        key: CallableKey,
    },
    NamespaceCallableUsed {
        key: CallableKey,
    },
    ExportedCallStart(CallStart),
    ExportedCallCancel {
        key: String,
    },
    ExportedCallFinish(CallFinish),
}

#[derive(Deserialize)]
#[serde(tag = "method", rename_all = "snake_case", deny_unknown_fields)]
pub enum GraphRequest {
    Append(DeclarationBatch),
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum LuaResponse {
    Acknowledged(bool),
    InputVersions(std::collections::BTreeMap<String, Option<String>>),
    ModuleInfo(ModuleInfo),
    ModuleOutput(ModuleOutput),
    Callable(Option<CallableCode>),
    CallMemo(CallMemo),
    Stats(crate::StorageStats),
}

impl crate::Engine {
    pub fn execute(&self, request: LuaRequest) -> Result<LuaResponse, crate::CoreError> {
        let acknowledge = |()| LuaResponse::Acknowledged(true);
        match request {
            LuaRequest::Storage(request) => match request {
                StorageRequest::File {
                    path,
                    loaded_source,
                } => self
                    .observe_file(&path, loaded_source.as_deref())
                    .map(acknowledge),
                StorageRequest::FileBytes { path } => self
                    .observe_code_file(&path, CodeFileMode::Bytes)
                    .map(acknowledge),
                StorageRequest::LuaCodeFile { path } => self
                    .observe_code_file(&path, CodeFileMode::Source)
                    .map(acknowledge),
                StorageRequest::Environment { name, hash } => {
                    self.observe_environment(&name, hash).map(acknowledge)
                }
                StorageRequest::RuntimeSource { path, source } => {
                    self.runtime_source(path, source).map(acknowledge)
                }
                StorageRequest::InputVersions {} => {
                    self.input_versions().map(LuaResponse::InputVersions)
                }
                StorageRequest::ModuleRequire { name } => {
                    self.observe_require(&name).map(acknowledge)
                }
                StorageRequest::ModuleGet { name, path } => {
                    self.module_get(&name, &path).map(LuaResponse::ModuleInfo)
                }
                StorageRequest::ModuleSave(request) => self
                    .save_module_return(request)
                    .map(LuaResponse::ModuleOutput),
                StorageRequest::ModuleCallable { key } => {
                    self.module_callable(&key).map(LuaResponse::Callable)
                }
                StorageRequest::NamespaceCallableUsed { key } => {
                    self.observe_namespace_callable(&key).map(acknowledge)
                }
                StorageRequest::ExportedCallCancel { key } => {
                    self.cancel_exported_call(&key).map(acknowledge)
                }
                StorageRequest::ExportedCallFinish(request) => {
                    self.finish_exported_call(request).map(acknowledge)
                }
                StorageRequest::Stats {} => self.storage_stats().map(LuaResponse::Stats),
                StorageRequest::ExportedCallStart(request) => {
                    self.start_exported_call(request).map(LuaResponse::CallMemo)
                }
                StorageRequest::Begin { .. }
                | StorageRequest::Commit {}
                | StorageRequest::Abort {} => {
                    Err("Lua transaction requests require the engine owner".into())
                }
            },
            LuaRequest::ModuleGraph(request) => match request {
                GraphRequest::Append(batch) => self.name_facts(batch, false).map(acknowledge),
            },
        }
    }
}
