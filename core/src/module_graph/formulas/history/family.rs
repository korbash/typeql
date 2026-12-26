//! Family syntax is checked once by Rust at the construction boundary.
use super::*;
use crate::history::{Contract, Field, FieldSource};
use crate::lua_boundary::{FieldPublication, LuaDatum};
use crate::semantic_plan::subject::cells;

impl Graph {
    pub(in crate::module_graph) fn family(
        &mut self,
        site: &ExpressionSite,
        options: LuaArgument,
        argument_count: usize,
    ) -> Result<()> {
        let syntax = "tq.family expects {name, key, revision, versions?}";
        let options = declaration_syntax::options(&options, syntax)?;
        if argument_count != 1 {
            return Err(syntax.into());
        }
        declaration_syntax::option_names(
            options,
            &["name", "key", "revision", "versions"],
            "tq.family",
        )?;
        let option = |name: &str| declaration_syntax::option(options, name);
        let name = option("name")
            .and_then(LuaArgument::string)
            .filter(|name| !name.trim().is_empty())
            .ok_or("tq.family requires a nonempty name")?;
        let schema = |role: &str| {
            self.syntax_cell(
                option(role)
                    .and_then(LuaArgument::dimension)
                    .ok_or_else(|| format!("tq.family requires a dimension for {role}"))?
                    .clone(),
            )
        };
        let key_cell = schema("key")?;
        let revision_cell = schema("revision")?;
        let key = self.set_type_at(&key_cell)?;
        let revision = self.set_type_at(&revision_cell)?;
        let versions = match option("versions") {
            None => vec![1],
            Some(values) => {
                let message = "tq.family versions expects a list of integer labels";
                declaration_syntax::dense_list(
                    declaration_syntax::options(values, message)?,
                    message,
                )?
                .into_iter()
                .map(|value| {
                    match value
                        .scalar()
                        .filter(|v| !v.requires_cell())
                        .map(|v| &v.value)
                    {
                        Some(LuaDatum::Integer(n)) => Ok(*n),
                        Some(LuaDatum::Unsigned(n)) => i64::try_from(*n).map_err(|_| message),
                        _ => Err(message),
                    }
                })
                .collect::<std::result::Result<_, _>>()?
            }
        };
        let contract = Contract::new(versions)?;
        let header = complete(recipe(
            Operation::Family {
                name: name.into(),
                key,
                revision,
            },
            [key_cell, revision_cell],
        ))?;
        if let Some(message) = self.error_message(&header)? {
            return Err(message.into());
        }
        self.family_views(
            &site.reference,
            recipe(Operation::FamilyHistory(Box::new(contract)), [header]),
        )?;
        self.families.insert(
            site.reference.clone(),
            (site.clone(), self.pending_reads.len()),
        );
        Ok(())
    }

    pub(in crate::module_graph) fn family_field(
        &mut self,
        field: &FieldPublication,
    ) -> Result<bool> {
        let declaration = &field.declaration;
        let DimensionInput::Address(address) = &declaration.domain else {
            return Ok(false);
        };
        if !self.families.contains_key(address) {
            return Ok(false);
        }
        let name = &declaration.name;
        if !super::super::identifier(name) || logical::structural_role(name) || name == "_value" {
            return Err(format!("invalid or reserved state field {name}").into());
        }
        let store = &crate::context::current().store;
        let mut fetch = store.fetch();
        let states = self.syntax_cell(declaration.domain.clone())?;
        let d = logical::domain(states, &mut fetch)?.ok_or("missing family history")?;
        let contract = d
            .contract
            .clone()
            .ok_or("input fields require a family history")?;
        let mut source = FieldSource::Json(name.clone());
        let mut versions = Vec::new();
        let mut when = None;
        if let Some(options) = field.options.as_ref().filter(|v| !v.is_null()) {
            let options = declaration_syntax::options(options, "declare options must be a table")?;
            declaration_syntax::option_names(options, &["from", "when", "doc"], "family field")?;
            if let Some(option) = declaration_syntax::option(options, "when") {
                when = Some(self.scalar_argument(option)?);
            }
            if let Some(option) = declaration_syntax::option(options, "from") {
                source = if let Some(json) = option.string() {
                    FieldSource::Json(json.to_owned())
                } else {
                    let input = self.syntax_cell(option.reference().ok_or("family field from expects a JSON name or direct stable key component")?.clone())?;
                    FieldSource::Key(key_source(&d, input, &mut fetch)?)
                };
            }
        }
        for label in contract.candidates() {
            if let Some(guard) = when {
                if !logical::predicate::applies(guard, label, d.declaration, &mut fetch).map_err(
                    |error| {
                        if error.invalidates_command() {
                            error
                        } else {
                            format!("family field {name} when: {error}").into()
                        }
                    },
                )? {
                    continue;
                }
            }
            versions.push(label);
        }
        let returns = self.syntax_cell(
            field
                .returns
                .clone()
                .ok_or("family field requires a type")?,
        )?;
        let mut alias = Self::field_reference(returns, None, &mut fetch)?
            .map(|(key, wrapper)| (key, wrapper.is_some()));
        let target = logical::link_target(returns, &mut fetch)?;
        let mut dtype = self.set_type_at(&returns)?;
        let null = self.builtin_type("Null")?;
        if let Some(target) = &target {
            dtype = if dtype.disjoint(&null)? {
                target.id.clone()
            } else {
                target.id.union(&null)?
            };
        } else if dtype
            .without_null(&null)?
            .nominal_roots()
            .is_some_and(|roots| !roots.is_empty())
        {
            return Err(
                "a direct family reference must target objects of exactly one family".into(),
            );
        }
        if let FieldSource::Key(path) = &source {
            let component =
                d.id.project_roles(path, &null)?
                    .ok_or("missing stable key component")?;
            if component.is_unit_carrier()
                || component.has_product_type()
                || !component.subtype(&dtype)?
            {
                return Err(
                    format!("stable key component does not fit family field {name}").into(),
                );
            }
        }
        if target.is_none() && alias.is_none() && reads_names(returns, &mut fetch)? {
            // A structured type (e.g. product{x=prices.Axis, y=Integer})
            // has no single public alias. Give its existing type recipe a
            // private name. A changed component then re-selects the field
            // without making the type expression a target population.
            let location = &declaration.location;
            let owner = store.name_owner(Some(location))?;
            let family = logical::family_label(&d.family).ok_or("missing family label")?;
            let key = CellNameKey::Project(ProjectName::FamilyFieldType {
                module: owner.declared_by.clone(),
                family: family.into(),
                field: name.clone(),
                versions: versions.clone(),
            });
            store.cell_put_name(
                &key,
                &CellName {
                    source: None,
                    cell: returns,
                    metadata: NameMetadata::new(
                        owner,
                        NameProvenance::LocalValidation(location.clone()),
                    ),
                },
            )?;
            alias = Some((key, false));
        }
        let next = contract.extend(
            &fetch.cell(&d.cell)?.formula,
            Field {
                name: name.clone(),
                source,
                dtype,
                versions,
                target: None,
            },
            target.map(|t| t.declaration),
            alias,
        )?;
        let states = self.family_views(address, next)?;
        let domain = logical::domain(states, &mut fetch)?.ok_or("missing rebuilt history")?;
        let metric = *domain
            .fields
            .get(name)
            .ok_or("family field has no applicable version")?;
        self.values
            .insert(declaration.reference.clone(), AddressValue::Cell(metric));
        Ok(true)
    }

    fn family_views(&mut self, address: &str, formula: CellFormula) -> Result<CellId> {
        let store = &crate::context::current().store;
        let mut fetch = store.fetch();
        let headers = cells(&formula);
        let Operation::FamilyHistory(contract) = &formula.operation else {
            return Err("expected a family decoder".into());
        };
        let mut d = logical::Domain::from_family(headers[0], &mut fetch)?;
        d.install_contract(contract, &headers, complete)?;
        let states = complete(formula)?;
        let known = complete(logical::known(states, &mut store.names(), &mut fetch)?)?;
        for (reference, cell) in [
            (address.to_owned(), states),
            (format!("{address}:objects"), known),
        ] {
            let fields = Self::history_projections(cell)?;
            let prepared = complete(descriptor(cell, fields))?;
            self.values.insert(reference, AddressValue::Cell(prepared));
        }
        Ok(states)
    }

    /// Delay publication until all declarations (including the deletion
    /// marker) are available. No intermediate decoder becomes a data source.
    pub(in crate::module_graph) fn finish_families(&mut self) -> Result<()> {
        let depth = self.pending_reads.len();
        let addresses = self
            .families
            .iter()
            .filter(|(_, (_, owner))| *owner == depth)
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        let store = &crate::context::current().store;
        for address in addresses {
            let (site, _) = self.families.remove(&address).unwrap();
            let location = site
                .location
                .as_ref()
                .ok_or("a family declaration needs a location")?;
            let states = *self
                .address_value(&address)?
                .cell()
                .ok_or("missing family descriptor")?;
            let objects = *self
                .address_value(&format!("{address}:objects"))?
                .cell()
                .ok_or("missing objects descriptor")?;
            let d = logical::domain(states, &mut store.fetch())?.ok_or("missing family history")?;
            let contract = d.contract.as_ref().ok_or("missing family decoder")?;
            let family = logical::family_name(&d.family);
            let checked = contract
                .validate_deletion()
                .and_then(|_| store.cell_check_export(&family, None).map(|_| ()));
            if let Err(error) = checked {
                if error.invalidates_command() {
                    return Err(error);
                }
                self.constructor_error(&site, "family", error.to_string())?;
                continue;
            }
            let name = logical::family_label(&d.family).ok_or("missing family label")?;
            for shadowed in contract.shadowed()? {
                eprintln!("warning: family {name} version {shadowed} is unreachable because earlier versions accept every matching document");
            }
            let metadata = NameMetadata::new(
                store.name_owner(Some(location))?,
                NameProvenance::LocalValidation(location.clone()),
            );
            for (key, cell) in [
                (family, states),
                (
                    CellNameKey::Project(ProjectName::FamilyObjects(name.into())),
                    objects,
                ),
            ] {
                store.cell_put_name(
                    &key,
                    &CellName {
                        cell,
                        source: None,
                        metadata: metadata.clone(),
                    },
                )?;
            }
            // These derived branch declarations serve storage contracts.
            // Keep them as a single validation root, separate from History.
            self.keep_local_check(
                complete(Self::family_checks(d.cell, &mut store.fetch())?)?,
                location,
            )?;
        }
        Ok(())
    }
}

fn reads_names(cell: CellId, fetch: &mut dyn ReadCells) -> Result<bool> {
    let mut pending = vec![cell];
    let mut seen = BTreeSet::new();
    while let Some(cell) = pending.pop() {
        if !seen.insert(cell) {
            continue;
        }
        crate::interrupt::charge(1)?;
        for input in &fetch.cell(&cell)?.formula.inputs {
            match input {
                CellInput::Cell(next) => pending.push(*next),
                CellInput::Name(_) => return Ok(true),
            }
        }
    }
    Ok(false)
}

fn key_source(d: &logical::Domain, cell: CellId, fetch: &mut dyn ReadCells) -> Result<Vec<String>> {
    let message = "family field from requires a direct component of this family's stable key";
    let mut base = cell;
    let mut roles = Vec::new();
    if let Operation::Member(member) = &fetch.cell(&cell)?.formula.operation {
        if member.projection {
            roles.push(member.name.clone().ok_or(message)?);
            let node = fetch.cell(&cell)?;
            let Some(CellInput::Cell(value)) = node.formula.inputs.first() else {
                return Err(message.into());
            };
            base = *value;
        }
    }
    let (receiver, owner, role) = logical::structural_input(base, fetch)?.ok_or(message)?;
    if role != "id"
        || logical::unwrapped(receiver, fetch)? != logical::unwrapped(owner, fetch)?
        || !logical::domain(owner, fetch)?.is_some_and(|source| {
            source.kind == logical::Kind::History && source.declaration == d.declaration
        })
    {
        return Err(message.into());
    }
    Ok(roles)
}
