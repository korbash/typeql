//! Temporary native DTO projection for remaining relation construction callers.
//! Aggregate validation, return types and AST are owned by the common kernel.
use super::*;
use crate::semantic_plan::{aggregate as kernel, Expr, Operand as TypedOperand};
fn input(value: &Operand) -> Result<TypedOperand<usize, crate::formula::FormulaSource>> {
    Ok(TypedOperand {
        expression: value.expression.ok_or("missing aggregate expression")?,
        formula: value.formula.ok_or("missing aggregate formula")?,
        dtype: value.dtype.clone(),
        temporal_type: value.returns.clone(),
        inference_type: value.returns.clone(),
        shape: value.shape,
        nullable: value.nullable,
        source: serde_json::from_value(value.source())
            .map_err(|error| crate::CoreError::Internal(error.to_string()))?,
        source_key: source(value)?["key"]
            .as_str()
            .ok_or("missing source key")?
            .into(),
        parameter: false,
        literal: false,
        literal_integral: None,
    })
}
pub(super) fn apply(
    receiver: &Operand,
    args: &[Value],
    options: &Value,
    s: &Value,
) -> Result<Value> {
    let dimensions = args
        .iter()
        .map(|arg| argument(arg, None, receiver, s, false))
        .collect::<Result<Vec<_>>>()?;
    let mut keys = Vec::new();
    for key in &dimensions {
        let key = input(key)?;
        keys.push(kernel::Key {
            expression: Expr::Input(key.expression),
            dtype: key.inference_type,
            shape: key.shape,
            nullable: key.nullable,
            source_key: key.source_key,
        });
    }
    let output: kernel::Output<_, usize, _> = crate::context::with_sets(|sets| {
        kernel::apply(
            sets,
            options["aggregate"].as_str().ok_or("missing aggregate")?,
            input(receiver)?,
            keys,
            s,
        )
    })?;
    let expression = output.expression.intern()?;
    let formula = output.formula.intern()?;
    let filter = output
        .group
        .filter
        .map(|value| value.intern())
        .transpose()?;
    let dimension_nodes = output
        .group
        .dimensions
        .into_iter()
        .map(|value| value.intern())
        .collect::<Result<Vec<_>>>()?;
    let key = format!(
        "group({}:{})",
        source(receiver)?["key"]
            .as_str()
            .ok_or("missing source key")?,
        crate::arena::keys(
            &dimension_nodes
                .iter()
                .map(|id| json!(id))
                .collect::<Vec<_>>()
        )?
        .iter()
        .map(|key| key.as_str().unwrap_or(""))
        .collect::<Vec<_>>()
        .join(",")
    );
    let data = crate::catalog::Source {
        tag: "group".into(),
        key: Some(key),
        dimensions: dimension_nodes,
        dimension_metrics: dimensions.iter().filter_map(|key| key.id).collect(),
        dimension_filter: filter,
        ..Default::default()
    };
    let source_id = crate::context::with(|c| {
        c.catalog
            .borrow_mut()
            .sources
            .insert_record(crate::sources::Record {
                data,
                input: Some(receiver.source_id),
                alternatives: vec![],
                branches: vec![],
            })
    })?;
    let source_handle = json!({"_runtime":crate::allocate()?});
    crate::context::with(|c| {
        c.catalog
            .borrow_mut()
            .sources
            .bind_id(&source_handle, source_id)
    })?;
    let parents = std::iter::once(receiver)
        .chain(&dimensions)
        .filter_map(|value| value.id)
        .collect::<Vec<_>>();
    let mut result = crate::metric_create::create(
        &json!({"scalar":{"method":"scalar_result","left":output.returns,"null":s["null"]},"expression":expression,"formula":formula}),
        crate::metric_create::Draft {
            source: source_handle.clone(),
            source_id: Some(source_id),
            nullable: Some(output.nullable),
            parents: parents.clone(),
            ..Default::default()
        },
    )?;
    result["parents"] = json!(parents);
    result["source_id"] = json!(source_id);
    result["source"] = source_handle;
    result["source_data"] = crate::context::with(|c| c.catalog.borrow().sources.expand(source_id))?;
    result["group_refs"] = json!(dimensions.iter().map(|key| key.id).collect::<Vec<_>>());
    result["refinements"] = json!({"true":[],"false":[]});
    result["public"] = json!({"value":crate::context::with_sets(|sets|crate::semantics::scalar_type(sets,&output.returns,s["null"].as_str().ok_or("missing Null")?,output.nullable))?});
    Ok(result)
}
