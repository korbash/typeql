//! Member access is lowered by the saved selector. Method addresses refer to
//! the receiver cell until a call records its arguments.
use super::*;
use crate::lua_boundary::MemberConstruction;
use crate::semantic_plan::values::{is_parameter, StaticType, Value as CellValue};
use crate::model::MetricShape;
use crate::storage::CellInput;

impl Graph {
    pub(in crate::module_graph) fn member(&mut self, mut record: MemberConstruction, foreign: bool) -> Result<()> {
        let result = if foreign {
            Err("value belongs to another project".into())
        } else {
            self.member_at(&mut record)
        };
        match result {
            Err(CoreError::Invalid(cause)) => self.constructor_error(&record.site, &record.name, cause),
            result => result,
        }
    }

    fn member_at(&mut self, record: &mut MemberConstruction) -> Result<()> {
        if let crate::lua_boundary::DimensionInput::Address(address) = &record.receiver {
            if let Some(AddressValue::Access { name, .. }) = self.values.get(address) {
                record.access = Some(name.clone());
            }
        }
        let receiver = self.formula_operand(record.receiver.clone())?;
        let fetch = |cell: &CellId| crate::context::with(|c| {
            Ok((c.store.cell_formula(cell)?.ok_or("missing receiver formula")?, c.store.cell_result_required(cell)?))
        });
        let (_, completed) = fetch(&receiver)?;
        let name = &record.name;
        if matches!(completed.value, CellValue::Error(_)) {
            let formula = CellFormula {
                operation: "member".into(),
                inputs: vec![CellInput::Cell(receiver)],
                literals: json!({"lookup":{"name":name,"candidates":[]}}),
            };
            return self.complete_expression(&record.site, name, formula);
        }
        if record.access.is_none() && matches!(name.as_str(), "fields" | "ops") {
            self.values.insert(record.site.reference.clone(), AddressValue::Access { receiver, name: name.clone() });
            return Ok(());
        }
        let invertible = matches!(&completed.value, CellValue::Metric(plan) if plan.unique);
        let parameter_contains = name == "contains" && is_parameter(&receiver, fetch)?;
        let forced_method = name == "inverse" && invertible || parameter_contains || record.access.as_deref() == Some("ops");
        let selection = if forced_method { None } else { Some(self.lookup_decision_for(
            Some(name), &record.scope, record.site.location.as_ref().map(|location| location.path.as_str()), &receiver, None,
        )?) };
        if let Some(decision) = selection.as_ref() {
            if decision.formula.literals["projection"] == true || decision.formula.literals["lookup"]["condition"].is_object()
                || matches!(&decision.response, crate::dimensions::Ranking::Lookup(candidates) if !candidates.is_empty())
            {
                return self.complete_expression(&record.site, name, decision.formula.clone());
            }
        }
        if record.access.as_deref() != Some("fields") && (parameter_contains || self.has_method(name, &completed)?) {
            self.values.insert(record.site.reference.clone(), AddressValue::Method { receiver, name: name.clone() });
            return Ok(());
        }
        match selection {
            Some(decision) => self.complete_expression(&record.site, name, decision.formula),
            None => Err(format!("no metric or operation {name} in scope").into()),
        }
    }

    fn has_method(&self, name: &str, receiver: &crate::semantic_plan::values::Completed) -> Result<bool> {
        let (dtype, shape, invertible, dimension) = match (&receiver.r#type, &receiver.value) {
            (StaticType::Set(dtype), _) => (dtype, MetricShape::Scalar, false, true),
            (StaticType::Metric(dtype), CellValue::Metric(plan)) => (&dtype.result, plan.shape, plan.unique, false),
            _ => return Ok(false),
        };
        let kind = crate::context::with(|c| crate::read_model::editor_storage_kind(&c.store, dtype))?;
        let mut groups = crate::semantics::storage_capabilities(dtype, &kind);
        if invertible { groups.push("typeql.invertible".into()); }
        let shape = if kind == "record" && dimension { MetricShape::Row } else { shape };
        if shape == MetricShape::Row {
            for group in ["typeql.record", "typeql.row_transform"] {
                if !groups.iter().any(|value| value == group) { groups.push(group.into()); }
            }
        }
        let temporal = if dimension { None } else {
            let mut request = self.semantics()?;
            request["method"] = json!("temporal_info");
            request["left"] = json!(dtype.wire_key()?);
            Some(crate::set_requests::evaluate(&request)?["value"]["kind"].clone())
        };
        let available = crate::operations::evaluate(&json!({
            "method":"interface", "groups":groups, "kind":kind, "shape":shape,
            "dimension_kind":if dimension { "dimension" } else { "expression" }, "temporal_kind":temporal,
        }))?;
        Ok(["functions", "common_functions"].iter().flat_map(|key| available[key].as_array().into_iter().flatten())
            .any(|operation| operation["kind"] != "operator" && operation["name"] == name))
    }
}
