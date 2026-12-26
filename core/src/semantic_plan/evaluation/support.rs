//! Support and identity are symbolic operations over the same immutable source.
use super::*;
use crate::formula::ExpressionKind;
impl Evaluator {
    pub(super) fn require_public_fact(
        &mut self,
        id: &CellId,
        value: &Completed,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<()> {
        let Value::Set {
            source: Some(_), ..
        } = &value.value
        else {
            return Ok(());
        };
        let source = source::for_cell(id, fetch)?;
        if source.execution_local_identity() {
            return Err("physical read rows have no public scalar fact identity; use declared columns or grouped keys".into());
        }
        Ok(())
    }

    pub(super) fn support(
        &mut self,
        formula: &CellFormula,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Completed> {
        let inputs = self.check_inputs(formula, fetch)?;
        let first = inputs
            .first()
            .ok_or("support needs a dimension or metric")?;
        let (domain, nullable) = match &first.value.r#type {
            StaticType::Set(dtype) => (dtype.clone(), false),
            StaticType::Metric(dtype) => (
                dtype.domain.clone(),
                !dtype.result.disjoint(self.builtins.require("Null")?)?,
            ),
            _ => return Err("support needs a dimension or metric".into()),
        };
        let source = Source::Input(first.cell.clone());
        let present = if nullable {
            Expr::Node(Box::new(Expression {
                meta: crate::formula::Metadata {
                    negated: true,
                    ..Default::default()
                },
                kind: ExpressionKind::NullCheck {
                    value: Expr::Input(first.cell.clone()),
                },
            }))
        } else {
            Expr::Node(Box::new(Expression {
                meta: Default::default(),
                kind: ExpressionKind::Literal { value: true.into() },
            }))
        };
        if matches!(formula.operation, Operation::Defined) {
            let source = if nullable {
                Source::Filter {
                    proof: Some(Self::presence_filter_bound(first.cell, true, fetch)?),
                    input: Box::new(source),
                    predicate: present,
                }
            } else {
                source
            };
            return Completed::new(
                Value::Set {
                    plan: super::super::values::SetPlan::Defined(first.cell.clone()),
                    source: Some(source),
                },
                StaticType::Set(domain),
            );
        }
        let unit = Type::Base(super::super::identity::BaseIdentity::Builtin(
            super::super::identity::BuiltinKind::Unit,
        ));
        let returns = if nullable {
            unit.union(self.builtins.require("Null")?)?
        } else {
            unit
        };
        let expression = Expr::Node(Box::new(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Case {
                branches: vec![crate::formula::Branch {
                    when: present,
                    then_value: Expr::unit(),
                }],
                default: Expr::Node(Box::new(Expression {
                    meta: Default::default(),
                    kind: ExpressionKind::Null {},
                })),
            },
        }));
        Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source,

                expression,
                properties: crate::metric_properties::Properties { nullable },
                unique: false,
            }),
            StaticType::Metric(MetricType {
                domain,
                result: returns,
            }),
        )
    }
}

impl Evaluator {
    pub(super) fn identity_projection(
        &mut self,
        formula: &CellFormula,
        method: Method,
        arguments: &[cell_operation::Argument],
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Completed> {
        let inputs = self.check_inputs(formula, fetch)?;
        let first = inputs
            .first()
            .ok_or("identity projection needs an operand")?;
        let domain = match &first.value.r#type {
            StaticType::Metric(metric) => metric.domain.clone(),
            StaticType::Set(dtype) => dtype.clone(),
            _ => return Err("identity projection requires a fact".into()),
        };

        let null = Type::builtin(super::super::identity::BuiltinKind::Null);
        let mut unique = false;
        let mut nullable = false;
        let (expression, result) = if method == Method::IdType {
            nullable = !super::declarations::set_type(&first.value)?.disjoint(&null)?;
            let t = Type::builtin(super::super::identity::BuiltinKind::String);
            (
                Expr::call("typeql_id_type", vec![Expr::Input(first.cell)]),
                if nullable { t.union(&null)? } else { t },
            )
        } else if method == Method::KeyOrEmpty {
            let present = super::declarations::set_type(&first.value)?.without_null(&null)?;
            let empty = Type::from(crate::sets::Node::Product { fields: vec![] });
            (
                key_case(first.cell, key_product(vec![]), Expr::Input(first.cell)),
                present.union(&empty)?,
            )
        } else if method == Method::KeyPick {
            // Insert a potentially absent leaf before a packed suffix.
            // If absent, keep its original position in the suffix.
            let keep = inputs.get(1).ok_or_else(broken("missing key position"))?;
            let shift = inputs.get(2);
            let mut ty = super::declarations::set_type(&keep.value)?;
            if keep.cell == first.cell {
                ty = ty.without_null(&null)?;
            }
            let other = match shift {
                Some(other) => super::declarations::set_type(&other.value)?,
                None => null.clone(),
            };
            let result = ty.union(&other)?;
            nullable = !result.disjoint(&null)?;
            let missing = shift.map(|i| Expr::Input(i.cell)).unwrap_or_else(|| {
                Expr::Node(Box::new(Expression {
                    meta: Default::default(),
                    kind: ExpressionKind::Null {},
                }))
            });
            (
                key_case(first.cell, missing, Expr::Input(keep.cell)),
                result,
            )
        } else {
            // The final input preserves the original fact for the reader,
            // including the empty key. Only preceding inputs are positions.
            let n = arguments
                .first()
                .and_then(cell_operation::Argument::input)
                .filter(|n| {
                    n.checked_add(1) == Some(inputs.len()) || (*n == 0 && inputs.len() == 2)
                })
                .ok_or("invalid key layout")?;
            let mut fields = Vec::new();
            let mut operands = Vec::new();
            let mut shorter = Vec::new();
            let mut layouts = Vec::new();
            let unit = Type::builtin(super::super::identity::BuiltinKind::Unit);
            for (i, input) in inputs[..n].iter().enumerate() {
                let dtype = super::declarations::set_type(&input.value)?;
                // A position is one primitive. Bases whose keys differ in
                // length or roles have no key with common positions.
                if dtype.has_product_type() || !dtype.disjoint(&unit)? {
                    return Err(uncommon_key_layout(input.cell, &null, fetch)?.into());
                }
                if !dtype.disjoint(&null)? {
                    shorter.push((input.cell, key_product(operands.clone())));
                    layouts.push(Type::from(crate::sets::Node::Product {
                        fields: fields.clone(),
                    }));
                }
                fields.push(crate::sets::Component {
                    name: (i + 1).to_string(),
                    dtype: dtype.without_null(&null)?,
                });
                operands.push(Expr::Input(input.cell));
            }
            let one_base = n == 0 && inputs.len() == 2;
            if (n == 1 || one_base) && shorter.is_empty() {
                unique = match &first.value.value {
                    Value::Metric(plan) => plan.unique,
                    Value::Set { .. } => true,
                    _ => false,
                };
            }
            let mut product = key_product(operands);
            for (cell, short) in shorter.into_iter().rev() {
                product = key_case(cell, short, product);
            }
            layouts.push(Type::from(crate::sets::Node::Product { fields }));
            (product, Type::join_parts(layouts)?)
        };
        Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source: Source::Input(first.cell),
                expression,
                properties: crate::metric_properties::Properties { nullable },
                unique,
            }),
            StaticType::Metric(MetricType { domain, result }),
        )
    }
    pub(super) fn fact_identity(
        &mut self,
        formula: &CellFormula,
        arguments: &[cell_operation::Argument],
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Completed> {
        use crate::semantic_plan::identity::ID_ROLE;
        if !arguments.is_empty() {
            return Err("id expects no arguments".into());
        }
        let inputs = self.check_inputs(formula, fetch)?;
        let [receiver] = inputs.as_slice() else {
            return Err("id requires one receiver".into());
        };
        self.require_public_fact(&receiver.cell, &receiver.value, fetch)?;
        let (domain, dtype, unique) = match (&receiver.value.value, &receiver.value.r#type) {
            (Value::Set { .. }, StaticType::Set(dtype)) => (dtype, dtype, true),
            (Value::Metric(plan), StaticType::Metric(dtype)) => {
                crate::metrics::require_scalar(plan.shape, "id")?;
                (&dtype.domain, &dtype.result, plan.unique)
            }
            _ => return Err("id requires a dimension or scalar metric".into()),
        };
        let result = Type::product_from_roles(vec![crate::sets::Component {
            name: ID_ROLE.into(),
            dtype: dtype.clone(),
        }]);
        let mut expression = Expr::call("tuple", vec![Expr::Input(receiver.cell)]);
        if let Expr::Node(node) = &mut expression {
            node.meta_mut().shape = Some(crate::formula::ValueShape::Roles(vec![ID_ROLE.into()]));
        }
        Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source: Source::Input(receiver.cell),
                expression,
                properties: crate::metric_properties::Properties { nullable: false },
                unique,
            }),
            StaticType::Metric(MetricType {
                domain: domain.clone(),
                result,
            }),
        )
    }
}

fn key_case(test: CellId, missing: Expr, present: Expr) -> Expr {
    let absent = Expr::Node(Box::new(Expression {
        meta: Default::default(),
        kind: ExpressionKind::NullCheck {
            value: Expr::Input(test),
        },
    }));
    Expr::Node(Box::new(Expression {
        meta: Default::default(),
        kind: ExpressionKind::Case {
            branches: vec![crate::formula::Branch {
                when: absent,
                then_value: missing,
            }],
            default: present,
        },
    }))
}

fn key_product(values: Vec<Expr>) -> Expr {
    let roles = (1..=values.len()).map(|i| i.to_string()).collect();
    let mut expression = Expr::call("tuple", values);
    if let Expr::Node(node) = &mut expression {
        node.meta_mut().shape = Some(crate::formula::ValueShape::Roles(roles));
    }
    expression
}

/// Bases whose keys differ in length or roles have no key with common
/// positions. Name each branch of the selected key with its length.
fn uncommon_key_layout(
    key: CellId,
    null: &Type,
    fetch: &mut dyn crate::storage::ReadCells,
) -> Result<String> {
    let mut message =
        String::from("system key requires a common flat layout across the selected bases");
    let formula = fetch.cell(&key)?.formula.clone();
    let mut branches = Vec::new();
    for input in formula.inputs.iter().skip(1) {
        let CellInput::Cell(branch) = input else { continue };
        let StaticType::Metric(metric) = &fetch.cell(branch)?.result.r#type else { continue };
        let length = match metric.result.product_layout(null)? {
            Some(fields) => fields.len(),
            None if metric.result.is_unit_carrier() => 0,
            None => 1,
        };
        let positions = if length == 1 { "position" } else { "positions" };
        branches.push(format!(
            "the key of {} has {length} {positions}",
            metric.domain.qualified()?
        ));
    }
    if branches.len() > 1 {
        message.push_str(": ");
        message.push_str(&branches.join(", "));
    }
    Ok(message)
}
