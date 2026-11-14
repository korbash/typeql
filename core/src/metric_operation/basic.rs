//! Native inputs/output only. Scalar semantics live in semantic_plan::basic.
use super::*;
use crate::formula::Operator;
use crate::semantic_plan::{basic as kernel, Operand as TypedOperand};
fn operator(value: &Value) -> Result<Operator> {
    serde_json::from_value(value.clone()).map_err(|_| "invalid unary operator".into())
}
pub(super) fn operation(
    operation: Operation,
    options: &Value,
) -> Result<Option<kernel::Operation>> {
    use kernel::Operation as B;
    Ok(Some(match operation {
        Operation::Coalesce => B::Coalesce,
        Operation::Where => B::Where,
        Operation::Choose => B::Choose,
        Operation::Compare => B::Compare(operator(&options["operator"])?),
        Operation::Unary => B::Unary(operator(&options["operator"])?),
        Operation::Boolean => B::Boolean(operator(&options["operator"])?),
        Operation::NullCheck => B::NullCheck(options["negated"] == true),
        Operation::Call => B::Call {
            name: options["call"]
                .as_str()
                .ok_or("missing scalar call")?
                .into(),
            returns: options["returns"].as_str().map(str::to_owned),
        },
        _ => return Ok(None),
    }))
}
fn input(m: &Operand) -> Result<kernel::Input<usize, Value, String, String>> {
    let node = m.expression.ok_or("missing expression")?;
    let guards = |refs: &[crate::catalog::Refinement]| {
        refs.iter()
            .map(|r| kernel::Guard {
                target: r.target.clone(),
                subtype: r.subtype.clone(),
                preserve_null: r.preserve_null,
            })
            .collect()
    };
    Ok(kernel::Input {
        value: TypedOperand {
            expression: node,
            formula: m.formula.ok_or("missing formula")?,
            dtype: m.dtype.clone(),
            temporal_type: m.returns.clone(),
            inference_type: m.returns.clone(),
            shape: m.shape,
            nullable: m.nullable,
            source: m.source.clone(),
            source_key: source(m)?["key"]
                .as_str()
                .ok_or("missing source key")?
                .into(),
            parameter: crate::arena::typed(node)?.tag() == "parameter",
            literal: m.id.is_none(),
            literal_integral: None,
        },
        guards: kernel::Guards {
            yes: guards(&m.true_refinements),
            no: guards(&m.false_refinements),
        },
        target: m
            .id
            .map(|_| {
                crate::arena::keys(&[json!(m.formula)]).and_then(|v| {
                    v[0].as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| "missing refinement key".into())
                })
            })
            .transpose()?,
        literal_value: match crate::arena::typed(node)? {
            crate::formula::Expression::Literal { value, .. } => value,
            _ => Value::Null,
        },
    })
}
pub(super) fn apply(
    operation: kernel::Operation,
    receiver: &Operand,
    args: &[Value],
    s: &Value,
    public: Option<PublicOperation>,
) -> Result<Value> {
    let mut parents = vec![receiver.clone()];
    for (position, arg) in args.iter().enumerate() {
        let expected = crate::context::with_sets(|sets| {
            kernel::argument_type(sets, &operation, &receiver.dtype, position, parents.get(1).map(|p| p.dtype.as_str()), s)
        })?.map(Value::String);
        parents.push(argument(arg, expected.as_ref(), receiver, s, false)?);
    }
    let receiver_input = input(receiver)?;
    let arguments = parents[1..].iter().map(input).collect::<Result<Vec<_>>>()?;
    let mut output: kernel::Output<_, _, usize, crate::formula::FormulaSource, _> =
        crate::context::with_sets(|sets| {
            kernel::apply(
                sets,
                &operation,
                receiver_input,
                arguments,
                s,
                public.as_ref().map(|p| kernel::Public {
                    name: &p.name,
                    precision: p.precision.as_ref().and_then(Value::as_f64),
                }),
            )
        })?;
    let refs = |guards: Vec<kernel::Guard<String>>| {
        guards
            .into_iter()
            .map(|g| crate::catalog::Refinement {
                target: g.target,
                subtype: g.subtype,
                preserve_null: g.preserve_null,
            })
            .collect::<Vec<_>>()
    };
    let yes = refs(output.guards.yes);
    let no = refs(output.guards.no);
    let expression = output.value.expression.intern()?;
    let formula = output.value.formula.intern()?;
    if matches!(operation, kernel::Operation::Coalesce | kernel::Operation::Where | kernel::Operation::Choose) {
        let initial = crate::context::with_sets(|sets| {
            Ok(crate::semantics::scalar_type(
                sets,
                &output.value.returns,
                s["null"].as_str().ok_or("missing Null")?,
                output.value.nullable,
            )?
            .returns)
        })?;
        output.value.returns =
            crate::inference::result(formula, &initial, &parents, receiver.source_id, s)?;
        output.value.nullable = crate::context::with_sets(|sets| {
            Ok(!sets.disjoint(
                &output.value.returns,
                s["null"].as_str().ok_or("missing Null")?,
            )?)
        })?;
    }
    let public_type = if public.is_some() {
        Some(crate::context::with_sets(|sets| {
            crate::semantics::scalar_type(
                sets,
                &output.value.returns,
                s["null"].as_str().ok_or("missing Null")?,
                output.value.nullable,
            )
        })?)
    } else {
        None
    };
    let parent_ids = parents.iter().filter_map(|p| p.id).collect::<Vec<_>>();
    let mut result = crate::metric_create::create(
        &json!({"scalar":{"method":"scalar_result","left":output.value.returns,"null":s["null"]},"expression":expression,"formula":formula}),
        crate::metric_create::Draft {
            source: output.value.source.clone(),
            source_id: Some(receiver.source_id),
            nullable: Some(output.value.nullable),
            parents: parent_ids.clone(),
            true_refinements: yes.clone(),
            false_refinements: no.clone(),
            ..Default::default()
        },
    )?;
    result["parents"] = json!(parent_ids);
    result["source_id"] = json!(receiver.source_id);
    result["source"] = if output.value.source["_runtime"].is_number() {
        output.value.source
    } else {
        crate::context::with(|c| c.catalog.borrow().sources.handle(receiver.source_id))
    };
    result["group_refs"] = Value::Null;
    result["refinements"] = json!({"true":yes,"false":no});
    if let Some(public_type) = public_type {
        result["public"] = json!({"value":public_type});
    }
    Ok(result)
}
