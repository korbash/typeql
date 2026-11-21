//! Group keys are declarations on the group population, independent of any measure.
use super::*;
use crate::lua_boundary::{
    CallConstruction, DimensionInput, ExpressionSite, LuaArgument, MetricPublication,
};
use crate::semantic_plan::{
    aggregate,
    values::{StaticType, Value},
    Type,
};
use crate::storage::CellInput;

impl Graph {
    pub(super) fn complete_call(
        &mut self,
        syntax: &CallConstruction,
        recipe: CellFormula,
    ) -> Result<()> {
        let group_by = match &recipe.operation {
            Operation::Call { method, .. }
                if matches!(method.evaluator(), crate::operations::Evaluation::Aggregate) =>
            {
                syntax
                    .arguments
                    .first()
                    .and_then(|options| options.entries())
                    .and_then(|options| options.get(&cell_operation::TableKey::Name("by".into())))
                    .filter(|by| by.entries().is_some_and(|keys| !keys.is_empty()))
            }
            _ => None,
        };
        self.complete_expression(&syntax.site, "", recipe)?;
        if let (Some(by), Some(location)) = (group_by, &syntax.site.location) {
            let population = self.group_population(by)?;
            let namespace = self.default_metric_namespace(
                syntax.access_path.as_deref().unwrap_or(&location.path),
            )?;
            self.publish_group_keys(&syntax.site, population, &namespace)?;
        }
        Ok(())
    }

    pub(super) fn group_population(&self, by: &LuaArgument) -> Result<CellId> {
        let mut inputs = Vec::new();
        let by = self.argument_recipe(by, &mut inputs)?;
        complete(CellFormula {
            operation: Operation::GroupPopulation(by),
            inputs: inputs.into_iter().map(CellInput::Cell).collect(),
        })
    }

    pub(super) fn publish_group_keys(
        &mut self,
        site: &ExpressionSite,
        population: CellId,
        namespace: &str,
    ) -> Result<()> {
        let Some(location) = &site.location else {
            return Ok(());
        };
        let (formula, result) = crate::context::with(|c| {
            Ok::<_, CoreError>((
                c.store
                    .cell_formula(&population)?
                    .ok_or("missing group population")?,
                c.store.cell_result_required(&population)?,
            ))
        })?;
        let Operation::GroupPopulation(by) = formula.operation else {
            return Err("expected a group population".into());
        };
        let group = aggregate::arguments(Some(&by))?;
        let cube = matches!(result.r#type, StaticType::Set(Type::Cube(_)))
            || matches!(result.value, Value::Error(_))
                && crate::context::with(|c| {
                    for input in &formula.inputs {
                        if let CellInput::Cell(cell) = input {
                            if c.store.cell_formula(cell)?.is_some_and(|formula| {
                                matches!(
                                    formula.operation,
                                    Operation::Call {
                                        method: cell_operation::Method::Cube,
                                        ..
                                    }
                                )
                            }) {
                                return Ok::<_, CoreError>(true);
                            }
                        }
                    }
                    Ok(false)
                })?;
        let level = (cube && !group.iter().any(|(role, _)| *role == "level"))
            .then_some(("level", Operation::CubeLevel));
        let projections = group
            .into_iter()
            .map(|(role, _)| (role, Operation::GroupKey(role.into())));
        for (name, projection) in projections.chain(level) {
            self.publish_group_projection(
                MetricPublication {
                    reference: format!("{}:axis:{name}", site.reference),
                    namespace: Some(namespace.into()),
                    access_path: None,
                    name: name.into(),
                    domain: DimensionInput::Cell { cell: population },
                    doc: None,
                    location: location.clone(),
                },
                projection,
            )?;
        }
        Ok(())
    }
}
