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
            CubePopulation { by } => {
                let mut inputs = Vec::new();
                let by = self.argument_recipe(&by, &mut inputs)?;
                self.complete_expression(
                    site,
                    name,
                    CellFormula {
                        operation: Operation::CubePopulation(by),
                        inputs: inputs.into_iter().map(CellInput::Cell).collect(),
                    },
                )
            }
            CubeAxis { value, role } => {
                self.sdk_source(site, name, Operation::CubeAxis(role), value)
            }
            CubeLevel { value } => self.sdk_source(site, name, Operation::CubeLevel, value),
            Defined { value } => self.sdk_source(site, name, Operation::Defined, value),
            Fact { value } => self.sdk_source(site, name, Operation::Fact, value),
            GroupKey { value, index } => {
                self.sdk_source(site, name, Operation::GroupKey(index), value)
            }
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
