//! SDK combinators resolve their symbolic inputs in the same executor as calls.
use super::*;
use crate::lua_boundary::{
    DimensionInput, DisplayScope, ExpressionSite, ProductComponent, ScalarSyntax, SdkConstruction,
    SdkOperator,
};
use crate::storage::CellInput;

impl Graph {
    pub(in crate::module_graph) fn sdk(&mut self, syntax: SdkConstruction) -> Result<()> {
        let SdkConstruction {
            site,
            scope,
            operation,
        } = syntax;
        let name = operation.name();
        match self.sdk_operation(&site, &scope, operation, name) {
            Err(error) if !error.invalidates_command() => {
                self.constructor_error(&site, name, error.to_string())
            }
            result => result,
        }
    }

    fn sdk_operation(
        &mut self,
        site: &ExpressionSite,
        scope: &DisplayScope,
        operation: SdkOperator,
        name: &str,
    ) -> Result<()> {
        use SdkOperator::*;
        match operation {
            BindingSource { domain, storage } => self.binding_source(site, domain, storage, scope),
            BindingCatalog {
                domain,
                rows,
                label,
            } => self.binding_catalog(site, domain, rows, label, scope),
            BindingRead { source } => self.binding_read(site, source),
            BindingFrom {
                target,
                target_scope,
                decoded,
                decoded_scope,
                sources,
                identity,
            } => self.binding_from(
                target,
                &target_scope,
                decoded,
                &decoded_scope,
                sources,
                identity,
            ),
            Literal { value } | Duration { value } => self.sdk_literal(site, name, value),
            OneOf { alternatives } => self.logical_union(site, name, alternatives),
            Pair { values, named } => self.sdk_product(site, name, values, true, named),
            Tuple { values, named } => self.sdk_product(site, name, values, false, named),
            CubePopulation { by, namespace } => {
                let population = self.group_population(&by)?;
                let result = crate::context::with(|c| c.store.cell_result_required(&population))?;
                if let crate::semantic_plan::values::Value::Error(error) = result.value {
                    return Err(error.into());
                }
                if !matches!(
                    result.r#type,
                    crate::semantic_plan::values::StaticType::Set(
                        crate::semantic_plan::Type::Cube(_)
                    )
                ) {
                    return Err("cube requires at least one rollable role".into());
                }
                self.publish_group_keys(site, population, &namespace)?;
                self.values
                    .insert(site.reference.clone(), AddressValue::Cell(population));
                Ok(())
            }
            Image { value, names, argument_count } => {
                self.image(site, value, names, argument_count)
            }
            UnpublishedDimension => Err("local dimension must be exported before its references can be resolved".into()),
            NamedProduct { value } => self.named_product(site, value),
            WithFieldsIn { namespace, fields } => self.field_destination(site, namespace, fields),
            PrepareField { domain, name, value, qualified, construction } => {
                self.prepare_field(site, domain, name, value, qualified, construction)
            }
            Defined { value } => self.sdk_source(site, name, Operation::Defined, value),
            Witness { value } => self.sdk_source(site, name, Operation::Witness, value),
        }
    }

    fn sdk_source(
        &mut self,
        site: &ExpressionSite,
        name: &str,
        operation: Operation,
        input: DimensionInput,
    ) -> Result<()> {
        self.complete_expression(
            site,
            name,
            CellFormula {
                operation,
                inputs: vec![CellInput::Cell(self.syntax_cell(input)?)],
            },
        )
    }

    fn sdk_product(
        &mut self,
        site: &ExpressionSite,
        name: &str,
        mut values: Vec<ProductComponent>,
        pair: bool,
        named: bool,
    ) -> Result<()> {
        if named {
            values.sort_by(|left, right| left.name.cmp(&right.name));
        }
        let mut inputs = Vec::new();
        let mut components = Vec::new();
        for value in values {
            components.push(cell_operation::Component {
                name: value.name,
                value: self.argument_recipe(&value.value, &mut inputs)?,
            });
        }
        self.complete_expression(
            site,
            name,
            CellFormula {
                operation: Operation::Product {
                    pair,
                    named,
                    fields: components,
                },
                inputs: inputs.into_iter().map(CellInput::Cell).collect(),
            },
        )
    }

    fn sdk_literal(
        &mut self,
        site: &ExpressionSite,
        name: &str,
        value: ScalarSyntax,
    ) -> Result<()> {
        let literal = self.literal_cell(&value, false)?;
        self.complete_expression(
            site,
            name,
            CellFormula {
                operation: Operation::LiftLiteral,
                inputs: vec![
                    CellInput::Cell(type_cell_for(
                        &crate::semantic_plan::Type::any(),
                        &mut complete,
                    )?),
                    CellInput::Cell(literal),
                ],
            },
        )
    }
}
