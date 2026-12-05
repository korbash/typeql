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
                types.insert(name.clone(), dtype.result);
            }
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
        let represented = members
            .iter()
            .find(|(column, _)| column == name)
            .ok_or("stored column is absent from the current representation view")?;
        let (_, represented) = fetch.read(&represented.1)?;
        let (plan, dtype) = match (represented.value, represented.r#type) {
            (Value::Metric(plan), StaticType::Metric(dtype)) => (plan, dtype),
            // A failed column definition reports its own cause.
            (Value::Error(cause), _) => return Err(cause.into()),
            _ => return Err("stored column must represent a metric".into()),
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
