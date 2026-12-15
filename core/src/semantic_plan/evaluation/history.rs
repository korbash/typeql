//! Logical contract of a versioned family and its derived populations.
use super::*;
use crate::{
    formula::ExpressionKind,
    history::{self, Kind as HistoryKind},
    semantic_plan::{identity::BaseIdentity, values::SetPlan},
    storage::ReadCells,
};

fn total_id(dtype: &Type, null: &Type, path: &str) -> Result<()> {
    if dtype.is_empty()? || !dtype.disjoint(null)? {
        return Err(format!("history {path} must be a non-empty type without Null").into());
    }
    if let Some(fields) = dtype.product_layout(null)? {
        for field in fields.iter() {
            total_id(&field.dtype, null, &format!("{path}.{}", field.name))?;
        }
    } else if let Some(crate::sets::Node::Union { parts }) = dtype.logical_node() {
        for part in parts {
            if part.product_layout(null)?.is_some() {
                return Err(format!("history {path} requires a fixed set of roles").into());
            }
        }
    }
    Ok(())
}

fn compatible(a: &Type, b: &Type, null: &Type) -> Result<bool> {
    let a = a.without_null(null)?;
    let b = b.without_null(null)?;
    if a.is_empty()? || b.is_empty()? {
        return Ok(true);
    }
    match (a.product_layout(null)?, b.product_layout(null)?) {
        (Some(left), Some(right)) if left.len() == right.len() => {
            for (left, right) in left.iter().zip(right.iter()) {
                if left.name != right.name || !compatible(&left.dtype, &right.dtype, null)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        (None, None) => Ok(a.nominal_roots() == b.nominal_roots()),
        _ => Ok(false),
    }
}

#[test]
fn nested_payload_roles_require_the_same_names_and_reference_roots() -> Result<()> {
    use crate::semantic_plan::identity::{BuiltinKind, NominalDeclKey};
    let null = Type::builtin(BuiltinKind::Null);
    let address = |inner: &str, name: &str| {
        let target = Type::Base(BaseIdentity::Declared(NominalDeclKey {
            namespace: "shop".into(),
            name: name.into(),
        }));
        let version = ("version".into(), Type::builtin(BuiltinKind::Number));
        let party = Type::named_product(&[(inner.into(), target), version.clone()])?;
        Type::named_product(&[("party".into(), party), version])
    };
    let base = address("buyer", "User")?;
    assert!(compatible(&base, &base, &null)?);
    assert!(!compatible(&base, &address("seller", "User")?, &null)?);
    assert!(!compatible(&base, &address("buyer", "Service")?, &null)?);
    Ok(())
}

fn compatible_fields(d: &history::Domain, null: &Type, fetch: &mut dyn ReadCells) -> Result<()> {
    let mut previous: BTreeMap<&str, Type> = BTreeMap::new();
    for fields in d.branches.values() {
        for (name, field) in fields {
            let item = fetch.cell(field)?;
            let StaticType::Metric(metric) = &item.result.r#type else {
                return Err(format!("invalid history property {name}").into());
            };
            let current = metric.result.without_null(null)?;
            if current.is_empty()? {
                continue;
            }
            if let Some(first) = previous.get(name.as_str()) {
                if !compatible(first, &current, null)? {
                    return Err(format!(
                        "incompatible history references or roles for property {name}"
                    )
                    .into());
                }
            } else {
                previous.insert(name, current);
            }
        }
    }
    Ok(())
}

fn nominal(dtype: Type) -> Result<Completed> {
    Completed::new(
        Value::Set {
            plan: SetPlan::Static(dtype.clone()),
            source: Some(Source::Nominal {
                domain: dtype.clone(),
            }),
        },
        StaticType::Set(dtype),
    )
}

impl Evaluator {
    pub(super) fn history(
        &mut self,
        formula: &CellFormula,
        fetch: &mut dyn ReadCells,
    ) -> Result<Completed> {
        use Operation::*;
        let inputs = declaration_inputs(formula, fetch)?;
        let (source, value) = inputs.first().ok_or("history requires a family")?;
        let source = *source;
        let null = self.builtins.require("Null")?;
        match &formula.operation {
            HistoryFamily(family) => {
                let [(_, id), (_, revision)] = inputs.as_slice() else {
                    return Err("tq.history requires id and revision".into());
                };
                let (StaticType::Set(id), StaticType::Set(revision)) =
                    (&id.r#type, &revision.r#type)
                else {
                    return Err("history id and revision must be dimensions".into());
                };
                total_id(id, null, "id")?;
                if revision.is_empty()? || !revision.disjoint(null)? {
                    return Err(
                        "history revision must be a non-empty ordered type without Null".into(),
                    );
                }
                crate::metrics::require_ordered(revision, "history revision", &self.builtins)?;
                nominal(Type::Base(BaseIdentity::Declared(family.clone())))
            }
            HistoryBranch(label) => {
                let d = history::Domain::from_family(source, fetch)?;
                let label = label.map_or_else(|| "deleted".to_owned(), |label| label.to_string());
                nominal(Type::subset(
                    history::role(&d.family, &format!("branch:{label}")),
                    set_type(value)?,
                ))
            }
            HistoryBatch => nominal(history::Domain::from_family(source, fetch)?.batch_type()),
            History => {
                let d = history::Domain::from_history(formula.id()?, formula, fetch)?;
                compatible_fields(&d, null, fetch)?;
                // Distinct one_of populations may use the same declaration.
                // Preserve their exact alternatives under the common root.
                nominal(Type::join_parts(
                    d.variants
                        .values()
                        .map(|branch| set_type(&fetch.cell(branch)?.result))
                        .collect::<Result<_>>()?,
                )?)
            }
            Current => {
                let d = history::domain(source, fetch)?
                    .filter(|d| matches!(d.kind, HistoryKind::History | HistoryKind::Filtered))
                    .ok_or("current requires a history or a filtered history")?;
                let exact = super::super::domains::Domain::dimension_cell(&source, fetch)?
                    .ok_or("current requires a set of history states")?
                    .key()?;
                nominal(Type::subset(
                    history::role(&d.family, &format!("current:{exact}")),
                    d.key_type(),
                ))
            }
            HistoryProjection(name) => {
                let domain = set_type(value)?;
                let (result, unique) =
                    if matches!(fetch.cell(&source)?.formula.operation, HistoryBatch) {
                        let dtype = match name.as_str() {
                            "id" => "Integer",
                            "generation" => "String",
                            "published_at" => "Time",
                            "breaking" => "Bool",
                            _ => return Err(format!("unknown history batch role {name}").into()),
                        };
                        (self.builtins.require(dtype)?.clone(), false)
                    } else {
                        let d = history::domain(source, fetch)?.ok_or(
                            "history projection requires a history, key image or current set",
                        )?;
                        if !d.fields.contains_key(name) {
                            return Err(format!("unknown history property {name}").into());
                        }
                        let key = matches!(d.kind, HistoryKind::Identity | HistoryKind::Current);
                        let result = match name.as_str() {
                            "id" => d.id.clone(),
                            "key" => d.key_type(),
                            "revision" => d.revision.clone(),
                            "batch" => d.batch_type(),
                            "version" if matches!(d.kind, HistoryKind::Branch(_)) => match d.kind {
                                HistoryKind::Branch(Some(label)) => {
                                    self.builtins.require("Integer")?.literal(&label.into())?
                                }
                                _ => null.clone(),
                            },
                            _ => self.history_field_type(&d, name, fetch)?,
                        };
                        (result, key && name == "id")
                    };
                let nullable = !result.disjoint(self.builtins.require("Null")?)?;
                let plan = Source::Input(source);
                let expression = Expr::Node(Box::new(Expression {
                    meta: Default::default(),
                    kind: ExpressionKind::Field {
                        plan: plan.clone(),
                        name: name.clone(),
                    },
                }));
                Completed::new(
                    Value::Metric(MetricPlan {
                        shape: crate::model::MetricShape::Scalar,
                        source: plan,
                        expression,
                        properties: crate::metric_properties::Properties { nullable },
                        unique,
                    }),
                    StaticType::Metric(MetricType { domain, result }),
                )
            }
            _ => unreachable!("history evaluator requires a history operation"),
        }
    }
}
