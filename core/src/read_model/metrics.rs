//! Terminal saved metrics are described from owned results. No native source or
//! expression reconstruction, physical binding, publication, or reader writes.
use super::*;
#[cfg(test)]
use crate::formula::ExpressionKind;
use crate::semantic_plan::{
    evaluation::Selection,
    values::{StaticType, Value as OwnedValue},
};
use crate::storage::cell_operation::{
    AccessScope, Argument, Datum, Interface, Member, Method, Operation,
};
pub(super) fn metric_packet(
    store: &Store,
    engine: &crate::Engine,
    types: &TypePresentation,
    cell: &crate::storage::CellId,
    name: &str,
    path: &str,
    binding: Option<&BindingView>,
) -> Result<Option<ExpressionView>, CoreError> {
    let scope = crate::lua_boundary::DisplayScope {
        path: Some(path.into()),
        ..Default::default()
    };
    cell_packet(store, engine, types, cell, name, &scope, binding)
}
pub(super) fn cell_packet(
    store: &Store,
    engine: &crate::Engine,
    types: &TypePresentation,
    cell: &crate::storage::CellId,
    reference_name: &str,
    scope: &crate::lua_boundary::DisplayScope,
    binding: Option<&BindingView>,
) -> Result<Option<ExpressionView>, CoreError> {
    let completed = store.require_result(cell)?;
    if !matches!(
        completed.value,
        OwnedValue::Metric(_) | OwnedValue::Set { .. } | OwnedValue::Error(_)
    ) {
        return Ok(None);
    }
    // An object reference keeps its source spelling. A selected metric keeps
    // its effective Name, including any rename applied by the file's view.
    let name = if matches!(completed.value, OwnedValue::Metric(_)) {
        binding.map_or(reference_name, |binding| binding.effective_name.as_str())
    } else {
        reference_name
    };
    let selection = engine.with(|| crate::dimension_display::select(store, cell, scope))?;
    let declare = matches!(completed.value, OwnedValue::Set { .. })
        && crate::semantic_plan::evaluation::is_base_declaration(*cell, false, &mut store.fetch())?;
    metric_view(
        store,
        engine,
        types,
        cell,
        &completed,
        &mut store.fetch(),
        name,
        binding,
        &selection,
        scope.path.as_deref(),
        declare,
    )
}
fn metric_view(
    store: &Store,
    engine: &crate::Engine,
    types: &TypePresentation,
    receiver: &crate::storage::CellId,
    completed: &crate::semantic_plan::values::Completed,
    fetch: &mut dyn crate::storage::ReadCells,
    name: &str,
    binding: Option<&BindingView>,
    selection: &Selection,
    path: Option<&str>,
    declare: bool,
) -> Result<Option<ExpressionView>, CoreError> {
    if let OwnedValue::Error(cause) = &completed.value {
        return Err(cause.clone().into());
    }
    let (result_type, domain_type, mut shape, invertible, dimension) =
        match (&completed.value, &completed.r#type) {
            (OwnedValue::Metric(plan), StaticType::Metric(dtype)) => (
                &dtype.result,
                Some(&dtype.domain),
                plan.shape,
                plan.unique,
                false,
            ),
            (OwnedValue::Set { .. }, StaticType::Set(dtype)) => {
                (dtype, None, crate::model::MetricShape::Scalar, false, true)
            }
            _ => return Ok(None),
        };
    let result = if dimension && binding.is_some() {
        types.describe_type(result_type, None)?
    } else {
        types.owned(engine, store, result_type)?
    };
    let domain = domain_type
        .map(|domain| types.owned(engine, store, domain))
        .transpose()?;
    let storage = result_type.storage_kind()?;
    if dimension && storage == crate::storage_kind::StorageKind::Record {
        shape = crate::model::MetricShape::Row;
    }
    let groups = crate::semantics::storage_capabilities(result_type, storage);
    let (functions, common_functions) = crate::operations::Methods {
        groups: &groups,
        shape,
        storage,
        dimension,
        declare,
        temporal: None,
    }
    .describe();
    let mut metrics = Vec::new();
    let mut evaluator = crate::semantic_plan::evaluation::Evaluator::new(&store.sdk_types())?;
    for member in selection.members(store, path, crate::AmbiguityContext::Expression) {
        let member = member?;
        let selected = fetch.cell(member.cell)?;
        // An invalid declaration has no type to offer for completion.
        // Reading it directly still reports its original cause.
        if !matches!(selected.result.r#type, StaticType::Metric(_)) {
            continue;
        }
        let analysis =
            evaluator.member_analysis(receiver, completed, member.cell, &selected.result, fetch)?;
        let result = types.owned(engine, store, &analysis.returns)?;
        let binding = selection_binding(store, member.key, member.cell, member.name, path)?;
        metrics.push(MetricMember {
            name: member.name.into(),
            type_label: result.name,
            definition: binding.definition.clone(),
            description: binding.description.clone(),
            binding,
            applicability: member.applicability,
        });
    }
    let descriptor = SymbolicView {
        name: name.into(),
        r#type: result,
        domain,
        invertible,
        metrics,
        functions,
        common_functions,
        declaration: binding.map(|binding| SymbolicDeclaration {
            definition: binding.definition.clone(),
            description: binding.description.clone(),
            binding: binding.clone(),
        }),
    };
    Ok(Some(if dimension {
        ExpressionView::Dimension(descriptor)
    } else {
        ExpressionView::Metric(descriptor)
    }))
}

pub(crate) struct SelectedMember<'a> {
    pub name: &'a str,
    pub key: Option<&'a Key>,
    pub cell: &'a crate::storage::CellId,
    pub applicability: Applicability,
}

impl Selection {
    /// Iterate only unambiguous interface members. Preserve the consumer's
    /// diagnostic context and stop at the first failure in display order.
    pub(crate) fn members<'a>(
        &'a self,
        store: &'a Store,
        path: Option<&'a str>,
        context: crate::AmbiguityContext,
    ) -> impl Iterator<Item = Result<SelectedMember<'a>, CoreError>> + 'a {
        self.response
            .entries()
            .into_iter()
            .flatten()
            .filter(|(_, entry)| !entry.best.is_empty())
            .map(move |(name, entry)| {
                let [candidate] = entry.best.as_slice() else {
                    return Err(metric_ambiguity(
                        store,
                        &self.candidates,
                        &entry.best,
                        name,
                        path,
                        context,
                    )?);
                };
                let (key, cell) = &self.candidates[candidate.id - 1];
                Ok(SelectedMember {
                    name,
                    key: key.as_ref(),
                    cell,
                    applicability: if entry.full {
                        Applicability::Full
                    } else {
                        Applicability::Partial
                    },
                })
            })
    }
}

fn candidate_metadata(
    store: &Store,
    key: &crate::storage::CellNameKey,
    cell: &crate::storage::CellId,
) -> Result<NameMetadata, CoreError> {
    store
        .cell_get_name(&key)?
        .into_iter()
        .find(|candidate| candidate.cell == *cell)
        .map(|candidate| candidate.metadata)
        .ok_or_else(|| "missing editor candidate".into())
}

pub(crate) fn selection_binding(
    store: &Store,
    key: Option<&Key>,
    cell: &crate::storage::CellId,
    name: &str,
    path: Option<&str>,
) -> Result<BindingView, CoreError> {
    if let Some(key) = key {
        let metadata = candidate_metadata(store, key, cell)?;
        return Ok(binding_descriptor(key, cell, name, &metadata, path));
    }
    Ok(BindingView {
        cell: cell.to_string(),
        namespace: String::new(),
        domain: None,
        exported_name: name.into(),
        effective_name: name.into(),
        imported_in: None,
        definition: None,
        description: None,
    })
}

fn metric_ambiguity(
    store: &Store,
    candidates: &[(Option<Key>, crate::storage::CellId)],
    best: &[crate::dimensions::Candidate],
    name: &str,
    path: Option<&str>,
    context: crate::AmbiguityContext,
) -> Result<CoreError, CoreError> {
    let candidates = best
        .iter()
        .map(|candidate| {
            let (key, cell) = &candidates[candidate.id - 1];
            let mut binding = selection_binding(store, key.as_ref(), cell, name, path)?;
            {
                let same_name = candidates
                    .iter()
                    .filter(|(other, _)| {
                        other.as_ref().and_then(|key| key.member())
                            == key.as_ref().and_then(|key| key.member())
                    })
                    .count();
                if same_name > 1 {
                    if let StaticType::Metric(dtype) = store.require_result(cell)?.r#type {
                        let domain = TypePresentation::active(path.unwrap_or(""))?
                            .with_definitions(store, &dtype.domain)?
                            .name;
                        binding.exported_name = format!("{domain}.{}", binding.exported_name);
                    }
                }
            }
            if matches!(context, crate::AmbiguityContext::DimensionDisplay) {
                binding.definition = binding
                    .definition
                    .filter(|place| store.diagnostic_place(place).is_some());
                if let Some(place) = &mut binding.definition {
                    place.path = store.canonical_file_path(&place.path);
                }
            }
            Ok(binding)
        })
        .collect::<Result<Vec<_>, CoreError>>()?;
    Ok(CoreError::Read(crate::ReadFailure::AmbiguousMetric {
        name: name.into(),
        context,
        candidates,
    }))
}

/// The saved evaluator is also the AST reader: request-local formulas use the
/// same selector and kernels as construction, and never publish Cells or Names.
struct Reader<'a> {
    store: &'a Store,
    evaluator: crate::semantic_plan::evaluation::Evaluator,
    views: crate::storage::LocalCells,
    path: &'a str,
}
impl Reader<'_> {
    fn fetch(
        &self,
        cell: &crate::storage::CellId,
    ) -> Result<
        (
            crate::storage::CellFormula,
            crate::semantic_plan::values::Completed,
        ),
        CoreError,
    > {
        let mut overlay = crate::storage::CellOverlay {
            store: self.store,
            local: &self.views,
        };
        crate::storage::ReadCells::read(&mut overlay, cell)
    }
    fn evaluate(
        &mut self,
        formula: crate::storage::CellFormula,
    ) -> Result<crate::storage::CellId, CoreError> {
        let (id, _) = self.store.temporary_cell(&mut self.evaluator, &mut self.views, formula)?;
        Ok(id)
    }
    fn scope(
        &mut self,
        namespace: Option<&str>,
    ) -> Result<Vec<crate::storage::CellInput>, CoreError> {
        use crate::storage::{CellFormula, CellInput};
        let Some(namespace) = namespace else {
            return Ok(Vec::new());
        };
        let context = crate::scope::FileScope {
            imports: vec![crate::scope::Import {
                namespace: namespace.into(),
                views: vec![],
            }],
        };
        Ok(vec![CellInput::Cell(self.evaluate(CellFormula {
            operation: Operation::Scope(context.clone()),
            inputs: vec![],
        })?)])
    }
    fn select(
        &mut self,
        current: crate::storage::CellId,
        name: Option<&str>,
        namespace: Option<&str>,
    ) -> Result<crate::semantic_plan::evaluation::Selection, CoreError> {
        use crate::storage::{CellFormula, CellInput, CellNameKey};
        let scope = CellNameKey::FileScope(self.store.canonical_file_path(self.path));
        let inputs = std::iter::once(CellInput::Cell(current))
            .chain(self.scope(namespace)?)
            .collect();
        let access = AccessScope {
            key: scope,
            qualified: namespace.is_some(),
        };
        let operation = match name {
            Some(name) => Operation::Member(Member {
                name: Some(name.into()),
                scope: Some(access),
                ..Default::default()
            }),
            None => Operation::Interface(Interface::new(access)),
        };
        let formula = CellFormula { operation, inputs };
        let store = self.store;
        let views = &self.views;
        self.evaluator.select_decision(
            &formula,
            |key| store.cell_selector_bindings(key),
            crate::storage::CellOverlay {
                store,
                local: views,
            },
        )
    }
    fn member(
        &mut self,
        current: crate::storage::CellId,
        name: &str,
        namespace: Option<&str>,
    ) -> Result<(crate::storage::CellId, Option<BindingView>), CoreError> {
        let decision = self.select(current, Some(name), namespace)?;
        let mut binding = None;
        if decision.names.len() == 1 && !decision.formula.operation.is_projection() {
            let (key, cell) = &decision.names[0];
            if let Some(candidate) = self
                .store
                .cell_get_name(&key)?
                .into_iter()
                .find(|candidate| candidate.cell == *cell)
            {
                binding = Some(binding_descriptor(
                    key,
                    cell,
                    name,
                    &candidate.metadata,
                    Some(self.path),
                ));
            }
        }
        Ok((self.evaluate(decision.formula)?, binding))
    }
    fn reference(
        &mut self,
        reference: &Reference,
        depth: usize,
    ) -> Result<(crate::storage::CellId, Option<BindingView>), CoreError> {
        use crate::storage::{CellFormula, CellInput};
        if depth > 32 {
            return Err("saved AST expression budget exceeded".into());
        }
        let (operation, inputs) = match reference {
            Reference::Unary { operand } => (
                Operation::Unary(crate::Operator::Subtract),
                vec![CellInput::Cell(self.reference(operand, depth + 1)?.0)],
            ),
            Reference::Call {
                method,
                receiver,
                arguments,
            } => {
                let mut inputs = vec![CellInput::Cell(self.reference(receiver, depth + 1)?.0)];
                let mut call_arguments = Vec::new();
                for argument in arguments {
                    call_arguments.push(if let Some(literal) = ast_literal(argument) {
                        Argument::Scalar(literal)
                    } else {
                        let index = inputs.len();
                        inputs.push(CellInput::Cell(self.reference(argument, depth + 1)?.0));
                        Argument::Input(index)
                    });
                }
                let operation = match method.as_str() {
                    "defined" if call_arguments.is_empty() => Operation::Defined,
                    "witness" if call_arguments.is_empty() => Operation::Witness,
                    method => Operation::Call {
                        method: Method::from_name(method).ok_or("unknown saved AST method")?,
                        arguments: call_arguments,
                    },
                };
                (operation, inputs)
            }
            Reference::Binary { operator, operands } => {
                let mut inputs = Vec::new();
                let mut slots = [None, None];
                for (slot, operand) in slots.iter_mut().zip(operands) {
                    *slot = ast_literal(operand);
                    if slot.is_none() {
                        inputs.push(CellInput::Cell(self.reference(operand, depth + 1)?.0));
                    }
                }
                let BinaryOperator::Scalar(operator) = operator else {
                    return Err("unsupported saved AST operator ^".into());
                };
                (
                    Operation::Binary {
                        operator: *operator,
                        operands: slots,
                    },
                    inputs,
                )
            }
            Reference::Member { receiver, name } => {
                let receiver = self.reference(receiver, depth + 1)?.0;
                return self.member(receiver, name, None);
            }
            Reference::Namespace {
                namespace,
                members,
                qualification,
            } => {
                let namespace = self.namespace(namespace)?;
                let Some((name, members)) = members.split_first() else {
                    return Err("missing saved object".into());
                };
                // `ns.TABLE.name` reads the metric of the set stored by the table.
                let table = super::published_tables(self.store, &namespace)?
                    .into_iter()
                    .find(|(table, _)| table == name);
                let object = match table {
                    Some((_, table)) => table.domain(self.store)?,
                    None => {
                        self.store
                            .cell_get_name(&Key::object(&namespace, name))?
                            .ok_or("saved object name is missing or ambiguous")?
                            .cell
                    }
                };
                let qualification = qualification
                    .as_ref()
                    .map(|value| self.namespace(value))
                    .transpose()?;
                return self.chain(object, members, qualification.as_deref());
            }
            Reference::LocalDimension {
                constructor_line,
                before_line,
            } => {
                let cell = self
                    .store
                    .cell_local_dimension(self.path, *constructor_line, *before_line)?
                    .ok_or_else(|| {
                        CoreError::UnavailableReference(
                            "no unique saved local dimension at the declaration".into(),
                        )
                    })?;
                return Ok((cell, None));
            }
            Reference::Qualified { receiver, .. } => return self.reference(receiver, depth),
            // `t.name` reads the metric `name` of the set stored by `t`.
            Reference::Table { domain, .. } => {
                return Ok((self.reference(domain, depth + 1)?.0, None))
            }
            Reference::Literal(_) | Reference::LuaGlobal(_) => {
                return Err("missing saved members".into())
            }
        };
        Ok((self.evaluate(CellFormula { operation, inputs })?, None))
    }

    fn namespace(&self, namespace: &Namespace) -> Result<String, CoreError> {
        namespace_address(self.store, self.path, namespace)?
            .ok_or_else(|| CoreError::UnavailableReference("stale module namespace".into()))
    }

    fn chain(
        &mut self,
        mut current: crate::storage::CellId,
        members: &[String],
        namespace: Option<&str>,
    ) -> Result<(crate::storage::CellId, Option<BindingView>), CoreError> {
        let mut binding = None;
        for name in members {
            (current, binding) = self.member(current, name, namespace)?;
        }
        Ok((current, binding))
    }

    fn view(
        &mut self,
        engine: &crate::Engine,
        types: &TypePresentation,
        current: crate::storage::CellId,
        binding: Option<BindingView>,
        namespace: Option<&str>,
        name: &str,
    ) -> Result<ExpressionView, CoreError> {
        let decision = self.select(current.clone(), None, namespace)?;
        let completed = self.fetch(&current)?.1;
        let declare = matches!(completed.value, OwnedValue::Set { .. })
            && crate::semantic_plan::evaluation::is_base_declaration(
                current,
                false,
                &mut crate::storage::CellOverlay {
                    store: self.store,
                    local: &self.views,
                },
            )?;
        metric_view(
            self.store,
            engine,
            types,
            &current,
            &completed,
            &mut crate::storage::CellOverlay {
                store: self.store,
                local: &self.views,
            },
            name,
            binding.as_ref(),
            &decision,
            Some(self.path),
            declare,
        )?
        .ok_or_else(|| CoreError::Internal("saved AST has no metric view".into()))
    }
}

fn ast_literal(argument: &Reference) -> Option<Datum> {
    match argument {
        Reference::Literal(value) => Some(value.clone()),
        _ => None,
    }
}

pub(super) fn read_reference(
    store: &Store,
    engine: &crate::Engine,
    types: &TypePresentation,
    reference: &Reference,
    path: &str,
    name: &str,
) -> Result<ExpressionView, CoreError> {
    let mut reader = Reader {
        store,
        evaluator: engine.with(crate::module_graph::cell_evaluator)?,
        views: Default::default(),
        path,
    };
    let (current, binding) = reader.reference(reference, 0)?;
    let namespace = match reference {
        Reference::Qualified { qualification, .. } => Some(reader.namespace(qualification)?),
        _ => None,
    };
    reader.view(engine, types, current, binding, namespace.as_deref(), name)
}

/// The presentation of a table apart from its rows.
pub(super) struct TableHeader {
    pub name: String,
    pub storage: String,
    pub binding: Option<String>,
    pub definition: Option<crate::lua_boundary::DeclarationLocation>,
    pub columns: Vec<String>,
}

/// The set whose facts are the rows of a table.
pub(super) enum TableRows<'a> {
    Reference(&'a Reference),
    Cell(crate::storage::CellId),
}

pub(super) fn read_table(
    store: &Store,
    engine: &crate::Engine,
    types: &TypePresentation,
    rows: TableRows<'_>,
    path: &str,
    header: TableHeader,
) -> Result<ExpressionView, CoreError> {
    let mut reader = Reader {
        store,
        evaluator: engine.with(crate::module_graph::cell_evaluator)?,
        views: Default::default(),
        path,
    };
    let (current, binding) = match rows {
        TableRows::Reference(reference) => reader.reference(reference, 0)?,
        TableRows::Cell(cell) => (cell, None),
    };
    let ExpressionView::Dimension(rows) =
        reader.view(engine, types, current, binding, None, &header.name)?
    else {
        return Err(CoreError::UnavailableReference(
            "the rows of a table are not a dimension".into(),
        ));
    };
    Ok(ExpressionView::Table(TableView {
        name: header.name,
        storage: header.storage,
        binding: header.binding,
        definition: header.definition,
        columns: header.columns,
        rows,
        methods: TableView::methods(),
    }))
}

pub(super) fn read_chain(
    store: &Store,
    engine: &crate::Engine,
    types: &TypePresentation,
    root: &crate::storage::CellId,
    members: &[String],
    path: &str,
    namespace: Option<&str>,
) -> Result<ExpressionView, CoreError> {
    let mut reader = Reader {
        store,
        evaluator: engine.with(crate::module_graph::cell_evaluator)?,
        views: Default::default(),
        path,
    };
    let (current, binding) = reader.chain(root.clone(), members, namespace)?;
    reader.view(
        engine,
        types,
        current,
        binding,
        namespace,
        members.last().map_or("", String::as_str),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        semantic_plan::{
            identity::{BaseIdentity, BuiltinKind},
            values::{Completed, MetricPlan, MetricType, Source},
            Expr, Type,
        },
        storage::{CellFormula, CellName},
    };
    #[test]
    fn terminal_metric_reads_preserve_current_names_without_writes_or_bindings() {
        let owner = crate::Engine::memory().unwrap();
        let number = Type::Base(BaseIdentity::Builtin(BuiltinKind::Number));
        let domain_type = Type::Base(BaseIdentity::Declared(
            crate::semantic_plan::identity::NominalDeclKey {
                namespace: "sample".into(),
                name: "Input".into(),
            },
        ));
        let cell = owner.with(|| {
            owner.0.command(crate::Transaction::Begin).unwrap();
            let declared = owner
                .0
                .store
                .cell_put(&CellFormula {
                    operation: Operation::fixture(
                        "domain-fixture".into(),
                        crate::storage::cell_operation::Datum::String("sample.Input".into()),
                    ),
                    inputs: vec![],
                })
                .unwrap();
            owner
                .0
                .store
                .cell_complete(
                    &declared,
                    &Completed::new(
                        OwnedValue::Set {
                            plan: crate::semantic_plan::values::SetPlan::Static(
                                domain_type.clone(),
                            ),
                            source: None,
                        },
                        StaticType::Set(domain_type.clone()),
                    )
                    .unwrap(),
                )
                .unwrap();
            owner
                .0
                .store
                .cell_bind(
                    "sample",
                    "Input",
                    &CellName {
                        source: None,
                        cell: declared,
                        metadata: NameMetadata::fixture(
                            "fixture",
                            Some(DeclarationLocation {
                                path: "/sample.lua".into(),
                                line: 3,
                            }),
                            None,
                        ),
                    },
                )
                .unwrap();
            let cell = owner
                .0
                .store
                .cell_put(&CellFormula {
                    operation: Operation::fixture(
                        "saved-metric-read-fixture".into(),
                        crate::storage::cell_operation::Datum::Integer(7),
                    ),
                    inputs: vec![],
                })
                .unwrap();
            let expression = Expr::Node(Box::new(crate::formula::Expression {
                meta: Default::default(),
                kind: ExpressionKind::Literal { value: 7.into() },
            }));
            owner
                .0
                .store
                .cell_complete(
                    &cell,
                    &Completed::new(
                        OwnedValue::Metric(MetricPlan {
                            shape: crate::model::MetricShape::Scalar,
                            source: Source::Nominal {
                                domain: domain_type.clone(),
                            },
                            expression,
                            properties: crate::metric_properties::Properties { nullable: false },
                            unique: false,
                        }),
                        StaticType::Metric(MetricType {
                            domain: domain_type.clone(),
                            result: number.clone(),
                        }),
                    )
                    .unwrap(),
                )
                .unwrap();
            for name in ["first", "second"] {
                owner
                    .0
                    .store
                    .cell_bind(
                        "sample",
                        name,
                        &CellName {
                            source: None,
                            cell: cell.clone(),
                            metadata: NameMetadata::fixture(
                                "fixture",
                                Some(DeclarationLocation {
                                    path: "/sample.lua".into(),
                                    line: 1,
                                }),
                                Some(name.into()),
                            ),
                        },
                    )
                    .unwrap();
            }
            let scope = crate::scope::FileScope::default();
            let formula = CellFormula {
                operation: Operation::Scope(scope.clone()),
                inputs: vec![],
            };
            let scope_cell = owner.0.store.cell_put(&formula).unwrap();
            owner
                .0
                .store
                .cell_complete(
                    &scope_cell,
                    &Completed::new(OwnedValue::Scope(scope), StaticType::Scope).unwrap(),
                )
                .unwrap();
            owner
                .0
                .store
                .cell_put_name(
                    &Key::FileScope(("/sample.lua").into()),
                    &CellName {
                        source: None,
                        cell: scope_cell,
                        metadata: crate::storage::NameMetadata::fixture("fixture", None, None),
                    },
                )
                .unwrap();
            owner.0.command(crate::Transaction::Commit).unwrap();
            cell
        });
        let reader = Store::reader(&owner.published().unwrap()).unwrap();
        let engine = crate::Engine(std::rc::Rc::new(crate::context::CoreContext::new(
            reader.clone(),
        )));
        engine.with(|| {
            let types = TypePresentation::default();
            let before = reader.stats();
            for name in ["first", "second"] {
                let key = crate::storage::CellNameKey::object("sample", name);
                let selected = reader.cell_get_name(&key).unwrap().unwrap();
                let binding =
                    binding_descriptor(&key, &selected.cell, name, &selected.metadata, None);
                let packet = metric_packet(
                    &reader,
                    &engine,
                    &types,
                    &cell,
                    name,
                    "/sample.lua",
                    Some(&binding),
                )
                .unwrap()
                .unwrap();
                let doc = serde_json::to_value(&packet).unwrap();
                assert_eq!(doc["type"]["name"], "Number");
                assert_eq!(doc["domain"]["name"], "Input");
                assert_eq!(
                    doc["domain"]["definition"],
                    json!({"path":"/sample.lua","line":3})
                );
                assert_eq!(doc["description"], name);
                assert_eq!(doc["binding"]["exported_name"], name);
                assert!(doc["functions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|entry| entry["name"] == "abs"));
                assert!(doc["commonFunctions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|entry| entry["name"] == "sum"));
                assert_eq!(
                    doc,
                    serde_json::to_value(
                        metric_packet(
                            &reader,
                            &engine,
                            &types,
                            &cell,
                            name,
                            "/sample.lua",
                            Some(&binding)
                        )
                        .unwrap()
                        .unwrap()
                    )
                    .unwrap()
                );
            }
            let after = reader.stats();
            assert_eq!(before.object_writes, after.object_writes);
            assert_eq!(before.record_write_bytes, after.record_write_bytes);
            assert_eq!(before.cells_created, after.cells_created);
        });

        owner.with(|| {
            owner.0.command(crate::Transaction::Begin).unwrap();
            let other = Type::Base(BaseIdentity::Declared(
                crate::semantic_plan::identity::NominalDeclKey {
                    namespace: "sample".into(),
                    name: "Other".into(),
                },
            ));
            let cell = owner
                .0
                .store
                .cell_put(&CellFormula {
                    operation: Operation::fixture(
                        "domain-fixture".into(),
                        crate::storage::cell_operation::Datum::String("sample.Other".into()),
                    ),
                    inputs: vec![],
                })
                .unwrap();
            owner
                .0
                .store
                .cell_complete(
                    &cell,
                    &Completed::new(
                        OwnedValue::Set {
                            plan: crate::semantic_plan::values::SetPlan::Static(other.clone()),
                            source: None,
                        },
                        StaticType::Set(other),
                    )
                    .unwrap(),
                )
                .unwrap();
            owner.0.store.cell_unbind("sample", "Input").unwrap();
            owner
                .0
                .store
                .cell_bind(
                    "sample",
                    "Input",
                    &CellName {
                        source: None,
                        cell,
                        metadata: NameMetadata::fixture(
                            "fixture",
                            Some(DeclarationLocation {
                                path: "/unrelated.lua".into(),
                                line: 99,
                            }),
                            None,
                        ),
                    },
                )
                .unwrap();
            owner.0.command(crate::Transaction::Commit).unwrap();
        });
        let retargeted = Store::reader(&owner.published().unwrap()).unwrap();
        let engine = crate::Engine(std::rc::Rc::new(crate::context::CoreContext::new(
            retargeted.clone(),
        )));
        engine.with(|| {
            let types = TypePresentation::default();
            let described = types.owned(&engine, &retargeted, &domain_type).unwrap();
            assert!(
                described.definition.is_none(),
                "a retargeted Name must not link the old type to an unrelated declaration"
            );
        });
    }
}
