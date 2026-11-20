//! SDK combinators resolve their symbolic inputs in the same executor as calls.
use super::*;
use crate::lua_boundary::{
    DimensionInput, DisplayScope, ExpressionSite, ProductComponent, ScalarSyntax, SdkConstruction, SdkOperator,
};
use crate::storage::CellInput;

impl Graph {
    pub(in crate::module_graph) fn sdk(&mut self, syntax: SdkConstruction, foreign: bool) -> Result<()> {
        let SdkConstruction { site, scope, operation } = syntax;
        let name = operation.name();
        if foreign { return self.constructor_error(&site, name, "value belongs to another project".into()); }
        match self.sdk_operation(&site, &scope, operation, name) {
            Err(CoreError::Invalid(cause)) => self.constructor_error(&site, name, cause),
            result => result,
        }
    }

    fn sdk_operation(&mut self, site: &ExpressionSite, scope: &DisplayScope, operation: SdkOperator, name: &str) -> Result<()> {
        use SdkOperator::*;
        match operation {
            BindingSource { domain, storage } => self.binding_source(site, domain, storage, scope),
            BindingCatalog { domain, rows, label } => self.binding_catalog(site, domain, rows, label, scope),
            BindingRead { source } => self.binding_read(site, source),
            BindingFrom { target, target_scope, decoded, decoded_scope, sources, identity } =>
                self.binding_from(target, &target_scope, decoded, &decoded_scope, sources, identity),
            Literal { value } | Duration { value } => self.sdk_literal(site, name, value),
            OneOf { alternatives } => self.logical_union(site, name, alternatives),
            Pair { values, named } | Tuple { values, named } => self.sdk_product(site, name, values, named),
            CubePopulation { by } => {
                let mut inputs = Vec::new();
                let by = self.argument_recipe(&by, &mut inputs)?;
                self.complete_expression(site, name, CellFormula {
                    operation: "cube-population".into(), inputs: inputs.into_iter().map(CellInput::Cell).collect(),
                    literals: json!({"by":by}),
                })
            }
            CubeAxis { value, role } => self.sdk_source(site, name, "cube-axis", value, json!(role)),
            CubeLevel { value } => self.sdk_source(site, name, "cube-level", value, Value::Null),
            Defined { value } | Fact { value } | Witness { value } => self.sdk_source(site, name, name, value, Value::Null),
        }
    }

    fn sdk_source(&mut self, site: &ExpressionSite, name: &str, operation: &str, input: DimensionInput, literals: Value) -> Result<()> {
        self.complete_expression(site, name, CellFormula {
            operation: operation.into(), inputs: vec![CellInput::Cell(self.syntax_cell(input)?)], literals,
        })
    }

    fn sdk_product(&mut self, site: &ExpressionSite, name: &str, mut values: Vec<ProductComponent>, named: bool) -> Result<()> {
        if named { values.sort_by(|left, right| left.name.cmp(&right.name)); }
        let mut inputs = Vec::new();
        let mut components = Vec::new();
        for value in values {
            let mut component = json!({"value":self.argument_recipe(&value.value, &mut inputs)?});
            if let Some(name) = value.name { component["name"] = json!(name); }
            components.push(component);
        }
        self.complete_expression(site, name, CellFormula {
            operation: name.into(), inputs: inputs.into_iter().map(CellInput::Cell).collect(),
            literals: json!({"named":named,"values":components}),
        })
    }

    fn sdk_literal(&mut self, site: &ExpressionSite, name: &str, value: ScalarSyntax) -> Result<()> {
        let literal = self.literal_cell(&value, false)?;
        self.complete_expression(site, name, CellFormula {
            operation: "formula".into(), inputs: vec![CellInput::Cell(type_cell_for(&crate::semantic_plan::Type::any(), &mut complete)?), CellInput::Cell(literal)], literals: Value::Null,
        })
    }

}
