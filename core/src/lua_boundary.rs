//! Symbolic messages shared with the Lua executor. The app owns wire encoding.
use crate::datum::Datum;
use crate::storage::cell_operation::TableKey;
use serde::{Deserialize, Serialize};

pub use crate::scope::{Import as NamespaceView, View as ViewOptions};
pub use crate::storage::{CellId, CellInput, CellNameKey};

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum DimensionInput {
    /// A private module root captured by a Lua closure. Public object
    /// aliases also retain their name when returned through a memo.
    Capture {
        #[serde(rename = "$typeql_capture")]
        key: CellNameKey,
        #[serde(skip_serializing_if = "Option::is_none")]
        published: Option<CellNameKey>,
    },
    Name {
        #[serde(rename = "$typeql_name")]
        key: CellNameKey,
    },
    Cell {
        #[serde(rename = "$typeql_cell")]
        cell: CellId,
    },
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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SetOperator {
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
    OtherRead {
        path: String,
        field: usize,
    },
    /// An emitted dot read left without a consuming TypeQL expression.
    UnusedRead {
        input: DimensionInput,
        location: DeclarationLocation,
    },
    Call(CallConstruction),
    Sdk(SdkConstruction),
    FileScope {
        path: String,
        scope: ExecutedScope,
    },
    DefaultNamespace {
        #[serde(rename = "ref")]
        reference: String,
        path: String,
        top_level: bool,
        namespace: Option<String>,
        location: DeclarationLocation,
    },
    NamespaceInclude {
        namespace: String,
        view: NamespaceView,
        location: DeclarationLocation,
    },
    /// A namespace view created by user code. Its options are validated at the
    /// creating call, once, whether or not the view is used.
    NamespaceView {
        view: NamespaceView,
        consumer: String,
        ordinal: u64,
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
    /// Source provenance only. It never enters a cell formula or its inputs.
    pub(crate) field: Option<usize>,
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
    Unsupported,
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

#[derive(Deserialize)]
#[serde(transparent)]
pub struct WitnessSyntax(pub(crate) LuaArgument);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WitnessForm {
    Symbolic,
    Unit,
    Null,
    Invalid,
}

impl WitnessSyntax {
    pub fn form(&self) -> WitnessForm {
        self.0.witness_form()
    }
}

impl LuaArgument {
    pub(crate) fn witness_form(&self) -> WitnessForm {
        match self {
            Self::Reference(_) | Self::Dimension(_) => WitnessForm::Symbolic,
            Self::Scalar(syntax) if !syntax.unit && matches!(syntax.value, LuaDatum::Null) => {
                WitnessForm::Null
            }
            Self::Scalar(syntax) if syntax.datum().scalar_builtin().is_ok() => WitnessForm::Unit,
            _ => WitnessForm::Invalid,
        }
    }

    pub(crate) fn string(&self) -> Option<&str> {
        match &self.scalar()?.value {
            LuaDatum::String(value) => Some(value),
            _ => None,
        }
    }

    pub(crate) fn is_null(&self) -> bool {
        self.scalar()
            .is_some_and(|value| !value.requires_cell() && matches!(value.value, LuaDatum::Null))
    }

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
        value: LuaArgument,
    },
    Value {
        dimension: LuaArgument,
        value: LuaArgument,
    },
    Duration {
        unit: String,
        value: LuaArgument,
    },
    Family {
        options: LuaArgument,
        argument_count: usize,
    },
    HistoryFamily {
        namespace: Option<String>,
        object: Option<String>,
        options: LuaArgument,
        argument_count: usize,
    },
    HistoryBranch {
        family: DimensionInput,
        label: LuaArgument,
        argument_count: usize,
    },
    Known {
        receiver: DimensionInput,
        argument_count: usize,
    },
    Current {
        receiver: DimensionInput,
        argument_count: usize,
    },
    OneOf {
        alternatives: LuaArgument,
    },
    Tuple {
        values: Vec<LuaArgument>,
    },
    PositionalProduct {
        groups: Vec<Vec<crate::semantic_plan::product::ProductOperand<LuaArgument>>>,
    },
    Position {
        receiver: DimensionInput,
        index: i64,
    },
    Image {
        value: DimensionInput,
        names: Option<LuaArgument>,
        argument_count: usize,
    },
    SetOperation {
        operator: SetOperator,
        left: LuaArgument,
        right: LuaArgument,
    },
    TextParse {
        target: LuaArgument,
        argument_count: usize,
    },
    Length {
        symbol_kind: SymbolKind,
    },
    UnsupportedOperator {
        operator: String,
    },
    UnpublishedDimension,
    /// An unpublished constructor still checks its parent or its key type.
    LocalDimension {
        arguments: usize,
        parent: Option<DimensionInput>,
        options: Option<LuaArgument>,
    },
    NamedProduct {
        fields: LuaArgument,
    },
    WithFieldsIn {
        namespace: Option<String>,
        fields: Option<String>,
    },
    UnknownApi {
        member: String,
    },
    Invalid {
        message: String,
    },
    Witness {
        value: LuaArgument,
    },
    /// `row.COL` of a table (`t:row`): the value of physical column `column`
    /// of the current row of a table storing `domain`, of the declared type.
    RowColumn {
        domain: DimensionInput,
        column: String,
        /// Absent for a column `t:row` does not declare.
        #[serde(default)]
        dimension: Option<LuaArgument>,
        /// The table is optional: an absent row reads as NULL columns.
        #[serde(default)]
        optional: bool,
    },
    /// An independent storage check in the receiver's view.
    RequireStorage {
        target: DimensionInput,
        target_scope: DisplayScope,
        options: LuaArgument,
    },
}

impl SdkOperator {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Literal { .. } => "literal",
            Self::Value { .. } => "value",
            Self::Duration { .. } => "duration",
            Self::Family { .. } => "family",
            Self::HistoryFamily { .. } => "history",
            Self::HistoryBranch { .. } => "history branch",
            Self::Known { .. } => "known",
            Self::Current { .. } => "current",
            Self::OneOf { .. } => "one_of",
            Self::Tuple { .. } => "tuple",
            Self::PositionalProduct { .. } => "product",
            Self::Position { .. } => "tuple position",
            Self::Image { .. } => "image",
            Self::SetOperation { .. } => "set operation",
            Self::TextParse { .. } => "String",
            Self::Length { .. } => "Lua length",
            Self::UnsupportedOperator { .. } => "Lua operator",
            Self::UnpublishedDimension => "unpublished_dimension",
            Self::LocalDimension { .. } => "local_dimension",
            Self::NamedProduct { .. } => "named_product",
            Self::WithFieldsIn { .. } => "with_fields_in",
            Self::UnknownApi { .. } => "TypeQL API",
            Self::Invalid { .. } => "declaration",
            Self::Witness { .. } => "witness",
            Self::RowColumn { .. } => "row",
            Self::RequireStorage { .. } => "require_storage",
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum SymbolKind {
    Dimension,
    Fact,
    Metric,
    Namespace,
    Table,
}

impl SymbolKind {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Dimension => "dimension",
            Self::Fact => "fact",
            Self::Metric => "metric",
            Self::Namespace => "namespace",
            Self::Table => "table",
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TableBinding {
    #[serde(default)]
    pub(crate) json: std::collections::BTreeMap<String, crate::model::DocumentFormat>,
    pub(crate) database: String,
    pub(crate) table: String,
    /// The trusted row key by physical column names (`key = {...}`).
    #[serde(default)]
    pub(crate) key: Option<Vec<String>>,
    /// `optional = true`: a fact of the set may have no row.
    #[serde(default)]
    pub(crate) optional: bool,
    /// Maximum end-to-end delay, in seconds. None means unknown.
    #[serde(default)]
    pub(crate) max_lag: Option<u64>,
    #[serde(default)]
    pub(crate) fill: crate::refresh::Fill,
}

/// A local table published by `ns.NAME = t` (reverse-sources.md «Таблица»):
/// its stored dimension, storage and every column, sent together.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TableDeclaration {
    pub(crate) domain: Option<DimensionInput>,
    /// `materialized_as { database, table [, key, optional, max_lag, changes or refresh] }`.
    pub(crate) storage: Option<LuaArgument>,
    /// `tq.catalog { schema, rows }`.
    pub(crate) catalog: Option<LuaArgument>,
    pub(crate) columns: Vec<TableColumn>,
    /// `t:row { COL = type }`: the physical types, ordered by name.
    #[serde(default)]
    pub(crate) row: Option<Vec<RowType>>,
    /// The conditions on rows given by `t:with_inverse(...)`: the chain
    /// `rows:filter(a):filter(b)`, innermost first.
    #[serde(default)]
    pub(crate) row_inverse: Vec<LuaArgument>,
    /// The qualified name of an earlier publication of the same table.
    pub(crate) published: Option<String>,
    #[serde(default)]
    pub(crate) scope: DisplayScope,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct TableColumn {
    /// The physical name of a column binding `t.NAME = formula`; absent for
    /// the full form `t[expression] = formula`.
    #[serde(default)]
    pub(crate) name: Option<String>,
    /// The expression over the row of the full form.
    #[serde(default)]
    pub(crate) expression: Option<LuaArgument>,
    #[serde(default)]
    pub(crate) unused: bool,
    pub(crate) value: Option<LuaArgument>,
    pub(crate) location: Option<DeclarationLocation>,
}

/// A physical column declared by `t:row`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RowType {
    pub(crate) name: String,
    pub(crate) dimension: LuaArgument,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BinaryConstruction {
    #[serde(flatten)]
    pub(crate) site: ExpressionSite,
    pub(crate) left: LuaArgument,
    pub(crate) right: LuaArgument,
    pub(crate) operator: crate::formula::Operator,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct UnaryConstruction {
    #[serde(flatten)]
    pub(crate) site: ExpressionSite,
    pub(crate) value: LuaArgument,
    pub(crate) operator: crate::formula::Operator,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ScalarSyntax {
    pub(crate) value: LuaDatum,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) unit: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) dtype: Option<DimensionInput>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) duration_unit: Option<String>,
}

impl ScalarSyntax {
    pub(crate) fn requires_cell(&self) -> bool {
        self.unit || self.dtype.is_some() || self.duration_unit.is_some()
    }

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
            unit: false,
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
    pub(crate) options: Option<LuaArgument>,
    pub(crate) parent_location: Option<DeclarationLocation>,
    pub(crate) location: DeclarationLocation,
    pub(crate) anchor: Option<usize>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BuiltinDeclaration {
    pub(crate) input: DimensionInput,
    pub(crate) name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) definition: Option<DeclarationLocation>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct MetricPublication {
    #[serde(rename = "ref")]
    pub(crate) reference: String,
    pub(crate) namespace: Option<String>,
    #[serde(default)]
    pub(crate) qualified: bool,
    pub(crate) access_path: Option<String>,
    pub(crate) name: String,
    pub(crate) domain: DimensionInput,
    pub(crate) location: DeclarationLocation,
    pub(crate) anchor: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FieldPublication {
    #[serde(flatten)]
    pub(crate) declaration: MetricPublication,
    pub(crate) returns: Option<DimensionInput>,
    pub(crate) domain_location: Option<DeclarationLocation>,
    pub(crate) options: Option<LuaArgument>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FormulaPublication {
    #[serde(flatten)]
    pub(crate) declaration: MetricPublication,
    pub(crate) formula: BodyReference,
    pub(crate) construction: Option<DeclarationLocation>,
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
    pub(crate) value: Option<DimensionInput>,
    pub(crate) callable: Option<CallableDeclaration>,
    #[serde(default)]
    pub(crate) callable_without_source: bool,
    pub(crate) location: DeclarationLocation,
    pub(crate) anchor: Option<usize>,
    pub(crate) construction: Option<DeclarationLocation>,
    pub(crate) base_reference: Option<String>,
    #[serde(default)]
    pub(crate) qualified: bool,
    #[serde(default)]
    pub(crate) invalid: bool,
    pub(crate) table: Option<TableDeclaration>,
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
pub enum LuaValue<Input> {
    Literal(Datum),
    Symbolic {
        input: Input,
        shape: LogicalShape,
        view: Option<NamespaceView>,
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
    List(Vec<LuaValue<Input>>),
    Map(std::collections::BTreeMap<String, LuaValue<Input>>),
    Container {
        path: Vec<OutputKey>,
        entries: Vec<(OutputKey, LuaValue<Input>)>,
    },
    Alias(Vec<OutputKey>),
    /// One-based input slot. Keep the existing single-element wire path.
    Argument([usize; 1]),
}

pub type ModuleInput = LuaValue<DimensionInput>;
pub type ModuleOutput = LuaValue<CellInput>;
pub type MemoValue<Input> = LuaValue<Input>;

#[derive(Default)]
pub(crate) struct OutputTables(std::collections::BTreeSet<Vec<OutputKey>>);

impl OutputTables {
    pub(crate) fn capture<Input, Saved>(
        &mut self,
        value: LuaValue<Input>,
        path: &mut Vec<OutputKey>,
        logical: &mut impl FnMut(
            Input,
            &[OutputKey],
            Option<DeclarationLocation>,
        ) -> Result<Saved, crate::CoreError>,
        call_arity: Option<usize>,
    ) -> Result<LuaValue<Saved>, crate::CoreError> {
        use LuaValue::*;
        if call_arity.is_some()
            && matches!(&value, Symbolic { .. } | Fact { .. } | Namespace(_))
            && !self.0.insert(path.clone())
        {
            return Err("duplicate Lua return address".into());
        }
        Ok(match value {
            Literal(
                value @ (Datum::Boolean(_)
                | Datum::Integer(_)
                | Datum::Unsigned(_)
                | Datum::Number(_)
                | Datum::String(_)),
            ) => Literal(value),
            Literal(Datum::Null) if call_arity.is_some() => Literal(Datum::Null),
            Symbolic {
                input,
                shape,
                view,
                construction,
            } => Symbolic {
                input: logical(input, path, construction)?,
                shape,
                view,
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
            Callable(key) if call_arity.is_none() => Callable(key),
            Argument([i]) if i > 0 && i <= call_arity.unwrap_or(0) => Argument([i]),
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
                        let value = self.capture(value, path, logical, call_arity);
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
    pub(crate) consumed: Vec<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallStart {
    pub(crate) code: CallableKey,
    pub(crate) arguments: Vec<MemoValue<DimensionInput>>,
    pub(crate) reason: Option<String>,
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
        consumed: Vec<usize>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum LogicalShape {
    Dimension,
    Metric,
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
                "kind": "sdk", "ref": "@typeql:tuple",
                "location": {"path": "example.lua", "line": 1}, "name": "tuple",
                "values": [{"value": 0}],
            }]
        });
        assert!(serde_json::from_value::<DeclarationBatch>(packet.clone()).is_ok());
        let mut extra = packet.clone();
        extra["records"][0]["label"] = json!("stale Lua facade label");
        assert!(serde_json::from_value::<DeclarationBatch>(extra).is_err());

        let mut extra = packet;
        extra["records"][0]["values"][0]["other"] = json!(true);
        assert!(serde_json::from_value::<DeclarationBatch>(extra).is_err());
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

#[derive(Clone, Debug, Deserialize)]
pub struct DeferredCall {
    pub namespace: String,
    pub name: String,
    pub location: DeclarationLocation,
    pub restore: Option<String>,
    /// With `restore`: the modules whose closures the Lua process holds.
    #[serde(default)]
    pub loaded: Vec<String>,
    #[serde(default)]
    pub chain: Vec<DeclarationLocation>,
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
    RuntimeSource {
        path: String,
        source: String,
    },
    ModuleGet {
        name: String,
        path: String,
    },
    ModuleSave(ModuleSave),
    CaptureReferences {
        offset: usize,
        references: Vec<DimensionInput>,
    },
    ModuleCallable {
        key: CallableKey,
    },
    NamespaceCall {
        namespace: String,
        name: String,
        key: Option<CallableKey>,
    },
    ReadNamespaceCallable {
        namespace: String,
        name: String,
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
    Captures(Vec<DimensionInput>),
    ModuleInfo(ModuleInfo),
    ModuleOutput(ModuleOutput),
    Callable(Option<CallableCode>),
    NamespaceCallable(Option<NamespaceCallable>),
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
                StorageRequest::RuntimeSource { path, source } => {
                    self.runtime_source(path, source).map(acknowledge)
                }
                StorageRequest::ModuleGet { name, path } => {
                    self.module_get(&name, &path).map(LuaResponse::ModuleInfo)
                }
                StorageRequest::ModuleSave(request) => self
                    .save_module_return(request)
                    .map(LuaResponse::ModuleOutput),
                StorageRequest::CaptureReferences { offset, references } => self.with(|| {
                    crate::context::with(|context| {
                        let graph = context.module_graph.borrow();
                        context
                            .store
                            .capture_references(offset, references, |input| {
                                match graph.retained_reference(input.clone())? {
                                    CellInput::Cell(cell) => Ok((cell, None)),
                                    CellInput::Name(key) => {
                                        Ok((graph.syntax_cell(input)?, Some(key)))
                                    }
                                }
                            })
                            .map(LuaResponse::Captures)
                    })
                }),
                StorageRequest::ModuleCallable { key } => {
                    self.module_callable(&key).map(LuaResponse::Callable)
                }
                StorageRequest::NamespaceCall { namespace, name, key } => self
                    .observe_namespace_call(&namespace, &name, key).map(acknowledge),
                StorageRequest::ReadNamespaceCallable { namespace, name } => self
                    .read_namespace_callable(namespace, name)
                    .map(LuaResponse::NamespaceCallable),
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
