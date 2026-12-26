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
        let image = complete(CellFormula {
            operation: Operation::Image,
            inputs: vec![CellInput::Cell(key)],
        })?;
        if self.error_message(&key)?.is_some() {
            let paths = unresolved_image_paths(&key, names)?;
            return self.project_local_dimension(site, image, paths, "image");
        }
        let result = crate::context::with(|c| c.store.require_result(&image))?;
        let StaticType::Set(dtype) = result.r#type else {
            if let crate::semantic_plan::values::Value::Error(cause) = result.value {
                return Err(cause.into());
            }
            return Err("image requires a scalar metric".into());
        };
        let null = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
        if crate::context::with(|c| crate::history::domain(image, &mut c.store.fetch()))?.is_some()
        {
            return self.prepare_history_image(site, image, names);
        }
        let fields = dtype.product_layout(&null)?.filter(|fields| {
            !crate::semantic_plan::identity::is_system_id(fields)
        });
        let paths = match (names, fields.as_deref()) {
            (None, Some(fields)) if fields.first().is_some_and(|field| field.name != "1") =>
                named_paths(fields.iter().map(|field| field.name.clone()))?,
            (None, _) => Vec::new(),
            (Some(names), fields) => {
                let paths = match fields {
                    Some(fields) => fields.iter().map(|field| vec![field.name.clone()]).collect(),
                    None => vec![Vec::new()],
                };
                if names.len() != paths.len() {
                    return Err(format!(
                        "image expects {} projection names, got {}",
                        paths.len(),
                        names.len()
                    )
                    .into());
                }
                names.into_iter().zip(paths).collect()
            }
        };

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
                fields: names.clone(),
            },
            inputs,
        })?;
        if self.error_message(&domain)?.is_some() {
            let paths = named_paths(names)?;
            return self.project_local_dimension(site, domain, paths, "named product");
        }
        let dtype = self.set_type_at(&domain)?;
        let null = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
        let roles = dtype.product_layout(&null)?.unwrap_or_default();
        let paths = if roles.is_empty() {
            Vec::new()
        } else {
            named_paths(roles.iter().map(|role| role.name.clone()))?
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
                if name == "id" { return Err("id is reserved for system identity".into()); }
                if name == "_value" {
                    return Err(crate::module_graph::REMOVED_VALUE.into());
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

    /// `D:with_namespace(ns).name = …` publishes a metric, which needs a
    /// published receiver. Name the local set and both ways out.
    fn qualified_local_field(
        &self,
        mut receiver: CellId,
        name: &str,
        written: &crate::lua_boundary::DeclarationLocation,
        built: Option<&crate::lua_boundary::DeclarationLocation>,
    ) -> Result<String> {
        use crate::operations::Method;
        let kind = loop {
            let formula = crate::context::with(|c| c.store.formula(&receiver))?
                .ok_or("missing local dimension formula")?;
            break match (&formula.operation, formula.inputs.first()) {
                (Operation::NamedValue { .. } | Operation::PreparedFields(_), Some(CellInput::Cell(input))) => {
                    receiver = *input;
                    continue;
                }
                (Operation::Call { method: Method::Filter, .. }, _) => "filter",
                (Operation::Image, _) => "image",
                (Operation::OneOf, _) => "tq.one_of union",
                _ => "dimension",
            };
        };
        let built = match built {
            Some(built) if built.path == written.path => format!(" built on line {}", built.line),
            Some(built) => format!(" built at {}:{}", built.path, built.line),
            None => String::new(),
        };
        Ok(format!(
            "cannot prepare a field through a qualified local dimension: the local {kind}{built} \
             is not published. Assign it to a namespace first (ns.Name = D), so that \
             D:with_namespace(ns).{name} publishes a metric, or prepare the field on the local \
             dimension itself, without with_namespace"
        ))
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
            let name = declaration.name;
            if declaration.qualified {
                return Err(self.qualified_local_field(receiver, &name, &declaration.location, construction.as_ref())?.into());
            }
            if name == "id" { return Err("id is reserved for system identity".into()); }
            if !identifier(&name) {
                return Err("prepared field name must be an identifier".into());
            }
            // The union took the fields of its branches when it was built. A
            // later one would silently be null on it.
            if matches!(&declaration.domain, DimensionInput::Address(address) if self.united.contains(address))
            {
                return Err(format!(
                    "field {name} is added to a dimension already used as a tq.one_of branch; \
                     declare the fields of a branch before the union"
                )
                .into());
            }
            let definition = crate::context::with(|c| c.store.formula(&receiver))?
                .ok_or("missing local dimension formula")?;
            let formula_of = |id: &CellId| {
                crate::context::with(|c| c.store.formula(id))?
                    .ok_or_else(|| "missing prepared dimension formula".into())
            };
            let (domain, mut fields) =
                prepared_descriptor(definition, formula_of)?.unwrap_or((receiver, Vec::new()));
            // One name is one function. This also covers a field a `one_of`
            // took from its branches: it is neither replaced nor outranked.
            if fields.iter().any(|(existing, _)| existing == &name) {
                return Err(format!("duplicate prepared field {name}").into());
            }
            // A property declared on a history branch is a function of its
            // states under that name already.
            let declared = super::history::declared_on_branch(
                domain,
                &name,
                &mut crate::context::current().store.fetch(),
            )?;
            if let Some(namespace) = declared {
                return Err(format!(
                    "field {name} is prepared as a formula on a history branch that declares the \
                     property {namespace}.{name}; one name is one function: rename the formula \
                     or the property"
                )
                .into());
            }
            let field = complete_at(
                self.lift_totals(CellFormula {
                    operation: Operation::Formula { unique: false },
                    inputs: vec![
                        CellInput::Cell(domain.clone()),
                        CellInput::Cell(self.syntax_cell(formula.reference)?),
                    ],
                })?,
                site.location
                    .as_ref()
                    .ok_or("missing prepared field location")?,
                Vec::new(),
                &name,
            )?;
            fields.push((name.clone(), field));
            self.complete_expression(site, "prepared fields", descriptor(domain, fields))?;
            self.record_descriptor(
                site,
                construction,
                NameKind::PreparedField(name),
                declaration.anchor,
            )?;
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
    pub(in crate::module_graph) fn record_local_dimension(
        &self,
        site: &ExpressionSite,
        construction: Option<DeclarationLocation>,
    ) -> Result<()> {
        self.record_descriptor(site, construction, NameKind::Export, None)
    }

    fn record_descriptor(
        &self,
        site: &ExpressionSite,
        construction: Option<DeclarationLocation>,
        kind: NameKind,
        anchor: Option<usize>,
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
            // Same-line assignments on different locals can produce the same
            // descriptor. Keep the write token in the Name, outside its Cell.
            let owner = c.store.name_owner(Some(location))?;
            let reference = match (&kind, anchor) {
                (NameKind::PreparedField(_), Some(token)) => {
                    let path = c.store.canonical_file_path(&location.path);
                    let constructor = c
                        .store
                        .local_constructor_token(&construction)?
                        .map(|token| token.to_string())
                        .unwrap_or_default();
                    let module = &owner.declared_by;
                    format!(
                        "field:{}:{module}:{constructor}:{path}:{token}:{cell}",
                        module.len()
                    )
                }
                _ => format!("{}:{}:{cell}", construction.line, location.line),
            };
            let key =
                crate::storage::CellNameKey::Project(crate::storage::ProjectName::LocalDimension {
                    path: c.store.canonical_file_path(&construction.path),
                    reference,
                });
            c.store.cell_put_name(
                &key,
                &CellName {
                    source: None,
                    cell,
                    metadata: NameMetadata::new(
                        owner,
                        NameProvenance::Export {
                            kind,
                            publication: Publication {
                                anchor: anchor.into(),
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

pub(super) fn descriptor(domain: CellId, mut fields: Vec<(String, CellId)>) -> CellFormula {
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

/// Preserve projections whose shape is present in the syntax even while
/// a named input has no declared type. Projection cells check their paths
/// once that input becomes available.
fn unresolved_image_paths(
    key: &CellId,
    names: Option<Vec<String>>,
) -> Result<Vec<(String, Vec<String>)>> {
    let formula =
        crate::context::with(|c| c.store.formula(key))?.ok_or("missing image key formula")?;
    if matches!(formula.operation, Operation::Error(_))
        || matches!(&formula.operation, Operation::Product { fields, named } if fields.is_empty() || (!named && fields.len() < 2))
    {
        return Ok(Vec::new());
    }
    let roles = match formula.operation {
        Operation::Product { named: true, fields } => {
            Some(fields.into_iter().filter_map(|field| field.name).collect())
        }
        Operation::Case => case_image_roles(&formula.inputs)?,
        _ => None,
    };
    if let Some(roles) = roles {
        let fields = named_paths(roles.into_iter())?;
        return match names {
            None => Ok(fields),
            Some(names) => {
                let mut paths = fields.into_iter().map(|(_, path)| path).collect::<Vec<_>>();
                paths.sort();
                if names.len() != paths.len() {
                    return Err(format!(
                        "image expects {} projection names, got {}",
                        paths.len(),
                        names.len(),
                    )
                    .into());
                }
                Ok(names.into_iter().zip(paths).collect())
            }
        };
    }
    let Some(names) = names else {
        return Ok(Vec::new());
    };
    let paths = if names.len() == 1 {
        vec![Vec::new()]
    } else {
        positional_paths(key)?
    };
    Ok(names.into_iter().zip(paths).collect())
}

/// A conditional tuple can be published before its members resolve. Prepare
/// roles only when every non-null alternative spells out the same layout.
/// A null branch contributes no facts to the image.
fn case_image_roles(inputs: &[CellInput]) -> Result<Option<Vec<String>>> {
    fn alternatives(inputs: &[CellInput]) -> impl Iterator<Item = CellId> + '_ {
        // Case inputs are receiver, (condition, value)*, default.
        inputs.iter().enumerate().skip(1).filter_map(|(i, input)| match input {
            CellInput::Cell(cell) if i % 2 == 0 || i + 1 == inputs.len() => Some(*cell),
            _ => None,
        })
    }

    let mut pending = alternatives(inputs).collect::<Vec<_>>();
    let mut seen = BTreeSet::new();
    let mut roles = None;
    while let Some(cell) = pending.pop() {
        if !seen.insert(cell) {
            continue;
        }
        crate::interrupt::charge(1)?;
        let branch = crate::context::with(|c| c.store.formula(&cell))?
            .ok_or("missing image branch formula")?;
        match branch.operation {
            Operation::Case => pending.extend(alternatives(&branch.inputs)),
            Operation::Literal(cell_operation::Datum::Null) => {}
            Operation::Product { named: true, fields } if !fields.is_empty() => {
                let mut names = fields.into_iter().filter_map(|field| field.name).collect::<Vec<_>>();
                names.sort();
                if roles.as_ref().is_some_and(|other| other != &names) {
                    return Ok(None);
                }
                roles = Some(names);
            }
            _ => return Ok(None),
        }
    }
    Ok(roles)
}

fn named_paths(names: impl IntoIterator<Item = String>) -> Result<Vec<(String, Vec<String>)>> {
    let fields = names.into_iter().map(|name| (name, ())).collect::<Vec<_>>();
    let fields = crate::semantics::product_fields(&fields)?;
    Ok(fields.into_iter().map(|field| (field.name.clone(), vec![field.name])).collect())
}

fn positional_paths(key: &CellId) -> Result<Vec<Vec<String>>> {
    let mut key = *key;
    let positions = loop {
        let formula =
            crate::context::with(|c| c.store.formula(&key))?.ok_or("missing image key formula")?;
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
    Ok((1..=positions).map(|position| vec![position.to_string()]).collect())
}

