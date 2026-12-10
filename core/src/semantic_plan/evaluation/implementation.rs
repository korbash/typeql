//! Typed parameters of explicit implementations. Physical addresses never enter
//! these formulas or the logical declaration/type graph.
use super::*;
use crate::formula::ExpressionKind;
impl Evaluator {
    pub(super) fn implementation(
        &mut self,
        formula: &CellFormula,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Completed> {
        if matches!(&formula.operation, Operation::ImplementationRecovery { .. }) {
            let constraints = formula.inputs.iter().filter_map(|input| match input {
                CellInput::Cell(cell) => Some(*cell),
                CellInput::Name(_) => None,
            });
            return Completed::new(
                Value::Composition {
                    members: vec![],
                    constraints: constraints.collect(),
                },
                StaticType::Composition(vec![]),
            );
        }
        let input = |index: usize,
                     fetch: &mut dyn crate::storage::ReadCells|
         -> Result<(CellId, Completed)> {
            let Some(CellInput::Cell(cell)) = formula.inputs.get(index) else {
                return Err("implementation parameter is missing its typed input".into());
            };
            let (formula, value) = fetch.read(cell)?;
            value.validate_inputs(&formula)?;
            Ok((cell.clone(), value))
        };
        if let Operation::ImplementationRepresentation {
            table, key, catalog_rows, ..
        } = &formula.operation
        {
            let (_, selection) = input(0, fetch)?;
            let Value::Composition { members, .. } = &selection.value else {
                return match selection.value {
                    Value::Error(cause) => Err(cause.into()),
                    _ => Err("table has no column formulas".into()),
                };
            };
            let (domain_cell, domain) = input(1, fetch)?;
            let StaticType::Set(stored) = &domain.r#type else {
                return match domain.value {
                    Value::Error(cause) => Err(cause.into()),
                    _ => Err("materialized_as expects a dimension".into()),
                };
            };
            // `t:row` and the full bindings (semantics §5.3).
            let composition = |index: usize, fetch: &mut dyn crate::storage::ReadCells| -> Result<Vec<(String, CellId)>> {
                if formula.inputs.get(index).is_none() {
                    return Ok(Vec::new());
                }
                match input(index, fetch)?.1.value {
                    Value::Composition { members, .. } => Ok(members),
                    Value::Error(cause) => Err(cause.into()),
                    _ => Err(crate::CoreError::Internal("table row parameter is not a composition".into())),
                }
            };
            let mut declared = BTreeMap::new();
            let row_cells = composition(2, fetch)?;
            for (name, cell) in row_cells.clone() {
                let (_, value) = fetch.read(&cell)?;
                match (value.value, value.r#type) {
                    (_, StaticType::Metric(dtype)) => {
                        declared.insert(name, dtype.result);
                    }
                    (Value::Error(cause), _) => return Err(cause.into()),
                    _ => return Err(format!("t:row: колонка {name} не объявлена").into()),
                }
            }
            let slots = composition(3, fetch)?;
            let mut types = BTreeMap::new();
            for (name, cell) in members {
                if types.contains_key(name) {
                    return Err(format!("ambiguous metric {name} in physical contract").into());
                }
                let (_, value) = fetch.read(cell)?;
                let StaticType::Metric(dtype) = value.r#type else {
                    // A failed column definition reports its own cause.
                    if let Value::Error(cause) = value.value {
                        return Err(cause.into());
                    }
                    return Err(format!(
                        "колонка {name} должна быть формулой над фактом хранимого множества"
                    )
                    .into());
                };
                if !stored.subtype(&dtype.domain)? {
                    return Err(format!(
                        "колонка {name} должна быть формулой над фактом хранимого множества"
                    )
                    .into());
                }
                crate::storage::bindings::validate_direct_column_type(name, &dtype.result)?;
                // A column of `t:row` bound directly: its physical type lies
                // in the type of the formula, NULL included.
                if let Some(physical) = declared.get(name) {
                    if !physical.subtype(&dtype.result)? {
                        return Err(format!(
                            "колонка {name} объявлена в t:row как {}, а формула имеет тип {}: значение колонки в тип формулы не укладывается; запишите t[выражение] = формула",
                            physical.presentation()?, dtype.result.presentation()?
                        )
                        .into());
                    }
                }
                types.insert(name.clone(), dtype.result);
            }
            for (label, expression) in &slots {
                let result = &types[label];
                row_expression(expression, &domain_cell, &declared, fetch)?;
                let (_, value) = fetch.read(expression)?;
                let computed = match (value.value, value.r#type) {
                    (_, StaticType::Metric(dtype)) => dtype.result,
                    (_, StaticType::Literal(dtype)) => dtype,
                    (Value::Error(cause), _) => return Err(cause.into()),
                    _ => return Err("t[выражение]: выражение должно быть скалярным значением над row".into()),
                };
                if !computed.subtype(result)? {
                    return Err(format!(
                        "t[выражение] = формула: выражение имеет тип {}, а формула — {}; значение выражения в тип формулы не укладывается",
                        computed.presentation()?, result.presentation()?
                    )
                    .into());
                }
            }
            // An expression binding gives no row key (semantics §5.4); a
            // column of `t:row` may be named by the explicit key.
            let members = &crate::storage::bindings::key_columns(members, &row_cells, &slots);
            if let Some(rows) = catalog_rows {
                self.validate_catalog_rows(rows, members, &types, fetch)?;
            }
            // Every table representation has a row key (semantics §5.4).
            crate::storage::bindings::infer_row_key(
                table.as_deref(),
                &domain_cell,
                &domain,
                members,
                key.as_deref(),
                fetch,
            )?;
            return Completed::new(
                Value::Composition {
                    members: vec![],
                    constraints: vec![],
                },
                StaticType::Composition(vec![]),
            );
        }
        let (domain_id, domain) = input(0, fetch)?;
        let StaticType::Set(domain) = domain.r#type else {
            return Err("implementation read requires a represented dimension".into());
        };
        if let Operation::ImplementationRead(binding) = &formula.operation {
            let binding = binding.clone();
            return Completed::new(
                Value::Set {
                    plan: super::super::values::SetPlan::Static(domain.clone()),
                    source: Some(Source::Read { binding }),
                },
                StaticType::Set(domain),
            );
        }
        let (_, selection) = input(1, fetch)?;
        let Value::Composition { members, .. } = selection.value else {
            return Err("stored column needs its representation view".into());
        };
        let Operation::ImplementationColumn(name) = &formula.operation else {
            unreachable!()
        };
        // A column of `t:row` has its declared physical type (input 2).
        let mut physical = None;
        if let Some(CellInput::Cell(row)) = formula.inputs.get(2) {
            let (_, row) = fetch.read(row)?;
            if let Value::Composition { members: declared, .. } = row.value {
                if let Some((_, column)) = declared.iter().find(|(column, _)| column == name) {
                    let (_, column) = fetch.read(column)?;
                    match (column.value, column.r#type) {
                        (Value::Metric(plan), StaticType::Metric(dtype)) => physical = Some((plan, dtype)),
                        (Value::Error(cause), _) => return Err(cause.into()),
                        _ => return Err("t:row column must be a typed column".into()),
                    }
                }
            }
        }
        let represented = members.iter().find(|(column, _)| column == name);
        let (plan, dtype) = match (represented, physical) {
            (Some(represented), physical) => {
                let (_, represented) = fetch.read(&represented.1)?;
                let (plan, dtype) = match (represented.value, represented.r#type) {
                    (Value::Metric(plan), StaticType::Metric(dtype)) => (plan, dtype),
                    // A failed column definition reports its own cause.
                    (Value::Error(cause), _) => return Err(cause.into()),
                    _ => return Err("stored column must represent a metric".into()),
                };
                match physical {
                    // The declared type lies in the formula's type (checked
                    // by the representation): it is the more precise one.
                    Some((declared, physical)) => (
                        MetricPlan { properties: declared.properties, ..plan },
                        MetricType { result: physical.result, ..dtype },
                    ),
                    None => (plan, dtype),
                }
            }
            (None, Some(physical)) => physical,
            (None, None) => return Err("stored column is absent from the current representation view".into()),
        };
        crate::storage::bindings::validate_direct_column_type(name, &dtype.result)?;
        let source = Source::Input(domain_id);
        let expression = Expr::Node(Box::new(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Field {
                plan: source.clone(),
                name: name.clone(),
            },
        }));
        Completed::new(
            Value::Metric(MetricPlan {
                shape: plan.shape,
                source,

                expression,
                properties: plan.properties,
                unique: plan.unique,
            }),
            StaticType::Metric(MetricType {
                domain,
                result: dtype.result,
            }),
        )
    }

    /// Validate finite rows as part of the representation recipe so column
    /// types can be resolved during saved recomputation.
    fn validate_catalog_rows(
        &self,
        rows: &[BTreeMap<String, crate::datum::Datum>],
        members: &[(String, CellId)],
        types: &BTreeMap<String, Type>,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<()> {
        for row in rows {
            for name in row.keys() {
                if !types.contains_key(name) {
                    return Err(format!("catalog record names no column {name}").into());
                }
            }
            for (name, dtype) in types {
                let value = row.get(name).cloned().unwrap_or_default();
                if !crate::membership::accepts(dtype, &value, &self.builtins)? {
                    return Err(format!("catalog value does not belong to column {name}").into());
                }
            }
        }
        // A declared inverse for a catalog column promises distinct literals.
        for (name, cell) in members {
            let crate::recoverability::Term::Leaf(leaf) = crate::recoverability::term(cell, fetch)?
            else {
                continue;
            };
            let (formula, value) = fetch.read(&leaf)?;
            let (Operation::SourceField { key, .. }, StaticType::Metric(dtype)) =
                (formula.operation, value.r#type)
            else {
                continue;
            };
            if crate::invertibility::invertibility(&leaf, fetch)?.is_none() {
                continue;
            }
            let mut seen = Vec::new();
            for row in rows {
                let Some(value) = row.get(name).filter(|value| !value.is_null()) else {
                    continue;
                };
                if seen.contains(&value) {
                    let metric = format!("{}.{}", dtype.domain.presentation()?, key.name);
                    return Err(format!(
                        "значение {value} колонки {name} повторяется в записях каталога, а {metric} объявлена inverse = true"
                    )
                    .into());
                }
                seen.push(value);
            }
        }
        Ok(())
    }
}

/// An expression over the row of a full binding reads only `row.COL` of this
/// table, literals and scalar operations (semantics §5.3): no metric of a
/// fact, relation, aggregate, image or window.
fn row_expression(
    cell: &CellId,
    domain: &CellId,
    declared: &BTreeMap<String, crate::semantic_plan::Type>,
    fetch: &mut dyn crate::storage::ReadCells,
) -> Result<()> {
    use crate::operations::Evaluation;
    // The receiver of a `case` over the stored set.
    if cell == domain {
        return Ok(());
    }
    let (formula, _) = fetch.read(cell)?;
    match &formula.operation {
        Operation::RowColumn(name) => {
            if formula.inputs.first() != Some(&CellInput::Cell(*domain)) || !declared.contains_key(name) {
                return Err(format!("row.{name}: колонка не объявлена в t:row этой таблицы").into());
            }
            return Ok(());
        }
        Operation::Literal(_) | Operation::TypedLiteral { .. } | Operation::LiftLiteral => return Ok(()),
        Operation::Binary { .. }
        | Operation::Unary(_)
        | Operation::Case
        | Operation::Refine(_)
        | Operation::Product { .. } => {}
        Operation::Call { method, .. }
            if matches!(method.evaluator(), Evaluation::Basic(_) | Evaluation::Membership) => {}
        operation => {
            return Err(format!(
                "t[выражение]: в построчном выражении допустимы только колонки row, литералы и скалярные операции; {} недопустимо (соединения, переходы по связям, агрегаты, образы и окна читают другие строки)",
                operation_name(operation)
            )
            .into())
        }
    }
    for input in &formula.inputs {
        match input {
            CellInput::Cell(input) => row_expression(input, domain, declared, fetch)?,
            CellInput::Name(_) => {
                return Err("t[выражение]: построчное выражение не читает опубликованные имена; только колонки row и литералы".into())
            }
        }
    }
    Ok(())
}

fn operation_name(operation: &Operation) -> String {
    match operation {
        Operation::Call { method, .. } => format!("{method:?}"),
        Operation::Member(_) => "чтение метрики".into(),
        other => format!("{other:?}").split(['{', '(', ' ']).next().unwrap_or_default().to_owned(),
    }
}
