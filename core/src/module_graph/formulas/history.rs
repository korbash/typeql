//! Lower history syntax once. Subsequent reads, including reads from a second
//! file, use ordinary object and metric names and the usual prepared fields.
use super::images::descriptor;
use super::*;
mod family;
mod reselect;
use crate::{
    history::{self as logical, recipe},
    lua_boundary::{DimensionInput, ExpressionSite, LuaArgument},
    semantic_plan::identity::{MetricDeclKey, NominalDeclKey},
    storage::{CellInput, CellNameKey, CellUser, ProjectName, ReadCells},
};

impl Graph {
    pub(super) fn history_family(
        &mut self,
        site: &ExpressionSite,
        namespace: Option<String>,
        object: Option<String>,
        options: LuaArgument,
        argument_count: usize,
    ) -> Result<()> {
        let options = declaration_syntax::options(&options, "tq.history expects {id, revision}")?;
        if argument_count != 1 {
            return Err("tq.history expects {id, revision}".into());
        }
        declaration_syntax::option_names(options, &["id", "revision"], "tq.history")?;
        let dimension = |role: &str| -> Result<_> {
            let input = declaration_syntax::option(options, role)
                .and_then(LuaArgument::dimension)
                .ok_or_else(|| format!("tq.history requires a dimension for {role}"))?;
            self.syntax_cell(input.clone())
        };
        let id = dimension("id")?;
        let revision = dimension("revision")?;
        let Some((namespace, name)) = namespace.zip(object) else {
            return Err(
                "history requires a published family; one_of cannot mix unrelated families".into(),
            );
        };
        crate::storage::NameNamespace::check_publication(&namespace)?;
        let key = NominalDeclKey { namespace, name };
        self.complete_expression(
            site,
            "history",
            recipe(Operation::HistoryFamily(key), [id, revision]),
        )
    }

    pub(super) fn history_branch(
        &mut self,
        site: &ExpressionSite,
        family: DimensionInput,
        label: LuaArgument,
        argument_count: usize,
    ) -> Result<()> {
        let invalid = "history branch requires one positive integer version, 'deleted' or 'error'";
        if argument_count != 1 {
            return Err(invalid.into());
        }
        let family = self.syntax_cell(family)?;
        let label = if label.string() == Some("deleted") {
            None
        } else if label.string() == Some("error") {
            Some(crate::history::ERROR)
        } else {
            let n = label
                .scalar()
                .filter(|s| !s.requires_cell())
                .and_then(|s| s.datum().positive_integer())
                .and_then(|n| i64::try_from(n).ok())
                .ok_or(invalid)?;
            Some(n)
        };
        self.prepare_history(
            site,
            recipe(Operation::HistoryBranch(label), [family]),
            "history branch",
        )
    }

    pub(super) fn complete_union(
        &mut self,
        site: &ExpressionSite,
        name: &str,
        inputs: Vec<CellInput>,
    ) -> Result<()> {
        let store = &crate::context::current().store;
        let mut formula = CellFormula {
            operation: Operation::OneOf,
            inputs,
        };
        let prepared = Self::select_history_schema(&mut formula, &mut store.fetch())?;
        if matches!(formula.operation, Operation::History) {
            // The history is a union of its branches like any other: besides
            // the projections of declared properties it takes the formulas
            // prepared on its local branches.
            let cell = complete(formula.clone())?;
            let fields = match self.error_message(&cell)? {
                Some(_) => Vec::new(),
                None => self.union_fields(cell, site)?,
            };
            // One name is one function. The projection of a declared property
            // covers every branch (null where the branch does not declare it),
            // so a formula of a branch under the same name would be a second
            // function on the states of the history.
            if let Some((name, _)) = fields.iter().find(|(name, _)| {
                Self::history_projections(cell).is_ok_and(|declared| declared.iter().any(|(field, _)| field == name))
            }) {
                let label = |label: &i64| match *label {
                    crate::history::ERROR => "error".to_owned(),
                    label => label.to_string(),
                };
                let history = crate::history::domain(cell, &mut store.fetch())?
                    .ok_or("a history without its domain")?;
                let declared = history
                    .branches
                    .iter()
                    .filter(|(_, fields)| fields.contains_key(name))
                    .map(|(branch, _)| label(branch))
                    .collect::<Vec<_>>();
                let side = match declared.is_empty() {
                    true => "a field of every state of the history".to_owned(),
                    false => format!("a property declared on its branch {}", declared.join(", ")),
                };
                return Err(format!(
                    "field {name} is both a formula prepared on a branch of this history and \
                     {side}; one name is one function: rename the formula or the property"
                )
                .into());
            }
            return self.prepare_history_with(site, formula, "history", fields);
        }
        // A local one_of can be nested inside a metric or another union.
        // Keep the original assertion (including repetitions) independently
        // of any normalized or materialized population used by its readers.
        let cell = complete(formula)?;
        if let Some(location) = &site.location {
            self.keep_local_check(cell, location)?;
        }
        let fields = self.union_fields(cell, site)?;
        if prepared || !fields.is_empty() {
            // An unbound object may turn out to be a branch. Keep a local
            // descriptor to gain or lose fields on subsequent name waves.
            self.complete_expression(site, name, descriptor(cell, fields))?;
            return self.record_local_dimension(site, site.location.clone());
        }
        self.values
            .insert(site.reference.clone(), AddressValue::Cell(cell));
        Ok(())
    }

    /// The fields a local `one_of` takes from its local branches. One name is
    /// one function: each is the name read on the union by the ordinary
    /// selection, where the declared disjointness of the branches is the
    /// proof, and is declared on the exact union. Building the union reads
    /// nothing: a name without one function on it is reported where it is
    /// read, displayed or published.
    fn union_fields(&self, union: CellId, site: &ExpressionSite) -> Result<Vec<(String, CellId)>> {
        let Some(location) = &site.location else {
            return Ok(Vec::new());
        };
        let formula_of = |id: &CellId| {
            crate::context::with(|c| c.store.formula(id))?
                .ok_or_else(|| "missing one_of branch formula".into())
        };
        // `return tq.one_of{...}` is a tail call without a source line.
        let path = match location.path.as_str() {
            "<runtime>" => crate::context::with(|c| c.store.executing_file()),
            _ => None,
        }
        .unwrap_or_else(|| location.path.clone());
        let names = cell_operation::local_fields(formula_of(&union)?, formula_of)?
            .into_iter()
            .map(|field| field.name)
            .collect::<std::collections::BTreeSet<_>>();
        names
            .into_iter()
            .map(|name| {
                let (read, _) = self.lookup_decision_for(
                    Some(&name),
                    &crate::lua_boundary::DisplayScope::default(),
                    Some(&path),
                    &union,
                    false,
                )?;
                let field = complete(CellFormula {
                    operation: Operation::Formula { unique: false },
                    inputs: vec![
                        CellInput::Cell(union),
                        CellInput::Cell(complete(read.formula)?),
                    ],
                })?;
                Ok((name, field))
            })
            .collect()
    }

    // Only peel an explicit union with the built-in Null. Preserve the
    // entire expression around the selected type, including operand order.
    pub(in crate::module_graph) fn field_reference(
        result: CellId,
        marker: Option<CellNameKey>,
        fetch: &mut dyn ReadCells,
    ) -> Result<Option<(CellNameKey, Option<(CellFormula, usize)>)>> {
        use crate::semantic_plan::{identity::BuiltinKind, values::StaticType, Type};
        let node = fetch.cell(&result)?;
        let mut inner = result;
        let mut wrapper = None;
        if matches!(
            node.formula.operation,
            Operation::SetExpression {
                operator: crate::lua_boundary::SetOperator::PublicUnion,
                ..
            }
        ) && node.formula.inputs.len() == 2
        {
            for i in [0, 1] {
                let (CellInput::Cell(part), CellInput::Cell(other)) =
                    (&node.formula.inputs[i], &node.formula.inputs[1 - i])
                else {
                    continue;
                };
                let value = fetch.cell(other)?;
                if matches!(value.formula.operation, Operation::Set(_))
                    && matches!(&value.result.r#type, StaticType::Set(t) if *t == Type::builtin(BuiltinKind::Null))
                {
                    wrapper = Some((node.formula.clone(), i));
                    inner = *part;
                    break;
                }
            }
        }
        let key = match marker {
            Some(key) => key,
            None => match &fetch.cell(&inner)?.formula.operation {
                Operation::NamedValue { key, .. } => key.clone(),
                _ => return Ok(None),
            },
        };
        Ok(Some((key, wrapper)))
    }

    pub(in crate::module_graph) fn wrap_field_type(
        result: CellId,
        wrapper: Option<(CellFormula, usize)>,
    ) -> Result<CellId> {
        let Some((mut formula, index)) = wrapper else {
            return Ok(result);
        };
        formula.inputs[index] = CellInput::Cell(result);
        complete(formula)
    }

    // The result type of a direct reference to the complete key image
    // depends on the family and its exact versions, not on their payload.
    // Using the public Image as a type input would make a reference to
    // one's own keys depend on itself through the branch's declarations.
    // Keep the address as a Name input of SourceField. An alias can move
    // to another family or to an ordinary dimension on the next save.
    pub(in crate::module_graph) fn history_identity_type(
        key: &CellNameKey,
        names: &mut impl crate::semantic_plan::evaluation::ReadNames,
        fetch: &mut dyn ReadCells,
    ) -> Result<Option<CellId>> {
        let bindings = names.bindings(key)?;
        let [binding] = bindings.as_slice() else {
            return Ok(None);
        };
        let cell = binding.cell;
        if !matches!(
            fetch.cell(&cell)?.result.r#type,
            crate::semantic_plan::values::StaticType::Set(_)
        ) || !logical::domain(cell, fetch)?.is_some_and(|d| matches!(d.kind, logical::Kind::Identity | logical::Kind::Known))
        {
            return Ok(None);
        }
        let Some(input) = logical::source_history(cell, fetch)?
            .filter(|input| input.kind == logical::Kind::History)
        else {
            return Ok(None);
        };
        if input.contract.is_some() {
            if logical::domain(cell, fetch)?.is_some_and(|d| d.kind == logical::Kind::Known) {
                return Ok(Some(complete(recipe(Operation::ObjectType, [input.declaration]))?));
            }
            return Ok(None);
        }
        let history = complete(recipe(
            Operation::History,
            std::iter::once(input.declaration).chain(input.variants.values().copied()),
        ))?;
        if logical::domain(cell, fetch)?.is_some_and(|d| d.kind == logical::Kind::Known) {
            return Ok(Some(complete(recipe(Operation::KnownKeys, [history]))?));
        }
        for role in ["id", "revision"] {
            complete(logical::field(history, role))?;
        }
        let state = complete(logical::state_key(history)?)?;
        let key = complete(recipe(
            Operation::HistoryProjection("key".into()),
            [history, state],
        ))?;
        Ok(Some(complete(recipe(Operation::Image, [key]))?))
    }

    /// A local branch as the history holds it: the branch with the formulas
    /// its author prepared on it before the union. They are the fields the
    /// union takes from the branch (semantics §4.2). The generated projections
    /// of declared properties follow the branch and are never kept here.
    fn local_branch(variant: CellId, branch: CellId, fetch: &mut dyn ReadCells) -> Result<CellId> {
        let Some((_, fields)) = cell_operation::prepared_descriptor(
            fetch.cell(&variant)?.formula.clone(),
            |id| Ok(fetch.cell(id)?.formula.clone()),
        )?
        else {
            return Ok(branch);
        };
        let mut explicit = Vec::new();
        for (name, field) in fields {
            if !matches!(
                fetch.cell(&field)?.formula.operation,
                Operation::HistoryProjection(_)
            ) {
                explicit.push((name, field));
            }
        }
        if explicit.is_empty() {
            return Ok(branch);
        }
        complete(descriptor(branch, explicit))
    }

    /// Schema reads subscribe to each exact domain, including branches
    /// without any properties yet. A property can be added or withdrawn by
    /// another file without re-executing the file that called one_of.
    pub(in crate::module_graph) fn select_history_schema(
        formula: &mut CellFormula,
        fetch: &mut dyn ReadCells,
    ) -> Result<bool> {
        let mut variants = Vec::new();
        let mut subscriptions = Vec::new();
        let alternatives = if matches!(formula.operation, Operation::History) {
            let count = formula
                .inputs
                .iter()
                .filter(|input| matches!(input, CellInput::Name(_)))
                .count();
            if count == 0 {
                // A reference to the complete key type has no payload.
                return Ok(true);
            }
            &formula.inputs[1..=count]
        } else {
            &formula.inputs[..]
        };
        let mut plain = Vec::new();
        let mut can_be_history = true;
        for item in alternatives {
            let CellInput::Cell(variant) = item else {
                return Err("invalid one_of input".into());
            };
            let named = matches!(
                fetch.cell(variant)?.formula.operation,
                Operation::NamedValue { .. }
            );
            let branch = logical::unwrapped(*variant, fetch)?;
            let node = fetch.cell(&branch)?;
            plain.push(*variant);
            let Operation::HistoryBranch(label) = node.formula.operation else {
                can_be_history &= named;
                continue;
            };
            let Some(CellInput::Cell(owner)) = node.formula.inputs.first() else {
                return Err("history branch is missing its family".into());
            };
            let Some(domain) =
                crate::semantic_plan::domains::Domain::dimension_cell(&branch, fetch)?
            else {
                continue;
            };
            variants.push((label, if named { *variant } else { Self::local_branch(*variant, branch, fetch)? }, *owner));
            subscriptions.push(CellInput::Name(CellNameKey::Project(
                ProjectName::BranchFields(domain.key()?),
            )));
        }
        if variants.len() != alternatives.len() || variants.is_empty() {
            // Repetitions matter both for version labels in a history
            // and for one_of's pairwise disjointness contract.
            plain.sort_unstable();
            *formula = recipe(Operation::OneOf, plain);
            return Ok(can_be_history);
        }
        variants.sort_unstable();
        let family = variants[0].2;
        subscriptions.sort_by_key(|input| match input {
            CellInput::Name(key) => Some(key.clone()),
            _ => None,
        });
        // Old cells can still have users during replacement of a module.
        let mut properties = BTreeMap::new();
        for (label, variant, _) in &variants {
            for (namespace, name, id) in Self::declared_properties(*variant, fetch)? {
                properties.insert((*label, namespace, name), id);
            }
        }
        formula.operation = Operation::History;
        formula.inputs = std::iter::once(family)
            .chain(variants.into_iter().map(|(_, branch, _)| branch))
            .chain(properties.into_values())
            .map(CellInput::Cell)
            .chain(subscriptions)
            .collect();
        Ok(true)
    }

    /// The properties currently declared on a history branch, with the
    /// namespace of each declaration.
    pub(in crate::module_graph) fn declared_properties(
        variant: CellId,
        fetch: &mut dyn ReadCells,
    ) -> Result<Vec<(String, String, CellId)>> {
        let store = &crate::context::current().store;
        let mut properties = Vec::new();
        let mut owners = vec![logical::unwrapped(variant, fetch)?];
        while let Some(branch) = owners.pop() {
            for user in store.cell_users(&branch)? {
                let CellUser::Cell(id) = user else {
                    continue;
                };
                let node = fetch.cell(&id)?;
                if matches!(node.formula.operation, Operation::NamedValue { .. }) {
                    owners.push(id);
                    continue;
                }
                let Operation::SourceField { key, .. } = &node.formula.operation else {
                    continue;
                };
                if !matches!(node.formula.inputs.first(), Some(CellInput::Cell(owner)) if *owner == branch)
                {
                    continue;
                }
                let publication = key.name_key();
                let Some(binding) = store.cell_get_name(&publication)? else {
                    continue;
                };
                if binding.cell == id {
                    // A forward type reference may resolve via the keys
                    // of this very union. Its declaration keeps its own
                    // diagnostic until the Name and field are repaired.
                    if let Some(result) = node.formula.source_declared_type() {
                        let target = fetch.cell(&result)?;
                        if matches!(
                            target.result.r#type,
                            crate::semantic_plan::values::StaticType::Error
                        ) && Self::field_reference(result, None, fetch)?.is_some()
                        {
                            continue;
                        }
                    }
                    properties.push((key.namespace.clone(), key.name.clone(), id));
                }
            }
        }
        Ok(properties)
    }

    pub(super) fn known_keys(
        &mut self,
        site: &ExpressionSite,
        receiver: DimensionInput,
        argument_count: usize,
    ) -> Result<()> {
        if argument_count != 0 {
            return Err("known expects no arguments".into());
        }
        let receiver = self.syntax_cell(receiver)?;
        let store = &crate::context::current().store;
        let known = logical::known(receiver, &mut store.names(), &mut store.fetch())?;
        self.prepare_history(site, known, "known")
    }

    pub(super) fn history_current(
        &mut self,
        site: &ExpressionSite,
        receiver: DimensionInput,
        argument_count: usize,
    ) -> Result<()> {
        if argument_count != 0 {
            return Err("current expects no arguments".into());
        }
        let receiver = self.syntax_cell(receiver)?;
        let formula = crate::context::with(|c| logical::current(receiver, &mut c.store.fetch()))?;
        self.prepare_history(site, formula, "current")
    }

    fn prepare_history(
        &mut self,
        site: &ExpressionSite,
        formula: CellFormula,
        name: &str,
    ) -> Result<()> {
        self.prepare_history_with(site, formula, name, Vec::new())
    }

    fn prepare_history_with(
        &mut self,
        site: &ExpressionSite,
        formula: CellFormula,
        name: &str,
        own: Vec<(String, CellId)>,
    ) -> Result<()> {
        let cell = complete(formula.clone())?;
        if self.error_message(&cell)?.is_some() {
            if matches!(formula.operation, Operation::KnownKeys | Operation::Current | Operation::History) {
                self.complete_expression(site, name, descriptor(cell, vec![]))?;
                return self.record_local_dimension(site, site.location.clone());
            }
            return self.complete_expression(site, name, formula);
        }
        let mut fields = Self::history_projections(cell)?;
        fields.extend(own);
        self.complete_expression(site, name, descriptor(cell, fields))?;
        self.record_local_dimension(site, site.location.clone())
    }

    pub(in crate::module_graph) fn history_projections(
        cell: CellId,
    ) -> Result<Vec<(String, CellId)>> {
        let d = crate::context::with(|c| logical::domain(cell, &mut c.store.fetch()))?
            .ok_or("missing history definition")?;
        let mut fields = Vec::new();
        if d.state_key.is_some() {
            for role in ["id", "revision"] {
                complete(d.projection(role))?;
            }
            complete(logical::state_key(cell)?)?;
        }
        for field in d.fields.keys() {
            let projection = complete(d.projection(field))?;
            // The stable component remains an input of the state key. Only
            // the system ID is public under the spelling "id".
            if field != "id" {
                fields.push((field.clone(), projection));
            }
        }
        Ok(fields)
    }

    pub(super) fn prepare_history_image(
        &mut self,
        site: &ExpressionSite,
        image: CellId,
        names: Option<Vec<String>>,
    ) -> Result<()> {
        complete(logical::field(image, "id"))?;
        let mut fields = Vec::new();
        if let Some(names) = names {
            let [name] = names.as_slice() else {
                return Err("image expects one projection name for a history key".into());
            };
            if name == "_value" {
                return Err(crate::module_graph::REMOVED_VALUE.into());
            }
            if name == "id" {
                return Err(format!("reserved history image field {name}").into());
            }
            fields.push((
                name.clone(),
                complete(recipe(Operation::PreparedProjection(vec![]), [image]))?,
            ));
        }
        self.complete_expression(site, "image", descriptor(image, fields))?;
        self.record_local_dimension(site, site.location.clone())
    }

    /// A returned local descriptor has no metric names to retarget. Rebuild
    /// its generated fields from the new domain, keeping explicit formulas.
    pub(in crate::module_graph) fn refresh_history_descriptor(
        formula: &mut CellFormula,
    ) -> Result<()> {
        let Some((cell, fields)) = cell_operation::prepared_fields(formula) else {
            return Ok(());
        };
        let cell = *cell;
        let store = &crate::context::current().store;
        let node = store.require_cell(&cell)?;
        if !matches!(
            node.formula.operation,
            Operation::Image | Operation::KnownKeys | Operation::Current | Operation::History | Operation::FamilyHistory(_) | Operation::OneOf
        ) {
            return Ok(());
        }
        let mut next = Vec::new();
        for (name, id) in fields {
            if !matches!(
                store.require_cell(id)?.formula.operation,
                Operation::HistoryProjection(_)
            ) {
                next.push((name.to_owned(), *id));
            }
        }
        if matches!(
            node.result.r#type,
            crate::semantic_plan::values::StaticType::Set(_)
        ) {
            if let Some(d) = logical::domain(cell, &mut store.fetch())? {
                for name in d.fields.keys().filter(|name| *name != "id") {
                    next.push((name.clone(), complete(d.projection(name))?));
                }
            }
        }
        *formula = descriptor(cell, next);
        Ok(())
    }

    /// The batch is a nominal fact of this family. Its ID is only unique
    /// together with the generation. Export its scalar roles in the same
    /// transaction and the same metric namespace as the history projections.
    pub(in crate::module_graph) fn prepare_batch_fields(
        &self,
        history: CellId,
        namespace: Option<&str>,
        location: &DeclarationLocation,
    ) -> Result<Vec<(MetricDeclKey, CellId)>> {
        let d = crate::context::with(|c| logical::domain(history, &mut c.store.fetch()))?
            .ok_or("missing history definition")?;
        let batch = complete(recipe(Operation::HistoryBatch, [d.declaration]))?;
        let destination = match namespace {
            Some(ns) => ns.to_owned(),
            None => self.default_metric_namespace(&location.path)?,
        };
        let store = &crate::context::current().store;
        let key = store
            .cell_dimension_domain(&batch)?
            .ok_or("missing history batch")?
            .key()?;
        let mut fields = Vec::new();
        for (name, field) in logical::BATCH_FIELDS {
            let cell = complete(logical::field(batch, field))?;
            let role = MetricDeclKey {
                namespace: destination.clone(),
                name: name.into(),
                domain: key,
            };
            let address = role.name_key();
            // Two histories over different branch selections of one family
            // refer to the same batch registry, even in one namespace.
            if !store
                .cell_get_name(&address)?
                .is_some_and(|binding| binding.cell == cell)
            {
                store.cell_check_metric_declaration(&role)?;
            }
            fields.push((role, cell));
        }
        Ok(fields)
    }
}

/// The namespace of the property that a history branch declares under `name`.
pub(super) fn declared_on_branch(
    domain: CellId,
    name: &str,
    fetch: &mut dyn ReadCells,
) -> Result<Option<String>> {
    let branch = logical::unwrapped(domain, fetch)?;
    if !matches!(fetch.cell(&branch)?.formula.operation, Operation::HistoryBranch(_)) {
        return Ok(None);
    }
    Ok(Graph::declared_properties(branch, fetch)?
        .into_iter()
        .find(|(_, declared, _)| declared == name)
        .map(|(namespace, _, _)| namespace))
}
