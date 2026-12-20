//! Declaration calls and topological recomputation use these same owned values.
use super::*;
use crate::formula::ExpressionKind;
use crate::formula::Metadata;
use crate::metric_properties::Properties;
use crate::semantic_plan::{identity::BaseIdentity, values::SetPlan};
mod when;
pub(crate) use when::when_fields;

/// A local key has one fixed list of primitive bases. SQL carriers alone
/// cannot prove this: e.g. Number and Duration both use a numeric carrier.
fn validate_base_key(dtype: &Type, null: &Type) -> Result<()> {
    use crate::semantic_plan::identity::BuiltinKind;

    fn primitive(dtype: &Type, role: &str) -> Result<()> {
        for kind in [
            BuiltinKind::String,
            BuiltinKind::Number,
            BuiltinKind::Bool,
            BuiltinKind::Time,
            BuiltinKind::TimeOfDay,
            BuiltinKind::Duration,
            BuiltinKind::CalendarDuration,
        ] {
            if dtype.subtype(&Type::builtin(kind))? {
                return Ok(());
            }
        }
        Err(format!(
            "key = true requires one non-null primitive base per position in a flat key; {role} has type {}",
            dtype.presentation()?
        ).into())
    }

    if dtype.is_empty()? || !dtype.disjoint(null)? {
        return Err("key = true requires a nonempty result type without null".into());
    }
    if dtype.is_unit_carrier() {
        return Ok(());
    }
    if let Some(fields) = dtype.product_layout(null)? {
        for field in fields.iter() {
            primitive(&field.dtype, &field.name)?;
        }
        return Ok(());
    }
    primitive(dtype, "key")
}

/// A key can be a tuple. Each role, recursively, has a single carrier
/// across the entire domain. Literals and refinements of one carrier are
/// compatible. Nullable components are valid; the key itself must be total.
fn validate_inverse_key(dtype: &Type, null: &Type, role: &str) -> Result<()> {
    use crate::storage_kind::StorageKind;
    let present = dtype.without_null(null)?;
    if present.is_empty()? { return Ok(()); }
    if let Some(fields) = present.product_layout(null)? {
        for field in fields.iter() {
            validate_inverse_key(&field.dtype, null, &format!("{role}.{}", field.name))?;
        }
        return Ok(());
    }
    if matches!(present.storage_kind()?, StorageKind::Any | StorageKind::Unknown)
        && !present.is_unit_carrier()
        && !present.nominal_roots().is_some_and(|roots| roots.len() == 1)
    {
        return Err(format!("inverse requires one type per key component across all variants; {role} has type {}", dtype.presentation()?).into());
    }
    Ok(())
}

fn is_defined(value: &Completed) -> bool {
    matches!(
        value.value,
        Value::Set {
            plan: SetPlan::Defined(_),
            ..
        }
    )
}

pub(crate) fn set_type(value: &Completed) -> Result<Type> {
    match &value.r#type {
        StaticType::Set(dtype) | StaticType::Literal(dtype) => Ok(dtype.clone()),
        StaticType::Metric(dtype) => Ok(dtype.result.clone()),
        _ => Err("expected a dimension or metric result type".into()),
    }
}

pub(crate) fn is_base_declaration(
    mut cell: CellId,
    allow_builtin: bool,
    fetch: &mut dyn crate::storage::ReadCells,
) -> Result<bool> {
    use crate::{semantic_plan::identity::BuiltinKind, sets::Node};
    use cell_operation::SetRecipe;

    loop {
        let (formula, value) = fetch.read(&cell)?;
        match formula.operation {
            Operation::Dimension { .. } => return Ok(true),
            Operation::HistoryBranch(Some(_)) => return Ok(!allow_builtin),
            Operation::NamedValue { .. } | Operation::PreparedFields(_) => {
                let Some(CellInput::Cell(selected)) = formula.inputs.first() else {
                    return Ok(false);
                };
                cell = *selected;
            }
            Operation::Set(SetRecipe::Base(BaseIdentity::Builtin(kind))) => {
                return Ok(allow_builtin && !matches!(kind, BuiltinKind::Record));
            }
            Operation::Set(SetRecipe::Node(Node::Refinement { .. })) => return Ok(allow_builtin),
            Operation::Set(SetRecipe::Node(Node::Literal { .. })) if allow_builtin => {
                // The Bool singletons tq.True and tq.False are declared built-ins.
                let StaticType::Set(Type::Set(node)) = &value.r#type else {
                    return Ok(false);
                };
                return Ok(matches!(
                    node.as_ref(),
                    Node::Literal {
                        primitive: Type::Base(BaseIdentity::Builtin(BuiltinKind::Bool)),
                        ..
                    }
                ));
            }
            _ => return Ok(false),
        }
    }
}

fn invalid_base(message: &str) -> crate::CoreError {
    crate::error::SemanticError::new(
        crate::error::SemanticErrorKind::InvalidBaseDimension,
        message.into(),
    )
    .into()
}

fn check_dimension_parent(parent: CellId, fetch: &mut dyn crate::storage::ReadCells) -> Result<()> {
    if !is_base_declaration(parent, true, fetch)? {
        return Err(invalid_base(
            "dimension parent must be a built-in or declared base dimension",
        ));
    }
    Ok(())
}

/// All declaration inputs keep their original diagnostics, including
/// declarations with a third, unnarrowed type input.
pub(crate) fn declaration_inputs(
    formula: &CellFormula,
    fetch: &mut dyn crate::storage::ReadCells,
) -> Result<Vec<(CellId, Completed)>> {
    use Operation::*;
    if let Some(condition) = formula.operation.condition() {
        return Err(condition.message().into());
    }
    let mut inputs = Vec::new();
    for input in &formula.inputs {
        if let CellInput::Cell(id) = input {
            let (input_formula, value) = fetch.read(id)?;
            value.validate_inputs(&input_formula)?;
            if matches!(input_formula.operation, Scope(_)) && formula.operation.is_lookup() {
                continue;
            }
            if let Value::Error(cause) = &value.value {
                if matches!(formula.operation, Composition(_) | Interface(_)) {
                    inputs.push((id.clone(), value));
                    continue;
                }
                return Err(crate::CoreError::Semantic(cause.clone()));
            }
            inputs.push((id.clone(), value));
        }
    }
    Ok(inputs)
}

impl Evaluator {
    pub(super) fn declaration(
        &mut self,
        formula: &CellFormula,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Completed> {
        use Operation::*;
        let inputs = declaration_inputs(formula, fetch)?;
        let input = |index: usize| {
            inputs.get(index).ok_or_else(|| {
                crate::CoreError::Internal(format!("{:?} missing input {index}", formula.operation))
            })
        };
        let static_set = |dtype: Type, source: Option<Source>| {
            Completed::new(
                Value::Set {
                    plan: SetPlan::Static(dtype.clone()),
                    source,
                },
                StaticType::Set(dtype),
            )
        };
        match &formula.operation {
            SetExpression {
                operator,
                fields: names,
            } => {
                use crate::lua_boundary::SetOperator;
                let dtype = |index| set_type(&input(index)?.1);
                let (key, source) = match operator {
                    SetOperator::Negate => (dtype(0)?.negate(), None),
                    SetOperator::NamedProduct => {
                        let fields = names
                            .iter()
                            .enumerate()
                            .map(|(index, name)| Ok((name.clone(), dtype(index)?)))
                            .collect::<Result<Vec<_>>>()?;
                        let parts = inputs.iter().zip(&fields).map(|((cell, value), (_, dtype))| {
                            let source = if matches!(value.r#type, StaticType::Literal(_)) {
                                Source::Nominal { domain: dtype.clone() }
                            } else {
                                Source::Input(*cell)
                            };
                            (source, 1)
                        }).collect();
                        (Type::named_product(&fields)?, Some(Source::Product {
                            parts,
                            roles: names.clone(),
                        }))
                    }
                    SetOperator::PublicUnion => {
                        let left = dtype(0)?;
                        let right = dtype(1)?;
                        let null = self.builtins.require("Null")?;
                        if &left != null
                            && &right != null
                            && inputs.iter().any(|(_, value)| is_defined(value))
                        {
                            return Err("| accepts base dimensions, products and their unions; use intersection for derived dimensions".into());
                        }
                        let union = left.public_union(&right, null)?;
                        let source = Source::Union(
                            inputs
                                .iter()
                                .map(|(cell, _)| Source::Input(cell.clone()))
                                .collect(),
                        );
                        (union, Some(source))
                    }
                    SetOperator::Intersection => {
                        let left = input(0)?;
                        let right = input(1)?;
                        let source = if is_defined(&left.1) {
                            Some(self.defined_intersection(left.0, right.0, fetch)?)
                        } else if is_defined(&right.1) {
                            Some(self.defined_intersection(right.0, left.0, fetch)?)
                        } else {
                            None
                        };
                        (dtype(0)?.meet(&dtype(1)?)?, source)
                    }
                    SetOperator::Product => {
                        let types = inputs
                            .iter()
                            .map(|(_, value)| set_type(value))
                            .collect::<Result<Vec<_>>>()?;
                        let (product, widths) = Type::positional_product(types)?;
                        if matches!(product.logical_node(), Some(crate::sets::Node::Empty)) {
                            return static_set(product, Some(Source::Union(Vec::new())));
                        }
                        let roles = (1..=widths.iter().sum::<usize>())
                            .map(|role| role.to_string())
                            .collect();
                        let parts = inputs
                            .iter()
                            .zip(widths)
                            .map(|((cell, _), width)| (Source::Input(*cell), width))
                            .collect();
                        (product, Some(Source::Product { parts, roles }))
                    }
                };
                static_set(key, source)
            }
            Set(recipe) => {
                use crate::sets::Node;
                use cell_operation::SetRecipe;
                let mut source = None;
                let dtype = match recipe {
                    SetRecipe::Base(identity) => Type::Base(identity.clone()),
                    SetRecipe::Subset(declaration) => {
                        Type::subset(declaration.clone(), set_type(&input(0)?.1)?)
                    }
                    SetRecipe::Structural(dtype) => dtype.clone(),
                    SetRecipe::Node(recipe) => {
                        source = match recipe {
                            Node::Product { fields } => Some(Source::Product {
                                parts: fields.iter().map(|field| {
                                    let (cell, value) = input(field.dtype)?;
                                    if !matches!(value.r#type, StaticType::Set(_)) {
                                        return Err("product fields must be dimensions".into());
                                    }
                                    Ok((Source::Input(*cell), 1))
                                }).collect::<Result<_>>()?,
                                roles: fields.iter().map(|field| field.name.clone()).collect(),
                            }),
                            Node::Union { .. } => Some(Source::Union(
                                inputs
                                    .iter()
                                    .map(|(cell, _)| Source::Input(*cell))
                                    .collect(),
                            )),
                            _ => None,
                        };
                        let node = recipe
                            .clone()
                            .try_map_refs(|index| set_type(&input(index)?.1))?;
                        match node {
                            Node::Literal { primitive, value } => primitive.literal(&value)?,
                            Node::Union { parts } => {
                                parts.iter().try_fold(Type::empty(), |a, b| a.union(b))?
                            }
                            Node::Intersection { parts } => {
                                parts.iter().try_fold(Type::any(), |a, b| a.meet(b))?
                            }
                            node => Type::from(node),
                        }
                    }
                };
                static_set(dtype, source)
            }
            CheckFieldDestination { explicit } => {
                let (domain, value) = input(0)?;
                if let Some(history) = crate::history::domain(*domain, fetch)? {
                    let Some(names) = explicit else {
                        return Err(
                            "metric publication requires set_default_namespace or with_fields_in"
                                .into(),
                        );
                    };
                    if let Some(name) = names.iter().find(|name| history.fields.contains_key(*name))
                    {
                        return Err(format!("duplicate prepared history field {name}").into());
                    }
                }
                static_set(set_type(value)?, Some(Source::Input(*domain)))
            }
            BaseKeyType => {
                let (domain, receiver) = input(0)?;
                if !matches!(set_type(receiver)?, Type::Base(BaseIdentity::Declared(_)))
                    || !is_base_declaration(*domain, false, fetch)?
                {
                    return Err(invalid_base("key = true requires an independent root dimension"));
                }
                let dtype = set_type(&input(1)?.1)?;
                validate_base_key(&dtype, self.builtins.require("Null")?)?;
                static_set(dtype, None)
            }
            CheckDimensionParent => {
                let mut constraints = Vec::new();
                if let Some((parent, _)) = inputs.first() {
                    // A local chain starts at a root with no inputs or at a
                    // checked base. Neither check grants declaration rights.
                    if !matches!(fetch.read(parent)?.0.operation, CheckDimensionParent) {
                        check_dimension_parent(*parent, fetch)?;
                    }
                    constraints.push(*parent);
                }
                Completed::new(
                    Value::Composition {
                        members: vec![],
                        constraints,
                    },
                    StaticType::Composition(vec![]),
                )
            }
            Dimension { declaration } => {
                let declaration = declaration.clone();
                let dtype = if let Some((parent, value)) = inputs.first() {
                    check_dimension_parent(*parent, fetch)?;
                    Type::subset(declaration, set_type(value)?)
                } else {
                    Type::Base(BaseIdentity::Declared(declaration))
                };
                static_set(dtype.clone(), Some(Source::Nominal { domain: dtype }))
            }
            Member(member) => {
                if member.projection {
                    return self.projection(formula, member, fetch);
                }
                if inputs.len() != 2 {
                    let name = member.name.as_deref().unwrap_or("");
                    return Err(if inputs.len() > 2 {
                        format!("ambiguous metric {name}").into()
                    } else {
                        crate::error::SemanticError::new(
                            crate::error::SemanticErrorKind::MissingMetric,
                            format!("no metric {name}"),
                        )
                        .into()
                    });
                }
                let (receiver_id, receiver) = input(0)?;
                let (selected_id, selected) = input(1)?;
                self.application(receiver_id, receiver, selected_id, selected, fetch)
            }
            NamedValue { key, .. } => {
                if inputs.len() != 1 {
                    return Err(format!("no namespace export {key}").into());
                }
                let (selected, value) = input(0)?;
                if let (Value::Metric(plan), StaticType::Metric(dtype)) =
                    (&value.value, &value.r#type)
                {
                    return Completed::new(
                        Value::Metric(MetricPlan {
                            expression: Expr::Input(selected.clone()),
                            source: Source::Input(selected.clone()),
                            ..plan.clone()
                        }),
                        StaticType::Metric(dtype.clone()),
                    );
                }
                let (Value::Set { source, .. }, StaticType::Set(dtype)) =
                    (&value.value, &value.r#type)
                else {
                    return Err("namespace value reference is not a dimension or metric".into());
                };
                static_set(
                    dtype.clone(),
                    source.as_ref().map(|_| Source::Input(selected.clone())),
                )
            }
            Interface(interface) => {
                let names = &interface.members;
                if inputs.len() != names.len() + 1 {
                    return Err("lookup read has unselected Cell inputs".into());
                }
                let mut members = Vec::new();
                let mut types = Vec::new();
                for (index, name) in names.iter().enumerate() {
                    let name = name.clone();
                    let (id, result) = input(index + 1)?;
                    members.push((name.clone(), id.clone()));
                    types.push((name, result.r#type.clone()));
                }
                Completed::new(
                    Value::Composition {
                        members,
                        constraints: vec![],
                    },
                    StaticType::Composition(types),
                )
            }
            Composition(names) => {
                if names.len() > inputs.len() {
                    return Err("composition missing fields".into());
                }
                let mut members = Vec::new();
                let mut types = Vec::new();
                for (index, name) in names.iter().enumerate() {
                    let name = name.clone();
                    let (id, result) = input(index)?;
                    members.push((name.clone(), id.clone()));
                    types.push((name, result.r#type.clone()));
                }
                Completed::new(
                    Value::Composition {
                        members,
                        constraints: inputs[names.len()..]
                            .iter()
                            .map(|(id, _)| id.clone())
                            .collect(),
                    },
                    StaticType::Composition(types),
                )
            }
            Scope(scope) => Completed::new(Value::Scope(scope.clone()), StaticType::Scope),
            CodeExport(key) => Completed::new(Value::Callable(key.clone()), StaticType::Callable),
            Namespace(name) => {
                Completed::new(Value::Namespace(name.clone()), StaticType::Namespace)
            }
            Literal(value) => {
                let dtype = set_type(&input(0)?.1)?;
                if !crate::membership::accepts(&dtype, value, &self.builtins)? {
                    return Err("literal does not belong to the declared dimension".into());
                }
                let expression = if matches!(value, cell_operation::Datum::Null) {
                    Expr::Node(Box::new(Expression {
                        meta: Metadata::default(),
                        kind: ExpressionKind::Null {},
                    }))
                } else {
                    Expr::Node(Box::new(Expression {
                        meta: Metadata::default(),
                        kind: ExpressionKind::Literal {
                            value: value.clone(),
                        },
                    }))
                };
                Completed::new(Value::Literal { expression }, StaticType::Literal(dtype))
            }
            Unit => {
                let unit = self.builtins.require("Unit")?;
                if let Some((_, declared)) = inputs.first() {
                    if !unit.subtype(&set_type(declared)?)? {
                        return Err("tq.unit does not belong to the declared dimension".into());
                    }
                }
                Completed::new(
                    Value::Literal {
                        expression: Expr::unit(),
                    },
                    StaticType::Literal(unit.clone()),
                )
            }
            TypedLiteral {
                value,
                singleton,
                duration,
            } => {
                let declared = set_type(&input(0)?.1)?;
                let duration_value;
                let value = if *duration {
                    duration_value = cell_operation::Datum::Number(
                        crate::temporal::duration_value(&declared, value)?,
                    );
                    &duration_value
                } else {
                    value
                };
                let (exact, value) =
                    crate::membership::typed_literal(&declared, value, &self.builtins)?;
                let expression = if matches!(value, cell_operation::Datum::Null) {
                    Expr::Node(Box::new(Expression {
                        meta: Metadata::default(),
                        kind: ExpressionKind::Null {},
                    }))
                } else {
                    let literal = |value| {
                        Expr::Node(Box::new(Expression {
                            meta: Metadata::default(),
                            kind: ExpressionKind::Literal { value },
                        }))
                    };
                    if matches!(exact.logical_node(), Some(crate::sets::Node::Literal { primitive, .. }) if *primitive == Type::builtin(super::super::identity::BuiltinKind::Time))
                    {
                        if declared.subtype(self.builtins.require("Day")?)? {
                            let date = value
                                .as_str()
                                .and_then(|value| value.get(..10))
                                .ok_or("invalid UTC date")?;
                            Expr::call("cast_date", vec![literal(date.into())])
                        } else {
                            Expr::call("to_timestamp", vec![literal(value)])
                        }
                    } else {
                        literal(value)
                    }
                };
                let dtype = if exact.tag() != "literal" || *singleton {
                    exact
                } else {
                    declared
                };
                Completed::new(Value::Literal { expression }, StaticType::Literal(dtype))
            }
            SourceField { key, unique, .. } => {
                let (domain_id, domain) = input(0)?;
                let declared = crate::history::unwrapped(*domain_id, fetch)?;
                if let Operation::HistoryBranch(label) = fetch.read(&declared)?.0.operation {
                    if label.is_none() {
                        return Err("history Deleted branch cannot declare properties".into());
                    }
                    if crate::history::structural_role(&key.name) {
                        return Err(format!(
                            "history property conflicts with structural role {}",
                            key.name
                        )
                        .into());
                    }
                }
                if !is_base_declaration(*domain_id, false, fetch)? {
                    return Err(invalid_base("declare requires a declared base dimension"));
                }
                let domain = set_type(domain)?;
                let returns = set_type(&input(1)?.1)?;
                let null = self.builtins.require("Null")?;
                let returns = if let Some(predicate) = formula.source_when() {
                    self.validate_when(&domain, predicate, fetch)?;
                    returns.union(null)?
                } else {
                    returns
                };
                let nullable = !returns.disjoint(null)?;
                let unique = *unique;
                if unique && nullable {
                    return Err("invertible metric cannot return null on its domain".into());
                }
                if unique { validate_inverse_key(&returns, null, &key.name)?; }
                let source = Source::Input(domain_id.clone());
                let expression = Expr::Node(Box::new(Expression {
                    meta: Metadata::default(),
                    kind: ExpressionKind::Field {
                        plan: source.clone(),
                        name: key.name.clone(),
                    },
                }));
                Completed::new(
                    Value::Metric(MetricPlan {
                        shape: crate::model::MetricShape::Scalar,
                        source,
                        expression,
                        properties: Properties { nullable },
                        unique,
                    }),
                    StaticType::Metric(MetricType {
                        domain,
                        result: returns,
                    }),
                )
            }
            Formula { .. } | DisplayFormula | LiftLiteral => {
                let unique = matches!(formula.operation, Formula { unique: true });
                let (domain_id, domain_input) = input(0)?;
                let domain = set_type(domain_input)?;
                // No receiver can apply a metric on a provably empty domain
                // (§7.5), so the declaration would silently vanish.
                if matches!(formula.operation, Formula { .. }) && domain.is_empty()? {
                    return Err(
                        "metric domain is provably empty; no fact can read this metric".into(),
                    );
                }
                let (body_id, body) = input(1)?;
                self.require_public_fact(body_id, body, fetch)?;
                // A body on its own Group/Filter is evaluated at the declared
                // argument through the same composition kernel. Unit bodies
                // are independent values, just like literal constants.
                let mut expression = Expr::Input(body_id.clone());
                let body = if let StaticType::Metric(dtype) = &body.r#type {
                    let unit = self.builtins.require("Unit")?;
                    if !dtype.domain.subtype(unit)? || domain.subtype(unit)? {
                        let applied =
                            self.application(domain_id, domain_input, body_id, body, fetch)?;
                        if let Value::Metric(plan) = &applied.value {
                            expression = plan.expression.clone();
                        }
                        applied
                    } else {
                        let no_key_on_rows = matches!(&body.value, Value::Metric(_))
                            && matches!(
                                source::for_cell(body_id, fetch)?.unfiltered().kind(),
                                Kind::Group { key: None, .. }
                            );
                        if no_key_on_rows && domain.disjoint(unit)? {
                            expression = Expr::Node(Box::new(Expression {
                                meta: Default::default(),
                                kind: ExpressionKind::Null {},
                            }));
                            Completed::new(
                                Value::Literal {
                                    expression: expression.clone(),
                                },
                                StaticType::Literal(self.builtins.require("Null")?.clone()),
                            )?
                        } else if no_key_on_rows {
                            let applied =
                                self.application(domain_id, domain_input, body_id, body, fetch)?;
                            if let Value::Metric(plan) = &applied.value {
                                expression = plan.expression.clone();
                            }
                            applied
                        } else {
                            body.clone()
                        }
                    }
                } else {
                    body.clone()
                };
                let returns = if inputs.len() > 2 {
                    set_type(&input(2)?.1)?
                } else {
                    set_type(&body)?
                };
                let body_type = set_type(&body)?;
                if matches!(formula.operation, DisplayFormula)
                    && (matches!(body.r#type, StaticType::Set(_))
                        || returns
                            .display_formula_kind(self.builtins.get("Day"))?
                            .is_none())
                {
                    return Err("_value requires a formula with one SQL scalar type".into());
                }
                if !body_type.subtype(&returns)? {
                    return Err("metric formula has incompatible result type".into());
                }
                let nullable = !returns.disjoint(self.builtins.require("Null")?)?;
                if unique && nullable {
                    return Err("invertible metric cannot return null on its domain".into());
                }
                if unique { validate_inverse_key(&returns, self.builtins.require("Null")?, "key")?; }
                let unique = unique
                    || (!nullable
                        && matches!(&expression, Expr::Apply { .. })
                        && matches!(&body.value, Value::Metric(plan) if plan.unique));

                // A literal on the universal formal domain has no population.
                // Nominal declarations retain their rows, even with literal bodies.
                let universal = domain.tag() == "any";
                let source = if universal && matches!(&body.value, Value::Literal { .. }) {
                    Source::Unit
                } else {
                    Source::Input(domain_id.clone())
                };
                Completed::new(
                    Value::Metric(MetricPlan {
                        shape: crate::model::MetricShape::Scalar,
                        source,
                        expression,
                        properties: Properties { nullable },
                        unique,
                    }),
                    StaticType::Metric(MetricType {
                        domain,
                        result: returns,
                    }),
                )
            }
            _ => unreachable!(),
        }
    }
}
