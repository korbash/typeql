//! Terminal saved metrics are described from owned results. No native source or
//! expression reconstruction, physical binding, publication, or reader writes.
use super::*;
#[cfg(test)]
use crate::formula::ExpressionKind;
use crate::semantic_plan::{
    evaluation::{identity::IdentityProjection, Selection},
    values::{StaticType, Value as OwnedValue},
};
use crate::storage::cell_operation::{
    AccessScope, Argument, Datum, Interface, Member, Method, Operation,
};
pub(super) fn metric_packet(
    store: &Store,
    types: &TypePresentation<'_>,
    cell: &crate::storage::CellId,
    name: &str,
    path: &str,
    binding: Option<&BindingView>,
) -> Result<Option<ExpressionView>, CoreError> {
    let scope = crate::lua_boundary::DisplayScope {
        path: Some(path.into()),
        ..Default::default()
    };
    cell_packet(store, types, cell, name, &scope, binding)
}
pub(super) fn cell_packet(
    store: &Store,
    types: &TypePresentation<'_>,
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
    let selection = crate::dimension_display::select(store, cell, scope)?;
    let declare = matches!(completed.value, OwnedValue::Set { .. })
        && crate::semantic_plan::evaluation::is_base_declaration(*cell, false, &mut store.fetch())?;
    metric_view(
        store,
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
pub(super) fn metric_view(
    store: &Store,
    types: &TypePresentation<'_>,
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
        types.with_definitions(result_type)?
    };
    let domain = domain_type
        .map(|domain| types.with_definitions(domain))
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
        history: if dimension {
            crate::history::domain(*receiver, fetch)?.map(|domain| domain.kind)
        } else {
            None
        },
        temporal: None,
    }
    .describe();
    let mut metrics = Vec::new();
    let mut evaluator = crate::semantic_plan::evaluation::Evaluator::new(&store.sdk_types())?;
    for member in selection.members(store, path, crate::AmbiguityContext::Expression) {
        let member = member?;
        let (returns, binding) = if member.parts.is_empty() {
            let selected = fetch.cell(member.cell)?;
            // An invalid declaration has no type to offer for completion.
            // Reading it directly still reports its original cause.
            if !matches!(selected.result.r#type, StaticType::Metric(_)) {
                continue;
            }
            let analysis = evaluator.member_analysis(
                receiver,
                completed,
                member.cell,
                &selected.result,
                fetch,
            )?;
            (
                analysis.returns,
                selection_binding(store, member.key, member.cell, member.name, path)?,
            )
        } else {
            let formula = member.application(*receiver);
            let result = evaluator.evaluate(&formula, &mut *fetch)?;
            let StaticType::Metric(metric) = result.r#type else {
                continue;
            };
            (
                metric.result,
                selection_binding(store, None, &formula.id()?, member.name, path)?,
            )
        };
        let result = types.with_definitions(&returns)?;
        metrics.push(MetricMember {
            name: member.name.into(),
            type_label: result.name,
            definition: binding.definition.clone(),
            description: binding.description.clone(),
            binding,
            applicability: member.applicability,
        });
    }
    let mut system_id = false;
    let mut roles = BTreeMap::new();
    if result_type.has_product_type() {
        let null = crate::semantic_plan::Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
        if let Some(fields) = result_type.product_layout(&null)? {
            system_id = crate::semantic_plan::identity::is_system_id(&fields);
            if !dimension && !system_id {
                for field in fields.iter().filter(|field| {
                    crate::semantics::identifier(&field.name)
                }) {
                    roles.insert(field.name.clone(), types.describe_type(&field.dtype, None)?.name);
                }
            }
        }
    }
    let descriptor = SymbolicView {
        name: name.into(),
        r#type: result,
        domain,
        invertible,
        system_id,
        roles,
        metrics,
        functions,
        common_functions,
        declaration: binding.map(|binding| SymbolicDeclaration {
            formula: None,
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
    pub parts: Vec<crate::storage::CellId>,
    pub applicability: Applicability,
}

impl SelectedMember<'_> {
    pub(crate) fn application(
        &self,
        receiver: crate::storage::CellId,
    ) -> crate::storage::CellFormula {
        use crate::storage::CellFormula;
        if self.parts.is_empty() {
            CellFormula::application(receiver, *self.cell)
        } else {
            let metrics = std::iter::once(*self.cell).chain(self.parts.iter().copied());
            CellFormula::piecewise_application(receiver, metrics)
        }
    }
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
                    parts: candidate
                        .parts
                        .iter()
                        .map(|id| self.candidates[id - 1].1)
                        .collect(),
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
    if let Some(candidate) = store.cell_get_name(key)? {
        if let Some(cause) = store.registration_failure(key, &candidate)? {
            return Err(cause.into());
        }
        if candidate.cell == *cell {
            return Ok(candidate.metadata);
        }
    }
    Err("missing editor candidate".into())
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
        return Ok(binding_descriptor(store, key, cell, name, &metadata, path));
    }
    Ok(BindingView {
        // A local prepared field has no saved address to recover the
        // original spelling from when rendering its body for hover.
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
        .flat_map(|candidate| candidate.ids())
        .map(|id| {
            let (key, cell) = &candidates[id - 1];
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
                        let domain = TypePresentation::current(store.names(), path.unwrap_or(""))?
                            .with_definitions(&dtype.domain)?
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
impl crate::storage::ReadCells for Reader<'_> {
    fn cell(&mut self, id: &CellId) -> Result<Arc<crate::storage::GraphCell>, CoreError> {
        let mut overlay = crate::storage::CellOverlay {
            store: self.store,
            local: &self.views,
        };
        crate::storage::ReadCells::cell(&mut overlay, id)
    }

    fn builtin_types(&self) -> Option<crate::temporal::Types> {
        Some(self.store.sdk_types().clone())
    }
}

impl IdentityProjection for Reader<'_> {
    fn complete(&mut self, formula: crate::storage::CellFormula) -> Result<CellId, CoreError> {
        self.evaluate(formula)
    }

    fn key_selection(
        &self,
        receiver: CellId,
        roots: &[crate::semantic_plan::identity::NominalDeclKey],
        history: &std::collections::BTreeMap<
            crate::semantic_plan::identity::NominalDeclKey,
            CellId,
        >,
    ) -> Result<Selection, CoreError> {
        crate::semantic_plan::evaluation::Evaluator::base_key_selection(
            receiver, roots, history, &mut self.store.names(),
        )
    }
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
        let (id, _) = self
            .store
            .temporary_cell(&mut self.evaluator, &mut self.views, formula)?;
        Ok(id)
    }
    fn select(
        &mut self,
        current: crate::storage::CellId,
        name: Option<&str>,
        qualification: Option<&Qualification>,
    ) -> Result<crate::semantic_plan::evaluation::Selection, CoreError> {
        use crate::storage::{CellFormula, CellInput};
        let scope = self.store.names().file_scope_key(self.path);
        let mut inputs = vec![CellInput::Cell(current)];
        if let Some(view) = qualification {
            let context = crate::scope::FileScope {
                imports: vec![crate::scope::Import {
                    namespace: self.namespace(&view.namespace)?.into(),
                    views: view.views.clone(),
                }],
            };
            inputs.push(CellInput::Cell(self.evaluate(CellFormula {
                operation: Operation::Scope(context),
                inputs: vec![],
            })?));
        }
        let access = AccessScope {
            key: scope,
            qualified: qualification.is_some(),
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
            store.names(),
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
        qualification: Option<&Qualification>,
    ) -> Result<(crate::storage::CellId, Option<BindingView>), CoreError> {
        if name.starts_with('@') {
            return Err("system ID is opaque; use .id.type or .id.key".into());
        }
        if let Ok(index) = name.parse::<usize>() {
            if let Some(part) = self.key_position(current, index)? {
                return Ok((part, None));
            }
        }
        if let Some(part) = self.identity_part(current, name)? {
            return Ok((part, None));
        }
        let decision = self.select(current, Some(name), qualification)?;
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
                    self.store,
                    key,
                    cell,
                    name,
                    &candidate.metadata,
                    qualification.is_none().then_some(self.path),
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
                    "id" => return Err("read the system ID as .id".into()),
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
                let current = self.reference(receiver, depth + 1)?.0;
                return self.member(current, name, receiver.qualification());
            }
            Reference::Namespace { namespace, object } => {
                let namespace = self.namespace(namespace)?;
                let Some(name) = object else {
                    return Err("missing saved object".into());
                };
                // `ns.TABLE.name` reads the metric of the set stored by the table.
                if let Some((_, table)) = super::published_tables(self.store, &namespace)?
                    .into_iter()
                    .find(|(table, _)| table == name)
                {
                    return Ok((table.domain(self.store)?, None));
                }
                let key = Key::object(&namespace, name);
                let candidate = self.store.published_name(&key)?.ok_or_else(|| {
                    CoreError::UnavailableReference(
                        "saved object name is missing or ambiguous".into(),
                    )
                })?;
                let binding =
                    binding_descriptor(self.store, &key, &candidate.cell, name, &candidate.metadata, None);
                return Ok((candidate.cell, Some(binding)));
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
            Reference::Qualified { receiver, .. } => return self.reference(receiver, depth + 1),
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

    fn view(
        &mut self,
        types: &TypePresentation<'_>,
        current: crate::storage::CellId,
        binding: Option<BindingView>,
        qualification: Option<&Qualification>,
        name: &str,
    ) -> Result<ExpressionView, CoreError> {
        let decision = self.select(current.clone(), None, qualification)?;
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
            qualification.is_none().then_some(self.path),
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
    types: &TypePresentation<'_>,
    reference: &Reference,
    path: &str,
    name: &str,
) -> Result<ExpressionView, CoreError> {
    let mut reader = Reader {
        store,
        evaluator: crate::semantic_plan::evaluation::Evaluator::new(&store.sdk_types())?,
        views: Default::default(),
        path,
    };
    let (current, binding) = reader.reference(reference, 0)?;
    let name = match reference {
        Reference::Member { name, .. } => name,
        _ => name,
    };
    reader.view(
        types,
        current,
        binding,
        reference.qualification(),
        name,
    )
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
    types: &TypePresentation<'_>,
    rows: TableRows<'_>,
    path: &str,
    header: TableHeader,
) -> Result<ExpressionView, CoreError> {
    let mut reader = Reader {
        store,
        evaluator: crate::semantic_plan::evaluation::Evaluator::new(&store.sdk_types())?,
        views: Default::default(),
        path,
    };
    // Both forms describe the row type. The binding used to obtain that
    // dimension belongs to the expression, while the table has its own header.
    let current = match rows {
        TableRows::Reference(reference) => reader.reference(reference, 0)?.0,
        TableRows::Cell(cell) => cell,
    };
    let ExpressionView::Dimension(rows) = reader.view(types, current, None, None, &header.name)?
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
            let declared_formula = CellFormula {
                operation: Operation::fixture(
                    "domain-fixture".into(),
                    crate::storage::cell_operation::Datum::String("sample.Input".into()),
                ),
                inputs: vec![],
            };
            let declared = owner
                .0
                .store
                .save_cell(
                    declared_formula,
                    Completed::new(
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
            let cell_formula = CellFormula {
                operation: Operation::fixture(
                    "saved-metric-read-fixture".into(),
                    crate::storage::cell_operation::Datum::Integer(7),
                ),
                inputs: vec![],
            };
            let expression = Expr::Node(Box::new(crate::formula::Expression {
                meta: Default::default(),
                kind: ExpressionKind::Literal { value: 7.into() },
            }));
            let cell = owner
                .0
                .store
                .save_cell(
                    cell_formula,
                    Completed::new(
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
            let scope_cell = owner
                .0
                .store
                .save_cell(
                    formula,
                    Completed::new(OwnedValue::Scope(scope), StaticType::Scope).unwrap(),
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
        let reader = owner.published().unwrap().reader().unwrap();
        {
            let types = TypePresentation::current(reader.names(), "/sample.lua").unwrap();
            let before = reader.stats();
            for name in ["first", "second"] {
                let key = crate::storage::CellNameKey::object("sample", name);
                let selected = reader.cell_get_name(&key).unwrap().unwrap();
                let binding =
                    binding_descriptor(&reader, &key, &selected.cell, name, &selected.metadata, None);
                let packet = metric_packet(
                    &reader,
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
        }

        owner.with(|| {
            owner.0.command(crate::Transaction::Begin).unwrap();
            let other = Type::Base(BaseIdentity::Declared(
                crate::semantic_plan::identity::NominalDeclKey {
                    namespace: "sample".into(),
                    name: "Other".into(),
                },
            ));
            let cell_formula = CellFormula {
                operation: Operation::fixture(
                    "domain-fixture".into(),
                    crate::storage::cell_operation::Datum::String("sample.Other".into()),
                ),
                inputs: vec![],
            };
            let cell = owner
                .0
                .store
                .save_cell(
                    cell_formula,
                    Completed::new(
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
        let retargeted = owner.published().unwrap().reader().unwrap();
        {
            let types = TypePresentation::current(retargeted.names(), "/sample.lua").unwrap();
            let described = types.with_definitions(&domain_type).unwrap();
            assert!(
                described.definition.is_none(),
                "a retargeted Name must not link the old type to an unrelated declaration"
            );
        }
    }
}
