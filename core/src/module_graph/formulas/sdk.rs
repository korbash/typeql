//! SDK combinators resolve their symbolic inputs in the same executor as calls.
use super::rows::RowOutput;
use super::*;
use crate::lua_boundary::{
    CallConstruction, DimensionInput, DisplayScope, ExpressionSite, LuaArgument, LuaDatum,
    ProductComponent, ScalarSyntax, SdkConstruction, SdkOperator, SetSourceDeclaration, SetSourceLabel, SetSourceMetadata,
};
use crate::storage::CellInput;

impl Graph {
    pub(super) fn keys_call(
        &mut self,
        syntax: &CallConstruction,
        receiver: &Expression,
        arguments: &[&LuaArgument],
        recipe: &CellFormula,
    ) -> Result<()> {
        let parent = crate::catalog::metric_data(receiver.raw)?;
        let mut source =
            crate::context::with(|c| c.catalog.borrow().sources.expand(parent.source_id))?;
        let names = arguments
            .first()
            .and_then(|value| value.entries())
            .ok_or("keys expects a map of names to 1-based group key positions")?
            .iter()
            .map(|(name, value)| {
                Ok(crate::metrics::GroupKeyName {
                    name: name
                        .strip_prefix("s:")
                        .ok_or("invalid group key name")?
                        .into(),
                    index: value.scalar().and_then(|value| value.datum().as_f64()).unwrap_or(f64::NAN),
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let fields = parent
            .fields
            .iter()
            .map(|(name, id)| {
                Ok((
                    name.clone(),
                    json!(crate::catalog::metric_data(*id)?.expression),
                ))
            })
            .collect::<Result<serde_json::Map<_, _>>>()?;
        let key_names = crate::metrics::group_keys(
            &source,
            source["dimensions"]
                .as_array()
                .ok_or("missing group dimensions")?,
            &names,
            &fields,
            source["key_names"].as_object().cloned().unwrap_or_default(),
        )?;
        source["key_names"] = json!(key_names);
        let source_id = crate::context::with(|c| c.catalog.borrow_mut().sources.register(&source))?;
        let mut changes = json!({"source":{"source_id":source_id}});
        let mut fields = Vec::new();
        let mut values = BTreeMap::new();
        let mut ordered = Vec::new();
        let mut semantic = BTreeMap::new();
        for id in &parent.ordered_fields {
            let child = crate::catalog::metric_data(*id)?;
            let raw = self.clone_formula(*id, &child.returns, &changes)?;
            let name = child.name.clone().ok_or("unnamed group field")?;
            fields.push((name.clone(), raw, child.returns.clone(), json!(child.doc)));
            values.insert(name, raw);
            ordered.push(raw);
        }
        for (name, id) in &parent.semantic_fields {
            let child = crate::catalog::metric_data(*id)?;
            semantic.insert(
                name.clone(),
                self.clone_formula(*id, &child.returns, &changes)?,
            );
        }
        changes["fields"] = json!(values);
        changes["ordered_fields"] = json!(ordered);
        changes["semantic_fields"] = json!(semantic);
        let raw = self.clone_formula(receiver.raw, &parent.returns, &changes)?;
        if parent.shape == crate::catalog::MetricShape::Row && receiver.dimension {
            let formula = CellFormula {
                operation: "keys".into(),
                inputs: recipe.inputs.clone(),
                literals: recipe.literals["arguments"].clone(),
            };
            let cell = crate::context::with(|c| c.store.cell_put(&formula))?;
            let owner = read(receiver.facade)?["owner"].clone();
            self.row_output_at(&syntax.site, "", None, &syntax.scope, receiver,RowOutput{raw,fields,formula,cell,
                info:json!({"type":receiver.dtype,"action":"inherit","group_result":owner["group_result"],"masked":owner["masked_fields"],"imported":owner["imported_fields"]}),owner})
        } else {
            self.expression_result_at(&syntax.site, "", receiver, raw, &receiver.dtype, "keys", CellFormula {
                operation: "keys".into(), inputs: recipe.inputs.clone(), literals: recipe.literals["arguments"].clone(),
            }, None)
        }
    }
    pub(in crate::module_graph) fn sdk(&mut self, syntax: SdkConstruction, foreign: bool) -> Result<()> {
        let SdkConstruction { site, scope, operation } = syntax;
        let name = operation.name();
        if foreign { return self.constructor_error(&site, name, "value belongs to another project".into()); }
        let result = self.sdk_operation(&site, &scope, operation, name);
        match result {
            Err(CoreError::Invalid(cause)) => self.constructor_error(&site, name, cause)?,
            result => result?,
        }
        if site.raw_result {
            match self.raw_projection(&site.reference) {
                Ok(()) | Err(CoreError::Invalid(_)) => (),
                Err(error) => return Err(error),
            }
        }
        Ok(())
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
            DimensionSum { alternatives, columns } => {
                if !columns.is_empty() { return Err("union metrics must be declared and exported in a namespace".into()); }
                self.logical_union(site, name, alternatives)
            }
            Enumeration { label, description, entries } => self.enumeration(site, scope, label, description, entries),
            Pair { values, named } | Tuple { values, named } => self.sdk_product(site, name, values, named),
            CubePopulation { by } => {
                self.seed_argument(&by)?;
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
            Membership { value, target } => {
                if let Some(nodes) = target.sets {
                    crate::context::with_sets(|engine| {
                        for node in nodes.nodes { engine.insert(node)?; }
                        Ok(())
                    })?;
                }
                let value = self.formula_operand(value)?;
                let target = if let Some(input) = target.reference { self.formula_operand(input)? }
                    else { self.declaration_operand(target.dimension, true)? };
                self.complete_expression(site, name, CellFormula {
                    operation: "membership".into(), inputs: vec![CellInput::Cell(value), CellInput::Cell(target)], literals: Value::Null,
                })
            }
        }
    }

    fn sdk_source(&mut self, site: &ExpressionSite, name: &str, operation: &str, input: DimensionInput, literals: Value) -> Result<()> {
        self.complete_expression(site, name, CellFormula {
            operation: operation.into(), inputs: vec![CellInput::Cell(self.formula_operand(input)?)], literals,
        })
    }

    fn sdk_product(&mut self, site: &ExpressionSite, name: &str, mut values: Vec<ProductComponent>, named: bool) -> Result<()> {
        if named { values.sort_by(|left, right| left.name.cmp(&right.name)); }
        let mut inputs = Vec::new();
        let mut components = Vec::new();
        for value in values {
            self.seed_argument(&value.value)?;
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
        let semantics = self.semantics()?;
        let dtype = text(&semantics["builtins"][value.duration_unit.as_deref().unwrap_or_else(|| value.kind.builtin())])?;
        let literal = match value.duration_unit {
            Some(_) => json!(crate::context::with_sets(|engine| crate::temporal::duration_value(engine, dtype, &value.datum()))?),
            None => value.datum(),
        };
        let literal = complete(CellFormula {
            operation: "literal".into(), inputs: vec![CellInput::Cell(self.type_cell(dtype)?)], literals: literal,
        })?;
        self.complete_expression(site, name, CellFormula {
            operation: "formula".into(), inputs: vec![CellInput::Cell(self.type_cell("1")?), CellInput::Cell(literal)], literals: Value::Null,
        })
    }

    pub(super) fn enumerable_source(&mut self, site: &ExpressionSite, name: Option<String>, expected: String, identity: &str, values: &[LuaDatum]) -> Result<()> {
        let mut dtype = "0".to_owned();
        for value in values {
            dtype = crate::context::with_sets(|sets| {
                let literal = crate::membership::literal(sets, &json!(value), &expected)?;
                sets.combine("union", &dtype, &literal)
            })?;
        }
        let label = SetSourceLabel {
            name: name.clone(), named: true, alias: true, filtered: None,
            description: None, definition: site.location.clone(), literal_variants: None,
        };
        self.set_source(SetSourceDeclaration {
            site: site.clone(), dtype: DimensionInput::Address(dtype.clone()), name,
            operation: None, identity: Some(identity.into()), left: None, right: None,
            scalar_type: Some(DimensionInput::Address(dtype.clone())), element_type: Some(DimensionInput::Address(expected)),
            sets: SetSourceMetadata { names: BTreeMap::from([(dtype,label)]), ..Default::default() },
        })
    }
}
