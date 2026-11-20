//! Member access is lowered by the saved selector. Method addresses refer to
//! the receiver cell until a call records its arguments.
use super::*;
use crate::lua_boundary::MemberConstruction;
use crate::model::MetricShape;
use crate::semantic_plan::values::{is_parameter, StaticType, Value as CellValue};
use crate::storage::CellInput;

impl Graph {
    pub(in crate::module_graph) fn member(&mut self, mut record: MemberConstruction) -> Result<()> {
        match self.member_at(&mut record) {
            Err(error) if !error.invalidates_command() => {
                self.constructor_error(&record.site, &record.name, error.to_string())
            }
            result => result,
        }
    }

    fn member_at(&mut self, record: &mut MemberConstruction) -> Result<()> {
        if let crate::lua_boundary::DimensionInput::Address(address) = &record.receiver {
            if let Some(AddressValue::Access { name, .. }) = self.values.get(address) {
                record.access = Some(name.clone());
            }
        }
        let receiver = self.syntax_cell(record.receiver.clone())?;
        let fetch = |cell: &CellId| {
            crate::context::with(|c| {
                Ok((
                    c.store
                        .cell_formula(cell)?
                        .ok_or("missing receiver formula")?,
                    c.store.cell_result_required(cell)?,
                ))
            })
        };
        let (_, completed) = fetch(&receiver)?;
        let name = &record.name;
        if matches!(completed.value, CellValue::Error(_)) {
            let formula = CellFormula {
                operation: Operation::Member(cell_operation::Member {
                    name: Some(name.clone()),
                    ..Default::default()
                }),
                inputs: vec![CellInput::Cell(receiver)],
            };
            return self.complete_expression(&record.site, name, formula);
        }
        if record.access.is_none() && matches!(name.as_str(), "fields" | "ops") {
            self.values.insert(
                record.site.reference.clone(),
                AddressValue::Access {
                    receiver,
                    name: name.clone(),
                },
            );
            return Ok(());
        }
        let invertible = matches!(&completed.value, CellValue::Metric(plan) if plan.unique);
        let method = cell_operation::Method::from_name(name);
        let parameter_contains =
            method == Some(cell_operation::Method::Contains) && is_parameter(&receiver, fetch)?;
        let forced_method = method == Some(cell_operation::Method::Inverse) && invertible
            || parameter_contains
            || record.access.as_deref() == Some("ops");
        let selection = if forced_method {
            None
        } else {
            Some(
                self.lookup_decision_for(
                    Some(name),
                    &record.scope,
                    record
                        .site
                        .location
                        .as_ref()
                        .map(|location| location.path.as_str()),
                    &receiver,
                    false,
                )?,
            )
        };
        if let Some(decision) = selection.as_ref() {
            if decision.formula.operation.is_projection()
                || decision.formula.operation.condition().is_some()
                || matches!(&decision.response, crate::dimensions::Ranking::Lookup(candidates) if !candidates.is_empty())
            {
                return self.complete_expression(&record.site, name, decision.formula.clone());
            }
        }
        if record.access.as_deref() != Some("fields")
            && (parameter_contains || self.has_method(name, &completed)?)
        {
            let method = method.ok_or_else(|| {
                CoreError::Internal(format!("public method {name} has no saved operation"))
            })?;
            self.values.insert(
                record.site.reference.clone(),
                AddressValue::Method { receiver, method },
            );
            return Ok(());
        }
        match selection {
            Some(decision) => self.complete_expression(&record.site, name, decision.formula),
            None => Err(format!("no metric or operation {name} in scope").into()),
        }
    }

    fn has_method(
        &self,
        name: &str,
        receiver: &crate::semantic_plan::values::Completed,
    ) -> Result<bool> {
        let (dtype, shape, invertible, dimension) = match (&receiver.r#type, &receiver.value) {
            (StaticType::Set(dtype), _) => (dtype, MetricShape::Scalar, false, true),
            (StaticType::Metric(dtype), CellValue::Metric(plan)) => {
                (&dtype.result, plan.shape, plan.unique, false)
            }
            _ => return Ok(false),
        };
        let kind =
            crate::context::with(|c| crate::read_model::editor_storage_kind(&c.store, dtype))?;
        let mut groups = crate::semantics::storage_capabilities(dtype, &kind);
        if invertible {
            groups.push("typeql.invertible".into());
        }
        let shape = if kind == "record" && dimension {
            MetricShape::Row
        } else {
            shape
        };
        if shape == MetricShape::Row {
            for group in ["typeql.record", "typeql.row_transform"] {
                if !groups.iter().any(|value| value == group) {
                    groups.push(group.into());
                }
            }
        }
        let temporal = if dimension {
            None
        } else {
            self.with_builtin_types(|types| {
                Ok(crate::temporal::info(dtype, types)?.map(|info| info.kind))
            })?
        };
        Ok(crate::operations::Methods {
            groups: &groups,
            shape,
            storage: &kind,
            dimension,
            temporal,
        }
        .includes(name))
    }
}
