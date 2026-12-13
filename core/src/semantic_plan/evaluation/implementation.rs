//! Typed parameters of explicit implementations. Physical addresses never enter
//! these formulas or the logical declaration/type graph.
use super::*;
use crate::formula::ExpressionKind;
impl Evaluator {
    pub(super) fn implementation(
        &mut self,
        formula: &CellFormula,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Completed> {
        if matches!(&formula.operation, Operation::ImplementationRecovery { .. }) {
            let constraints = formula.inputs.iter().filter_map(|input| match input {
                CellInput::Cell(cell) => Some(*cell),
                CellInput::Name(_) => None,
            });
            return Completed::new(
                Value::Composition {
                    members: vec![],
                    constraints: constraints.collect(),
                },
                StaticType::Composition(vec![]),
            );
        }
        let input = |index: usize,
                     fetch: &mut dyn crate::storage::ReadCells|
         -> Result<(CellId, Completed)> {
            let Some(CellInput::Cell(cell)) = formula.inputs.get(index) else {
                return Err("implementation parameter is missing its typed input".into());
            };
            let (formula, value) = fetch.read(cell)?;
            value.validate_inputs(&formula)?;
            Ok((cell.clone(), value))
        };
        if matches!(formula.operation, Operation::ImplementationChoice) {
            if formula.inputs.len() < 2
                || !formula
                    .inputs
                    .iter()
                    .all(|i| matches!(i, CellInput::Cell(_)))
            {
                return Err(crate::CoreError::Internal(
                    "implementation choice needs at least two recipes".into(),
                ));
            }
            let recipe = |index, fetch: &mut dyn crate::storage::ReadCells| {
                let (id, value) = input(index, fetch)?;
                match (value.value, value.r#type) {
                    (Value::Metric(plan), StaticType::Metric(dtype)) => Ok((id, plan, dtype)),
                    (Value::Error(cause), _) => Err(crate::CoreError::from(cause)),
                    _ => Err(crate::CoreError::Internal(
                        "implementation choice needs metric recipes".into(),
                    )),
                }
            };
            let (first, mut plan, mut dtype) = recipe(0, fetch)?;
            let source = source::for_cell(&first, fetch)?;
            let mut alternatives = Vec::with_capacity(formula.inputs.len());
            alternatives.push(first);
            for index in 1..formula.inputs.len() {
                let (id, other, typed) = recipe(index, fetch)?;
                if source.id() != source::for_cell(&id, fetch)?.id()
                    || dtype.domain != typed.domain
                    || plan.shape != other.shape
                {
                    return Err(crate::CoreError::Internal(
                        "implementation choice requires the same row and shape".into(),
                    ));
                }
                dtype.result = dtype.result.join(&typed.result)?;
                plan.properties.nullable |= other.properties.nullable;
                plan.unique &= other.unique;
                alternatives.push(id);
            }
            // The common source uses a direct edge. It does not select a value.
            plan.source = Source::Input(first);
            plan.expression = Expr::ImplementationChoice(alternatives);
            return Completed::new(Value::Metric(plan), StaticType::Metric(dtype));
        }
        if let Operation::ImplementationWriter(_) = &formula.operation {
            let (candidate, checked) = input(0, fetch)?;
            if matches!(checked.value, Value::Error(_)) {
                return Ok(checked);
            }
            let (selected, result) = input(2, fetch)?;
            if let Value::Error(cause) = result.value {
                return Err(cause.into());
            }
            let named = fetch.read(&selected)?.0;
            let [CellInput::Cell(holder), CellInput::Name(address)] = named.inputs.as_slice()
            else {
                return Err("managed table has no selected writer".into());
            };
            if *holder != candidate {
                return Err(format!("duplicate {address}").into());
            }
            return Ok(checked);
        }
        if let Operation::ImplementationRepresentation {
            table,
            key,
            catalog_rows,
            unused,
            optional,
            fill,
            ..
        } = &formula.operation
        {
            // The trailing inputs are the explicit row conditions. Their
            // errors belong to the condition, including while its names
            // are still being resolved. Recovery checks the rule itself.
            for index in 4..formula.inputs.len() {
                if let Value::Error(cause) = input(index, fetch)?.1.value {
                    return Err(cause.into());
                }
            }
            let (_, selection) = input(0, fetch)?;
            let Value::Composition { members, .. } = &selection.value else {
                return match selection.value {
                    Value::Error(cause) => Err(cause.into()),
                    _ => Err("table has no column formulas".into()),
                };
            };
            let (domain_cell, domain) = input(1, fetch)?;
            let StaticType::Set(stored) = &domain.r#type else {
                return match domain.value {
                    Value::Error(cause) => Err(cause.into()),
                    _ => Err("materialized_as expects a dimension".into()),
                };
            };
            // `t:row` and the full bindings (semantics §5.3).
            let composition = |index: usize,
                               fetch: &mut dyn crate::storage::ReadCells|
             -> Result<Vec<(String, CellId)>> {
                if formula.inputs.get(index).is_none() {
                    return Ok(Vec::new());
                }
                match input(index, fetch)?.1.value {
                    Value::Composition { members, .. } => Ok(members),
                    Value::Error(cause) => Err(cause.into()),
                    _ => Err(crate::CoreError::Internal(
                        "table row parameter is not a composition".into(),
                    )),
                }
            };
            let row_cells = composition(2, fetch)?;
            for (name, cell) in &row_cells {
                let (_, value) = fetch.read(cell)?;
                match (value.value, value.r#type) {
                    (_, StaticType::Metric(_)) => {}
                    (Value::Error(cause), _) => return Err(cause.into()),
                    _ => return Err(format!("t:row: колонка {name} не объявлена").into()),
                }
            }
            let slots = composition(3, fetch)?;
            let mut types = BTreeMap::new();
            let mut visited = std::collections::HashMap::new();
            let mut identities = std::collections::BTreeSet::new();
            for (name, cell) in members {
                if types.contains_key(name) {
                    return Err(format!("ambiguous metric {name} in physical contract").into());
                }
                let (_, value) = fetch.read(cell)?;
                if let Value::Metric(plan) = &value.value {
                    if plan.unique {
                        identities.insert(name.clone());
                    }
                }
                let StaticType::Metric(dtype) = value.r#type else {
                    // A failed column definition reports its own cause.
                    if let Value::Error(cause) = value.value {
                        return Err(cause.into());
                    }
                    return Err(format!(
                        "колонка {name} должна быть формулой над фактом хранимого множества"
                    )
                    .into());
                };
                if !stored.subtype(&dtype.domain)? {
                    return Err(format!(
                        "колонка {name} должна быть формулой над фактом хранимого множества"
                    )
                    .into());
                }
                // The right side is a formula over the fact: `row.COL` is
                // read only on the left.
                if reads_row(cell, &mut visited, fetch)? {
                    return Err("справа в привязке — формула над фактом; row.COL читается только слева, в t[выражение]".into());
                }
                crate::storage::bindings::validate_direct_column_type(name, &dtype.result)?;
                types.insert(name.clone(), dtype.result);
            }
            // One rule for every slot (semantics §5.3): its expression reads
            // only this table's row, and its type lies in the formula's type,
            // NULL included. A column the short form names without `t:row`
            // has the formula's type.
            let row = row_cells.iter().cloned().collect::<BTreeMap<_, _>>();
            // In an optional table the facts are joined by their identity: of
            // the slots storing one unique formula the join reads the first, a
            // column before an expression, then by label (the order of
            // derivation, semantics §5.4.1 rule 1). That column is matched
            // only where the row exists; it keeps its declared type.
            let mut join = BTreeMap::<CellId, (bool, String)>::new();
            if *optional {
                let formulas = members.iter().cloned().collect::<BTreeMap<_, _>>();
                for (label, expression) in &slots {
                    if !identities.contains(label) {
                        continue;
                    }
                    let column =
                        matches!(fetch.read(expression)?.0.operation, Operation::RowColumn(_));
                    let candidate = (!column, label.clone());
                    let entry = join
                        .entry(formulas[label].clone())
                        .or_insert_with(|| candidate.clone());
                    if candidate < *entry {
                        *entry = candidate;
                    }
                }
            }
            let join = join
                .into_values()
                .filter(|(expression, _)| !expression)
                .map(|(_, label)| label)
                .collect::<std::collections::BTreeSet<_>>();
            let mut checked = std::collections::HashSet::new();
            for (label, expression) in &slots {
                let result = &types[label];
                let (expression_formula, value) = fetch.read(expression)?;
                if let Value::Error(cause) = value.value {
                    return Err(cause.into());
                }
                row_expression(
                    expression,
                    &domain_cell,
                    stored,
                    &row,
                    unused,
                    &mut checked,
                    fetch,
                )?;
                let untyped = matches!(expression_formula.operation, Operation::RowColumn(_))
                    && expression_formula.inputs.len() == 1;
                // A column the short form names without `t:row` holds the
                // formula's value; in an optional table it may be NULL too.
                let declared = match expression_formula.inputs.get(2) {
                    Some(crate::storage::CellInput::Cell(declared)) if join.contains(label) => {
                        Some(declared.clone())
                    }
                    _ => None,
                };
                let computed = match (untyped, value.value, value.r#type) {
                    (true, _, _) if !*optional || join.contains(label) => continue,
                    _ if declared.is_some() => {
                        match fetch.read(&declared.expect("declared"))?.1.r#type {
                            StaticType::Set(declared) => declared,
                            _ => {
                                return Err(crate::CoreError::Internal(
                                    "t:row type is not a type".into(),
                                ))
                            }
                        }
                    }
                    (true, _, _) => result.union(self.builtins.require("Null")?)?,
                    (_, _, StaticType::Metric(dtype)) => dtype.result,
                    (_, _, StaticType::Literal(dtype)) => dtype,
                    _ => {
                        return Err(
                            "t[выражение]: выражение должно быть скалярным значением над row"
                                .into(),
                        )
                    }
                };
                if !computed.subtype(result)? {
                    return Err(match &expression_formula.operation {
                        Operation::RowColumn(name) => format!(
                            "колонка {name} имеет тип {}{}, а формула имеет тип {}: значение колонки в тип формулы не укладывается; запишите t[выражение] = формула",
                            computed.presentation()?,
                            if *optional && !join.contains(label) { " (в таблице optional строки может не быть: колонка бывает NULL)" } else { "" },
                            result.presentation()?
                        ),
                        _ => format!(
                            "t[выражение] = формула: выражение имеет тип {}, а формула — {}; значение выражения в тип формулы не укладывается",
                            computed.presentation()?, result.presentation()?
                        ),
                    }
                    .into());
                }
                if !fill.unmanaged() && !result.subtype(&computed)? {
                    return Err(format!(
                        "cannot write {label}: formula type {} does not fit physical column type {}",
                        result.presentation()?, computed.presentation()?
                    ).into());
                }
            }
            if let Some(rows) = catalog_rows {
                self.validate_catalog_rows(rows, members, &types, fetch)?;
            }
            // The row key is inferred from the slots that are one column; an
            // explicit key may name any column of `t:row` (semantics §5.4).
            let members =
                &crate::storage::bindings::key_columns(members, &row_cells, &slots, &mut |cell| {
                    Ok(fetch.read(cell)?.0)
                })?;
            // Every table representation has a row key (semantics §5.4).
            let row_key = crate::storage::bindings::infer_row_key(
                table.as_deref(),
                &domain_cell,
                &domain,
                members,
                key.as_deref(),
                fetch,
            )?;
            if !fill.unmanaged() {
                if let Some(column) = row.keys().find(|column| !types.contains_key(*column)) {
                    return Err(format!("managed column {column} requires a short binding").into());
                }
                if types.is_empty() {
                    return Err("managed table requires at least one short binding".into());
                }
                row_key.validate_managed()?;
                // An explicit key promises unique rows. Recovering a fact
                // also needs an identity derived from the actual equations.
                if key.is_some() {
                    // A NULL scalar row key removes the fact on read (§5.4),
                    // even if another slot provides a total identity. NULL
                    // components of a composite key remain valid values.
                    if let [part] = row_key.parts.as_slice() {
                        if !part.dtype.disjoint(self.builtins.require("Null")?)? {
                            return Err(format!(
                                "managed scalar row key {} must be non-null",
                                part.column
                            )
                            .into());
                        }
                    }
                    crate::storage::bindings::infer_row_key(
                        table.as_deref(),
                        &domain_cell,
                        &domain,
                        members,
                        None,
                        fetch,
                    )
                    .map_err(|error| {
                        if error.invalidates_command() {
                            error
                        } else {
                            format!("managed table requires recoverable fact identity: {error}")
                                .into()
                        }
                    })?;
                }
                if let crate::refresh::Fill::Changes(changes) = fill {
                    let string = self.builtins.require("String")?;
                    for (column, rule) in &changes.mutable {
                        let dtype = types
                            .get(column)
                            .ok_or_else(|| format!("unknown changes.mutable column {column}"))?;
                        if row_key.parts.iter().any(|part| &part.column == column) {
                            return Err(format!(
                                "changes.mutable cannot include key column {column}"
                            )
                            .into());
                        }
                        if matches!(rule, crate::refresh::Mutation::Graph(_))
                            && !(dtype.subtype(string)? && string.subtype(dtype)?)
                        {
                            return Err(format!(
                                "changes.mutable.{column} graph requires non-null tq.String"
                            )
                            .into());
                        }
                    }
                }
            }
            return Completed::new(
                Value::Composition {
                    members: vec![],
                    constraints: vec![],
                },
                StaticType::Composition(vec![]),
            );
        }
        let (domain_id, domain) = input(0, fetch)?;
        let StaticType::Set(domain) = domain.r#type else {
            return Err("implementation read requires a represented dimension".into());
        };
        if let Operation::ImplementationRead(binding) = &formula.operation {
            let binding = binding.clone();
            return Completed::new(
                Value::Set {
                    plan: super::super::values::SetPlan::Static(domain.clone()),
                    source: Some(Source::Read { binding }),
                },
                StaticType::Set(domain),
            );
        }
        let (_, selection) = input(1, fetch)?;
        let Value::Composition { members, .. } = selection.value else {
            return Err("stored column needs its representation view".into());
        };
        // The value of a slot: its expression over the read (input 2), typed
        // by its formula; the equation is trusted (semantics §5.3, §5.5).
        if let Operation::ImplementationSlot(label) = &formula.operation {
            let represented = members
                .iter()
                .find(|(column, _)| column == label)
                .ok_or("slot is absent from the current representation view")?;
            let (_, represented) = fetch.read(&represented.1)?;
            let (plan, dtype) = match (represented.value, represented.r#type) {
                (Value::Metric(plan), StaticType::Metric(dtype)) => (plan, dtype),
                (Value::Error(cause), _) => return Err(cause.into()),
                _ => return Err("a slot must represent a metric".into()),
            };
            let (value, _) = input(2, fetch)?;
            return Completed::new(
                Value::Metric(MetricPlan {
                    shape: plan.shape,
                    source: Source::Input(domain_id),
                    expression: Expr::Input(value),
                    properties: plan.properties,
                    unique: plan.unique,
                }),
                StaticType::Metric(MetricType {
                    domain,
                    result: dtype.result,
                }),
            );
        }
        let Operation::ImplementationColumn(name) = &formula.operation else {
            unreachable!()
        };
        // A column of `t:row` has its declared physical type (input 2).
        let mut physical = None;
        if let Some(CellInput::Cell(row)) = formula.inputs.get(2) {
            let (_, row) = fetch.read(row)?;
            if let Value::Composition {
                members: declared, ..
            } = row.value
            {
                if let Some((_, column)) = declared.iter().find(|(column, _)| column == name) {
                    let (_, column) = fetch.read(column)?;
                    match (column.value, column.r#type) {
                        (Value::Metric(plan), StaticType::Metric(dtype)) => {
                            physical = Some((plan, dtype))
                        }
                        (Value::Error(cause), _) => return Err(cause.into()),
                        _ => return Err("t:row column must be a typed column".into()),
                    }
                }
            }
        }
        // A physical column has its physical type: declared by `t:row`, or,
        // for a column the short form names without it, its formula's type.
        let (plan, dtype) = match physical {
            Some(physical) => physical,
            None => {
                let represented = members
                    .iter()
                    .find(|(column, _)| column == name)
                    .ok_or("stored column is absent from the current representation view")?;
                let (_, represented) = fetch.read(&represented.1)?;
                match (represented.value, represented.r#type) {
                    (Value::Metric(plan), StaticType::Metric(dtype)) => (plan, dtype),
                    // A failed column definition reports its own cause.
                    (Value::Error(cause), _) => return Err(cause.into()),
                    _ => return Err("stored column must represent a metric".into()),
                }
            }
        };
        crate::storage::bindings::validate_direct_column_type(name, &dtype.result)?;
        let source = Source::Input(domain_id);
        let expression = Expr::Node(Box::new(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Field {
                plan: source.clone(),
                name: name.clone(),
            },
        }));
        Completed::new(
            Value::Metric(MetricPlan {
                shape: plan.shape,
                source,

                expression,
                properties: plan.properties,
                unique: plan.unique,
            }),
            StaticType::Metric(MetricType {
                domain,
                result: dtype.result,
            }),
        )
    }

    /// Validate finite rows as part of the representation recipe so column
    /// types can be resolved during saved recomputation.
    fn validate_catalog_rows(
        &self,
        rows: &[BTreeMap<String, crate::datum::Datum>],
        members: &[(String, CellId)],
        types: &BTreeMap<String, Type>,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<()> {
        for row in rows {
            for name in row.keys() {
                if !types.contains_key(name) {
                    return Err(format!("catalog record names no column {name}").into());
                }
            }
            for (name, dtype) in types {
                let value = row.get(name).cloned().unwrap_or_default();
                if !crate::membership::accepts(dtype, &value, &self.builtins)? {
                    return Err(format!("catalog value does not belong to column {name}").into());
                }
            }
        }
        // A declared inverse for a catalog column promises distinct literals.
        for (name, cell) in members {
            let crate::semantic_plan::subject::Term::Leaf(leaf) =
                crate::semantic_plan::subject::term(cell, fetch)?
            else {
                continue;
            };
            let (formula, value) = fetch.read(&leaf)?;
            let (Operation::SourceField { key, .. }, StaticType::Metric(dtype)) =
                (formula.operation, value.r#type)
            else {
                continue;
            };
            if crate::invertibility::invertibility(&leaf, fetch)?.is_none() {
                continue;
            }
            let mut seen = Vec::new();
            for row in rows {
                let Some(value) = row.get(name).filter(|value| !value.is_null()) else {
                    continue;
                };
                if seen.contains(&value) {
                    let metric = format!("{}.{}", dtype.domain.presentation()?, key.name);
                    return Err(format!(
                        "значение {value} колонки {name} повторяется в записях каталога, а {metric} объявлена inverse = true"
                    )
                    .into());
                }
                seen.push(value);
            }
        }
        Ok(())
    }
}

/// An expression over the row of a slot reads only `row.COL` of this table
/// (the cell `t:row` declares, or the column the short form names), never a
/// `tq.unused` column, literals and scalar operations (semantics §5.3): no
/// metric of a fact, relation, aggregate, filter, image or window. Each cell
/// is checked once.
#[allow(clippy::too_many_arguments)]
fn row_expression(
    cell: &CellId,
    domain: &CellId,
    stored: &crate::semantic_plan::Type,
    row: &BTreeMap<String, CellId>,
    unused: &[String],
    checked: &mut std::collections::HashSet<CellId>,
    fetch: &mut dyn crate::storage::ReadCells,
) -> Result<()> {
    use crate::operations::Evaluation;
    use crate::storage::cell_operation::Method;
    if !checked.insert(*cell) {
        return Ok(());
    }
    let (formula, _) = fetch.read(cell)?;
    let mut inputs = formula.inputs.iter().collect::<Vec<_>>();
    match &formula.operation {
        Operation::RowColumn(name) => {
            if unused.contains(name) {
                return Err(format!("row.{name}: колонка помечена tq.unused и не читается").into());
            }
            let this_table = match formula.inputs.as_slice() {
                [CellInput::Cell(set)] => set == domain,
                _ => row.get(name) == Some(cell),
            };
            if !this_table {
                return Err(format!("row.{name}: колонка не объявлена в t:row этой таблицы").into());
            }
            return Ok(());
        }
        Operation::Literal(_) | Operation::TypedLiteral { .. } | Operation::LiftLiteral => return Ok(()),
        // The receiver of a `case` holds every fact of the table: the stored
        // set or a declared set containing it, never a filter (that would
        // read the row as a condition on other facts).
        Operation::Case => {
            if let Some(CellInput::Cell(receiver)) = formula.inputs.first() {
                let (receiver_formula, receiver_value) = fetch.read(receiver)?;
                let filter = matches!(receiver_formula.operation, Operation::Call { method: Method::Filter, .. });
                let receiver_covers = match receiver_value.r#type {
                    StaticType::Set(set) => stored.subtype(&set)?,
                    _ => false,
                };
                if (filter && receiver != domain) || !receiver_covers {
                    return Err("t[выражение]: получатель case — хранимое множество таблицы или объемлющее его объявленное множество, не фильтр".into());
                }
                inputs.remove(0);
            }
        }
        Operation::Binary { .. } | Operation::Unary(_) | Operation::Refine(_) | Operation::Product { .. } => {}
        Operation::Call { method, .. }
            if *method != Method::Filter
                && matches!(method.evaluator(), Evaluation::Basic(_) | Evaluation::Membership) => {}
        operation => {
            return Err(format!(
                "t[выражение]: в построчном выражении допустимы только колонки row, литералы и скалярные операции; {} недопустимо (соединения, переходы по связям, агрегаты, фильтры, образы и окна читают другие строки)",
                operation_name(operation)
            )
            .into())
        }
    }
    for input in inputs {
        match input {
            CellInput::Cell(input) => row_expression(input, domain, stored, row, unused, checked, fetch)?,
            CellInput::Name(_) => {
                return Err("t[выражение]: построчное выражение не читает опубликованные имена; только колонки row и литералы".into())
            }
        }
    }
    Ok(())
}

/// Whether a formula reads `row.COL` (each cell decided once).
fn reads_row(
    cell: &CellId,
    known: &mut std::collections::HashMap<CellId, bool>,
    fetch: &mut dyn crate::storage::ReadCells,
) -> Result<bool> {
    if let Some(known) = known.get(cell) {
        return Ok(*known);
    }
    let (formula, _) = fetch.read(cell)?;
    let mut reads = matches!(formula.operation, Operation::RowColumn(_));
    for input in &formula.inputs {
        if reads {
            break;
        }
        if let CellInput::Cell(input) = input {
            reads = reads_row(input, known, fetch)?;
        }
    }
    known.insert(*cell, reads);
    Ok(reads)
}

fn operation_name(operation: &Operation) -> String {
    match operation {
        Operation::Call { method, .. } => format!("{method:?}"),
        Operation::Member(_) => "чтение метрики".into(),
        other => format!("{other:?}")
            .split(['{', '(', ' '])
            .next()
            .unwrap_or_default()
            .to_owned(),
    }
}
