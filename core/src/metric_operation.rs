//! Builtin operations validate, infer and construct formulas in one native call.
use serde_json::{json, Value};
mod basic;
type Result<T> = std::result::Result<T, crate::CoreError>;
#[derive(serde::Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Operation {
    Compare,
    Unary,
    Boolean,
    NullCheck,
    Call,
    // Only the unported SDK membership/witness adapter uses this typed choice.
    #[serde(skip_deserializing)]
    Choose,
}
impl Operation {
    pub(crate) fn parse(name: &str) -> Result<Self> {
        use serde::Deserialize;
        Self::deserialize(serde::de::value::StrDeserializer::<serde::de::value::Error>::new(name))
            .map_err(|e| crate::CoreError::Invalid(format!("invalid builtin operation: {e}")))
    }
}
#[derive(Clone)]
pub(crate) struct Operand {
    pub id: Option<u64>,
    pub shape: crate::catalog::MetricShape,
    pub dtype: String,
    pub returns: String,
    pub source: Value,
    pub source_id: crate::sources::Id,
    pub expression: Option<usize>,
    pub formula: Option<usize>,
    pub nullable: bool,
    pub true_refinements: Vec<crate::catalog::Refinement>,
    pub false_refinements: Vec<crate::catalog::Refinement>,
}
impl Operand {
    pub(crate) fn source(&self) -> Value {
        self.source.clone()
    }
    pub(crate) fn metric(id: &Value) -> Result<Self> {
        Self::from_id(id.as_u64().ok_or("missing metric handle")?)
    }
    fn from_id(id: u64) -> Result<Self> {
        let m = crate::catalog::metric_data(id)?;
        Ok(Self {
            id: Some(m.id),
            shape: m.shape,
            dtype: m.dtype.clone(),
            returns: m.returns.clone(),
            source: m.source(),
            source_id: m.source_id,
            expression: m.expression,
            formula: m.formula,
            nullable: m.nullable,
            true_refinements: m.true_refinements.clone(),
            false_refinements: m.false_refinements.clone(),
        })
    }
}
pub(crate) fn source(m: &Operand) -> Result<Value> {
    crate::context::with(|c| {
        let catalog = c.catalog.borrow();
        let key = catalog.sources.key(m.source_id)?;
        Ok(json!({"tag":if key=="unit" {"unit"}else{"source"},"key":key}))
    })
}
fn argument(
    a: &Value,
    expected: Option<&Value>,
    receiver: &Operand,
    s: &Value,
) -> Result<Operand> {
    if a["handle"].is_u64() {
        return Operand::metric(&a["handle"]);
    }
    let kind = crate::semantic_plan::LiteralKind::parse(a["kind"].as_str().unwrap_or(""))?;
    let plan = crate::sets::with_wire(|engine| {
        crate::semantic_plan::literal::<usize, usize, crate::formula::FormulaSource>(
            kind,
            &a["value"],
            expected.map(|value| engine.dtype(value.as_str().ok_or("missing literal type")?)).transpose()?.as_ref(),
            &crate::temporal::decode_builtins(engine, s)?,
            true,
        )
    })?;
    let id = plan.plan.intern()?;
    let dtype = plan.dtype.wire_key()?;
    Ok(Operand {
        id: None,
        shape: crate::catalog::MetricShape::Scalar,
        returns: dtype.clone(),
        dtype,
        nullable: plan.nullable,
        source: receiver.source(),
        source_id: receiver.source_id,
        expression: Some(id),
        formula: Some(id),
        true_refinements: Vec::new(),
        false_refinements: Vec::new(),
    })
}
pub(crate) fn apply(
    operation: Operation,
    receiver: u64,
    args: &[Value],
    options: &Value,
    s: &Value,
    public: Option<PublicOperation>,
) -> Result<Value> {
    crate::set_requests::evaluate(s)?;
    let receiver = Operand::from_id(receiver)?;
    let operation = basic::operation(operation, options)?;
    basic::apply(operation, &receiver, args, s, public)
}

pub(crate) struct PublicOperation {
    pub name: String,
    pub precision: Option<Value>,
}
