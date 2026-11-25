//! Lower local descriptors to structural cells. Prepared fields use the
//! ordinary formula evaluator and selector without namespace registrations.
use super::*;
use crate::lua_boundary::{DimensionInput, ExpressionSite, FormulaPublication, LuaArgument};
use crate::module_graph::declaration_syntax;
use crate::semantic_plan::{values::StaticType, Type};
use crate::storage::{cell_operation::TableKey, CellInput};
use std::collections::BTreeSet;

use crate::storage::cell_operation::prepared_descriptor;

pub(in crate::module_graph) fn identifier(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

impl Graph {
    pub(super) fn field_destination(
        &mut self,
        site: &ExpressionSite,
        namespace: Option<String>,
        fields: Option<String>,
    ) -> Result<()> {
        let name = |reference: Option<String>| match reference
            .as_deref()
            .and_then(|key| self.values.get(key))
        {
            Some(AddressValue::Namespace(name)) => Ok(name.clone()),
            _ => Err(crate::CoreError::Invalid(
                "with_fields_in expects original namespaces".into(),
            )),
        };
        let namespace = name(namespace)?;
        let fields = name(fields)?;
        self.values.insert(
            site.reference.clone(),
            AddressValue::FieldDestination { namespace, fields },
        );
        Ok(())
    }

    pub(super) fn image(
        &mut self,
        site: &ExpressionSite,
        value: DimensionInput,
        names: Option<LuaArgument>,
        argument_count: usize,
    ) -> Result<()> {
        if argument_count > 1 {
            return Err("image expects zero arguments or one list of projection names".into());
        }
        let names = names.as_ref().map(image_names).transpose()?;
        let key = self.syntax_cell(value)?;
        if self.error_message(&key)?.is_some() {
            // The key reports its own cause; the image carries it unchanged.
            self.values
                .insert(site.reference.clone(), AddressValue::Cell(key));
            return Ok(());
        }
        let image = complete(CellFormula {
            operation: Operation::Image,
            inputs: vec![CellInput::Cell(key.clone())],
        })?;
        let result = crate::context::with(|c| c.store.cell_result_required(&image))?;
        let StaticType::Set(dtype) = result.r#type else {
            if let crate::semantic_plan::values::Value::Error(cause) = result.value {
                return Err(cause.into());
            }
            return Err("image requires a scalar metric".into());
        };
        let paths = projection_paths(&dtype, names, &key)?;
        self.project_local_dimension(site, image, paths, "image")
    }

    pub(super) fn named_product(
        &mut self,
        site: &ExpressionSite,
        fields: &LuaArgument,
    ) -> Result<()> {
        use crate::lua_boundary::SetOperator;
        let fields = declaration_syntax::options(fields, "named product expects a table")?;
        let mut names = Vec::with_capacity(fields.len());
        let mut inputs = Vec::with_capacity(fields.len());
        for (key, field) in fields {
            names.push(declaration_syntax::record_field(key, "product")?.to_owned());
            if let Some(dtype) = field.dimension() {
                inputs.push(CellInput::Cell(self.syntax_cell(dtype.clone())?));
            } else if let Some(value) = field.scalar().filter(|value| value.dtype.is_some()) {
                inputs.push(CellInput::Cell(self.literal_cell(value, true)?));
            } else {
                return Err("product fields must be dimensions".into());
            }
        }
        let domain = complete(CellFormula {
            operation: Operation::SetExpression {
                operator: SetOperator::NamedProduct,
                fields: names,
            },
            inputs,
        })?;
        let dtype = self.set_type_at(&domain)?;
        let paths = match dtype.set_node() {
            Some(crate::sets::Node::Product { fields, .. }) => fields
                .iter()
                .map(|field| (field.name.clone(), field.path.clone()))
                .collect(),
            _ => Vec::new(),
        };
        self.project_local_dimension(site, domain, paths, "named product")
    }

    fn project_local_dimension(
        &mut self,
        site: &ExpressionSite,
        domain: CellId,
        paths: Vec<(String, Vec<String>)>,
        name: &str,
    ) -> Result<()> {
        let fields = paths
            .into_iter()
            .map(|(name, path)| {
                if name == "_value" {
                    return Err("_value is reserved for fact display".into());
                }
                let cell = complete(CellFormula {
                    operation: Operation::PreparedProjection(path),
                    inputs: vec![CellInput::Cell(domain.clone())],
                })?;
                Ok((name, cell))
            })
            .collect::<Result<Vec<_>>>()?;
        self.complete_expression(site, name, descriptor(domain, fields))?;
        self.record_local_dimension(site, site.location.clone())
    }

    pub(in crate::module_graph) fn prepare_field(
        &mut self,
        site: &ExpressionSite,
        next: String,
        receiver: CellId,
        formula: FormulaPublication,
    ) -> Result<()> {
        let FormulaPublication {
            declaration,
            formula,
            construction,
        } = formula;
        let result: Result<()> = (|| {
            if declaration.qualified {
                return Err("cannot prepare a field through a qualified local dimension".into());
            }
            let name = declaration.name;
            if !identifier(&name) {
                return Err("prepared field name must be an identifier".into());
            }
            let definition = crate::context::with(|c| c.store.cell_formula(&receiver))?
                .ok_or("missing local dimension formula")?;
            let (domain, mut fields) = prepared_descriptor(definition, |id| {
                crate::context::with(|c| c.store.cell_formula(id))?
                    .ok_or_else(|| "missing prepared dimension formula".into())
            })?
            .unwrap_or((receiver, Vec::new()));
            if fields.iter().any(|(existing, _)| existing == &name) {
                return Err(format!("duplicate prepared field {name}").into());
            }
            let field = complete_at(
                CellFormula {
                    operation: Operation::Formula { unique: false },
                    inputs: vec![
                        CellInput::Cell(domain.clone()),
                        CellInput::Cell(self.syntax_cell(formula.reference)?),
                    ],
                },
                site.location
                    .as_ref()
                    .ok_or("missing prepared field location")?,
                Vec::new(),
                &name,
            )?;
            fields.push((name, field));
            self.complete_expression(site, "prepared fields", descriptor(domain, fields))?;
            self.record_local_dimension(site, construction)?;
            Ok(())
        })();
        let descriptor = match result {
            Ok(()) => self.address_value(&site.reference)?.clone(),
            Err(error) if !error.invalidates_command() => {
                self.constructor_error(site, "prepared fields", error.to_string())?;
                AddressValue::Cell(receiver)
            }
            Err(error) => return Err(error),
        };
        self.values.insert(next, descriptor);
        Ok(())
    }
    fn record_local_dimension(
        &self,
        site: &ExpressionSite,
        construction: Option<DeclarationLocation>,
    ) -> Result<()> {
        let (Some(location), Some(construction)) = (site.location.as_ref(), construction) else {
            return Ok(());
        };
        let cell = self
            .address_value(&site.reference)?
            .cell()
            .cloned()
            .ok_or("missing local image cell")?;
        crate::context::with(|c| {
            // Addressed by its saved construction and cell, not by the
            // transport node of one run, so warm and cold builds agree.
            let key =
                crate::storage::CellNameKey::Project(crate::storage::ProjectName::LocalDimension {
                    path: c.store.canonical_file_path(&construction.path),
                    reference: format!("{}:{}:{cell}", construction.line, location.line),
                });
            c.store.cell_put_name(
                &key,
                &CellName {
                    source: None,
                    cell,
                    metadata: NameMetadata::new(
                        c.store.name_owner(Some(location))?,
                        NameProvenance::Export {
                            kind: NameKind::Export,
                            publication: Publication {
                                definition: location.clone(),
                                doc: PublicationDoc::Undocumented,
                            },
                        },
                    )
                    .with_construction(Some(construction)),
                },
            )
        })
    }
}

fn descriptor(domain: CellId, mut fields: Vec<(String, CellId)>) -> CellFormula {
    fields.sort_by(|(a, _), (b, _)| a.cmp(b));
    CellFormula {
        operation: Operation::PreparedFields(fields.iter().map(|(name, _)| name.clone()).collect()),
        inputs: std::iter::once(CellInput::Cell(domain))
            .chain(fields.into_iter().map(|(_, cell)| CellInput::Cell(cell)))
            .collect(),
    }
}

fn image_names(argument: &LuaArgument) -> Result<Vec<String>> {
    let values = argument
        .entries()
        .ok_or("image projection names must be a list")?;
    crate::semantics::option_names(
        values.keys().filter(|key| matches!(key, TableKey::Name(_))),
        &[],
        "image",
    )?;
    let mut unique = BTreeSet::new();
    values
        .iter()
        .enumerate()
        .map(|(offset, (key, value))| {
            if *key != TableKey::Index((offset + 1).try_into().unwrap()) {
                return Err("image projection names must be a list".into());
            }
            let name = value
                .scalar()
                .and_then(|s| match &s.value {
                    crate::lua_boundary::LuaDatum::String(name) => Some(name.as_str()),
                    _ => None,
                })
                .filter(|name| identifier(name))
                .ok_or("image projection name must be an identifier")?;
            if !unique.insert(name) {
                return Err(format!("duplicate image projection name {name}").into());
            }
            Ok(name.to_owned())
        })
        .collect()
}

fn projection_paths(
    dtype: &Type,
    names: Option<Vec<String>>,
    key: &CellId,
) -> Result<Vec<(String, Vec<String>)>> {
    use crate::sets::Node;
    // Alternatives of one tuple shape, such as `{src='k', ...} | {src='l', ...}`,
    // have the projections of that shape; literal component types do not
    // change the number of names.
    let shape = match dtype.set_node() {
        Some(Node::Union { parts }) => {
            let mut products = parts
                .iter()
                .filter(|part| part.set_node() != Some(&Node::Empty))
                .filter(|part| {
                    !matches!(
                        part,
                        Type::Base(crate::semantic_plan::identity::BaseIdentity::Builtin(
                            crate::semantic_plan::identity::BuiltinKind::Null
                        ))
                    )
                });
            let first = products.next();
            match first.and_then(|first| match first.set_node() {
                Some(Node::Product { fields, .. }) => Some((first, fields)),
                _ => None,
            }) {
                Some((first, fields))
                    if products.all(|part| match part.set_node() {
                        Some(Node::Product { fields: other, .. }) => other
                            .iter()
                            .map(|f| (&f.name, &f.path))
                            .eq(fields.iter().map(|f| (&f.name, &f.path))),
                        _ => false,
                    }) =>
                {
                    first
                }
                _ => dtype,
            }
        }
        _ => dtype,
    };
    let paths = if let Some(Node::Product { fields, .. }) = shape.set_node() {
        if !fields.is_empty() {
            if names.is_none() {
                return Ok(fields
                    .iter()
                    .map(|field| (field.name.clone(), field.path.clone()))
                    .collect());
            }
            let mut paths = fields
                .iter()
                .map(|field| field.path.clone())
                .collect::<Vec<_>>();
            paths.sort_by(|a, b| a.cmp(b));
            paths
        } else {
            positional_paths(key)?
        }
    } else {
        vec![Vec::new()]
    };
    let Some(names) = names else {
        return Ok(Vec::new());
    };
    if names.len() != paths.len() {
        return Err(format!(
            "image expects {} projection names, got {}",
            paths.len(),
            names.len()
        )
        .into());
    }
    Ok(names.into_iter().zip(paths).collect())
}

fn positional_paths(key: &CellId) -> Result<Vec<Vec<String>>> {
    let mut key = *key;
    let arity = loop {
        let formula = crate::context::with(|c| c.store.cell_formula(&key))?
            .ok_or("missing image key formula")?;
        let target = match formula.operation {
            Operation::Product { fields, .. } => break fields.len(),
            Operation::NamedValue { .. } => formula.inputs.first(),
            Operation::Formula { .. } | Operation::Member(_) => formula.inputs.get(1),
            _ => break 2,
        };
        let Some(CellInput::Cell(target)) = target else {
            break 2;
        };
        key = *target;
    };
    Ok((0..arity)
        .map(|index| {
            let mut path = vec!["left".into(); arity - index - 1];
            if index > 0 {
                path.push("right".into());
            }
            path
        })
        .collect())
}
