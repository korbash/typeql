//! Logical contract of a versioned family and its derived populations.
use super::*;
use crate::{
    formula::ExpressionKind,
    history::{self, Kind as HistoryKind},
    semantic_plan::{identity::BaseIdentity, values::SetPlan},
    storage::ReadCells,
};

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
        if let Family { key, revision, .. } = &formula.operation {
            let null = self.builtins.require("Null")?;
            crate::semantic_plan::identity::validate_base_key(key, null)
                .map_err(|error| format!("tq.family key: {error}"))?;
            if revision.is_empty()? || !revision.disjoint(null)? {
                return Err("tq.family revision must be a non-empty ordered type without Null".into());
            }
            crate::metrics::require_ordered(revision, "tq.family revision", &self.builtins)?;
            return Completed::new(
                Value::Composition { members: vec![], constraints: vec![] },
                StaticType::Composition(vec![]),
            );
        }
        let (source, value) = inputs.first().ok_or("history requires a family")?;
        let source = *source;
        let null = self.builtins.require("Null")?;
        match &formula.operation {
            FamilyChecks => Completed::new(
                Value::Composition {
                    members: vec![],
                    constraints: inputs.iter().map(|(id, _)| *id).collect(),
                },
                StaticType::Composition(vec![]),
            ),
            FamilyHistory(_) => {
                let d = history::Domain::from_family(source, fetch)?;
                nominal(Type::Base(BaseIdentity::Declared(d.family)))
            }
            ObjectType => {
                let d = history::Domain::from_family(source, fetch)?;
                nominal(Type::Base(BaseIdentity::Declared(history::role(&d.family, "key"))))
            }
            HistoryFamily(family) => {
                let [(_, id), (_, revision)] = inputs.as_slice() else {
                    return Err("tq.history requires id and revision".into());
                };
                let (StaticType::Set(id), StaticType::Set(revision)) =
                    (&id.r#type, &revision.r#type)
                else {
                    return Err("history id and revision must be dimensions".into());
                };
                crate::semantic_plan::identity::validate_base_key(id, null)
                    .map_err(|error| format!("tq.history id: {error}"))?;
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
                let label = history::branch_name(*label);
                // Every state has exactly one payload: the branches of a
                // family are pairwise disjoint by declaration.
                nominal(Type::family_member(
                    d.family.clone(),
                    history::role(&d.family, &format!("branch:{label}")),
                    if matches!(fetch.cell(&source)?.formula.operation, Family { .. }) {
                        Type::Base(BaseIdentity::Declared(d.family))
                    } else {
                        set_type(value)?
                    },
                ))
            }
            HistoryBatch => nominal(history::Domain::from_family(source, fetch)?.batch_type()),
            History => {
                let d = history::Domain::from_history(formula.id()?, formula, fetch)?;
                // The fields of the branches need no common type or kind: the
                // branches are disjoint, so a projection has the union of them.
                // Distinct one_of populations may use the same declaration.
                // Preserve their exact alternatives under the common root.
                nominal(Type::join_parts(
                    d.variants
                        .values()
                        .map(|branch| set_type(&fetch.cell(branch)?.result))
                        .collect::<Result<_>>()?,
                )?)
            }
            KnownReference => {
                let (Value::Metric(raw), StaticType::Metric(slot), Some((_, key))) =
                    (&value.value, &value.r#type, inputs.get(1)) else {
                    return Err("missing primary reference key".into());
                };
                let StaticType::Metric(key) = &key.r#type else {
                    return Err("invalid primary reference projection".into());
                };
                let mut result = key.domain.clone();
                if raw.properties.nullable {
                    result = result.union(null)?;
                }
                Completed::new(
                    Value::Metric(MetricPlan {
                        source: Source::Input(source),
                        expression: Expr::Input(source),
                        unique: false,
                        ..raw.clone()
                    }),
                    StaticType::Metric(MetricType { domain: slot.domain.clone(), result }),
                )
            }
            KnownKeys => {
                let d = history::domain(source, fetch)?
                    .filter(|d| d.kind == HistoryKind::History)
                    .ok_or("known requires a complete history")?;
                nominal(Type::Base(BaseIdentity::Declared(history::role(&d.family, "key"))))
            }
            Current => {
                let d = history::domain(source, fetch)?
                    .filter(|d| matches!(d.kind, HistoryKind::History | HistoryKind::Filtered))
                    .ok_or("current requires a history or a filtered history")?;
                nominal(d.current_type(fetch)?)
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
                        let key = matches!(d.kind, HistoryKind::Identity | HistoryKind::Known | HistoryKind::Current);
                        let result = match name.as_str() {
                            "id" => d.id.clone(),
                            "latest" if d.kind == HistoryKind::Known => {
                                let states = history::source_history(source, fetch)?
                                    .ok_or("known keys without a history")?;
                                let dtype = set_type(&fetch.cell(&states.cell)?.result)?;
                                if d.contract.as_ref().is_none_or(|contract| contract.allows_waiting()) {
                                    dtype.union(null)?
                                } else {
                                    dtype
                                }
                            }
                            "version" if d.kind == HistoryKind::Known && d.contract.is_some() => {
                                let integer = self.builtins.require("Integer")?;
                                Type::join_parts(d.contract.as_ref().unwrap().versions.iter()
                                    .map(|&v| integer.literal(&v.into()))
                                    .collect::<Result<_>>()?)?
                            }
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
