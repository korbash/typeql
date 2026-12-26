//! Physical recipes consume the completed cells of the current graph view.
//! Contract checking does not select a supplier or evaluate another cell.
use crate::{
    formula::{Expression, ExpressionKind},
    metric_properties::Properties,
    semantic_plan::{
        domains::Decision,
        evaluation::{declaration_inputs, set_type, TypeEvidence},
        source,
        values::{Completed, MetricPlan, MetricType, SetPlan, Source, StaticType, Value},
        Expr, Type,
    },
    storage::{cell_operation::Operation, CellFormula, CellId, CellInput, ReadCells},
};
use std::collections::BTreeMap;

mod catalog;

type Result<T> = std::result::Result<T, crate::CoreError>;

pub(super) fn recovery(formula: &CellFormula) -> Result<Completed> {
    let constraints = formula.inputs.iter().filter_map(|input| match input {
        CellInput::Cell(cell) => Some(*cell),
        CellInput::Name(_) => None,
    });
    Completed::new(
        Value::Composition {
            members: vec![],
            constraints: constraints.collect(),
        },
        StaticType::Composition(vec![]),
    )
}

fn input(
    formula: &CellFormula,
    index: usize,
    fetch: &mut dyn ReadCells,
) -> Result<(CellId, Completed)> {
    let Some(CellInput::Cell(cell)) = formula.inputs.get(index) else {
        return Err("implementation parameter is missing its typed input".into());
    };
    let (formula, value) = fetch.read(cell)?;
    value.validate_inputs(&formula)?;
    Ok((*cell, value))
}

pub(super) fn row_column(
    formula: &CellFormula,
    column: &str,
    types: &crate::temporal::Types,
    fetch: &mut dyn ReadCells,
) -> Result<Completed> {
    let inputs = declaration_inputs(formula, fetch)?;
    let Some((domain_id, domain)) = inputs.first() else {
        return Err(crate::CoreError::Internal(
            "row column has no domain".into(),
        ));
    };
    let domain = set_type(domain)?;
    // A column the short form names without `t:row`: its type is
    // the formula's (the slot types it); it is never typed alone.
    let returns = match inputs.len() {
        1 => Type::any(),
        _ => set_type(&inputs[1].1)?,
    };
    let null = types.require("Null")?;
    let rest = returns.without_null(null)?;
    let scalar = inputs.len() == 1
        || !rest.is_empty()?
            && !rest.has_product_type()
            && !rest.is_unit_carrier()
            && rest.nominal_roots().is_none()
            && rest.display_scalar_kind(None)?.is_some();
    if !scalar {
        return Err(format!(
            "t:row: тип колонки {column} — скалярный тип TypeQL, возможно с | nil; кортежи, факты и множества недопустимы"
        )
        .into());
    }
    let nullable = !returns.disjoint(null)?;
    let source = Source::Input(*domain_id);
    let expression = Expr::Node(Box::new(Expression {
        meta: Default::default(),
        kind: ExpressionKind::Field {
            plan: source.clone(),
            name: format!("{}{column}", crate::model::ROW_COLUMN),
        },
    }));
    Completed::new(
        Value::Metric(MetricPlan {
            shape: crate::model::MetricShape::Scalar,
            source,
            expression,
            properties: Properties { nullable },
            unique: false,
        }),
        StaticType::Metric(MetricType {
            domain,
            result: returns,
        }),
    )
}

/// A writer name selects a checked representation. Its composition is
/// private to this contract and is never visible to a user formula.
pub(super) fn writer_name(
    formula: &CellFormula,
    key: &crate::storage::CellNameKey,
    fetch: &mut dyn ReadCells,
) -> Result<Completed> {
    let mut inputs = declaration_inputs(formula, fetch)?.into_iter();
    match (inputs.next(), inputs.next()) {
        (Some((_, writer)), None) => Ok(writer),
        _ => Err(format!("no namespace export {key}").into()),
    }
}

pub(super) fn choice(formula: &CellFormula, fetch: &mut dyn ReadCells) -> Result<Completed> {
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
    let recipe = |index, fetch: &mut dyn ReadCells| {
        let (id, value) = input(formula, index, fetch)?;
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
    Completed::new(Value::Metric(plan), StaticType::Metric(dtype))
}

pub(super) fn writer(formula: &CellFormula, fetch: &mut dyn ReadCells) -> Result<Completed> {
    let (candidate, checked) = input(formula, 0, fetch)?;
    if matches!(checked.value, Value::Error(_)) {
        return Ok(checked);
    }
    if matches!(formula.inputs.get(2), Some(CellInput::Name(_))) {
        if formula.inputs.get(3) != Some(&CellInput::Cell(candidate)) {
            return Err("changes requires a single writer for each history family, use refresh to store another copy".into());
        }
        return Ok(checked);
    }
    let (selected, result) = input(formula, 2, fetch)?;
    if let Value::Error(cause) = result.value {
        return Err(cause.into());
    }
    let named = fetch.read(&selected)?.0;
    let [CellInput::Cell(holder), CellInput::Name(address)] = named.inputs.as_slice() else {
        return Err("managed table has no selected writer".into());
    };
    if *holder != candidate {
        return Err(format!("duplicate {address}").into());
    }
    Ok(checked)
}

/// The table's own error names its physical address. The error of an input
/// (the domain, a column formula, a row expression or a condition) keeps its
/// cause unchanged: it is reported where that input is declared.
pub(super) fn representation(
    formula: &CellFormula,
    evidence: TypeEvidence<'_>,
    fetch: &mut dyn ReadCells,
) -> Result<Completed> {
    let Operation::ImplementationRepresentation { storage, fill, .. } = &formula.operation else {
        unreachable!("only a representation carries table equations")
    };
    let message = match checked_representation(formula, evidence, fetch) {
        Err(crate::CoreError::Invalid(message)) => message,
        result => return result,
    };
    let failed = |cell: &CellId, fetch: &mut dyn ReadCells| -> Result<bool> {
        Ok(matches!(fetch.read(cell)?.1.value, Value::Error(cause) if cause.message == message))
    };
    let mut inherited = false;
    for input in &formula.inputs {
        let CellInput::Cell(cell) = input else { continue };
        inherited |= failed(cell, fetch)?;
        if let Value::Composition { members, .. } = fetch.read(cell)?.1.value {
            for (_, member) in &members {
                inherited |= failed(member, fetch)?;
            }
        }
    }
    let error = crate::CoreError::Invalid(message);
    Err(if inherited { error } else { storage.located(fill, error) })
}

fn checked_representation(
    formula: &CellFormula,
    mut evidence: TypeEvidence<'_>,
    fetch: &mut dyn ReadCells,
) -> Result<Completed> {
    let Operation::ImplementationRepresentation {
        storage,
        unused,
        optional,
        fill,
        ..
    } = &formula.operation
    else {
        unreachable!("only a representation carries table equations")
    };
    let table = storage.table().map(|(_, table)| table);
    let key = storage.explicit_key();
    let catalog_rows = storage.catalog_rows();
    let empty = BTreeMap::new();
    let json = storage.json().unwrap_or(&empty);
    use crate::storage::bindings::row_key;
    let (inputs, local_key) = row_key::representation_inputs(&formula.inputs);
    let singleton = row_key::singleton_key(local_key, fetch)?;
    let mut singleton_scope =
        (singleton && catalog_rows.as_ref().is_some_and(|rows| rows.len() > 1)).then(Vec::new);
    // Condition errors belong to the condition, including while its names
    // are still being resolved. Recovery checks the rule itself.
    for index in 4..inputs.len() {
        let (condition, result) = input(formula, index, fetch)?;
        if let Some(predicates) = &mut singleton_scope {
            predicates.push(condition);
        }
        if let Value::Error(cause) = result.value {
            return Err(cause.into());
        }
    }
    let (_, selection) = input(formula, 0, fetch)?;
    let Value::Composition { members, .. } = &selection.value else {
        return match selection.value {
            Value::Error(cause) => Err(cause.into()),
            _ => Err("table has no column formulas".into()),
        };
    };
    let (domain_cell, domain) = input(formula, 1, fetch)?;
    let StaticType::Set(stored) = &domain.r#type else {
        return match domain.value {
            Value::Error(cause) => Err(cause.into()),
            _ => Err("materialized_as expects a dimension".into()),
        };
    };
    // `t:row` and the full bindings (semantics §5.3).
    let composition = |index: usize, fetch: &mut dyn ReadCells| -> Result<Vec<(String, CellId)>> {
        if formula.inputs.get(index).is_none() {
            return Ok(Vec::new());
        }
        match input(formula, index, fetch)?.1.value {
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
    if !fill.unmanaged() && json.values().any(|format| format.storage().is_some()) {
        return Err("materialized_as json storage is for read-only bindings, writers determine the format".into());
    }
    // The document of an input table has no column of its own here. Its keys
    // are checked together with the branches of the history.
    let document = |column: &str| {
        storage.direct_input() && column == typeql_protocol::refresh::PARAMS_COLUMN
    };
    for (column, format) in json.iter().filter(|(column, _)| !document(column)) {
        let dtype = types.get(column)
            .ok_or_else(|| format!("materialized_as json: missing product column {column}"))?;
        crate::scalar::validate_document_keys(dtype, Some(format))
            .map_err(|why| format!("materialized_as json.{column}: {why}"))?;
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
            let column = matches!(fetch.read(expression)?.0.operation, Operation::RowColumn(_));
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
            _ if declared.is_some() => match fetch.read(&declared.expect("declared"))?.1.r#type {
                StaticType::Set(declared) => declared,
                _ => {
                    return Err(crate::CoreError::Internal(
                        "t:row type is not a type".into(),
                    ))
                }
            },
            (true, _, _) => result.union(evidence.builtins().require("Null")?)?,
            (_, _, StaticType::Metric(dtype)) => dtype.result,
            (_, _, StaticType::Literal(dtype)) => dtype,
            _ => {
                return Err(
                    "t[выражение]: выражение должно быть скалярным значением над row".into(),
                )
            }
        };
        if evidence.fits(&computed, result)? != Decision::Proved {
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
        // A second reading of the same input slot is not a second
        // writer. The primary projection still checks both directions.
        let secondary = matches!(fill, crate::refresh::Fill::Changes(_))
            && matches!(&expression_formula.operation, Operation::RowColumn(name) if name != label);
        if !fill.unmanaged() && !secondary && evidence.fits(result, &computed)? != Decision::Proved {
            return Err(format!(
                "cannot write {label}: formula type {} does not fit physical column type {}",
                result.presentation()?,
                computed.presentation()?
            )
            .into());
        }
    }
    if let Some(rows) = catalog_rows {
        catalog::validate_catalog_rows(
            &mut evidence,
            domain_cell,
            rows,
            singleton_scope,
            members,
            &slots,
            &types,
            fetch,
        )?;
    }
    let order = inputs[4.min(inputs.len())..]
        .iter()
        .map(|branch| match branch {
            crate::storage::CellInput::Cell(cell) => Ok(*cell),
            _ => Err(crate::CoreError::Internal("unresolved table condition".into())),
        })
        .collect::<Result<Vec<_>>>()?;
    let history_key =
        crate::storage::bindings::history::validate(domain_cell, members, &slots, fill, storage.direct_input(), json, &order, fetch)?;
    // The row key is inferred from the slots that are one column; an
    // explicit key may name any column of `t:row` (semantics §5.4).
    let members =
        &crate::storage::bindings::key_columns(members, &row_cells, &slots, &mut |cell| {
            Ok(fetch.read(cell)?.0)
        })?;
    // Every table representation has a row key (semantics §5.4).
    let row_key = crate::storage::bindings::infer_row_key(
        table,
        &domain_cell,
        &domain,
        singleton,
        members,
        key,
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
    }
    if let Some(expected) = history_key {
        crate::storage::bindings::history::validate_key(&expected, &row_key)?;
    } else if !fill.unmanaged() {
        // An explicit key promises unique rows. Recovering a fact
        // also needs an identity derived from the actual equations.
        if key.is_some() {
            // A NULL scalar row key removes the fact on read (§5.4),
            // even if another slot provides a total identity. NULL
            // components of a composite key remain valid values.
            if let [part] = row_key.parts.as_slice() {
                if !part.dtype.disjoint(evidence.builtins().require("Null")?)? {
                    return Err(
                        format!("managed scalar row key {} must be non-null", part.column).into(),
                    );
                }
            }
            crate::storage::bindings::infer_row_key(
                table.as_deref(),
                &domain_cell,
                &domain,
                singleton,
                members,
                None,
                fetch,
            )
            .map_err(|error| {
                if error.invalidates_command() {
                    error
                } else {
                    format!("managed table requires recoverable fact identity: {error}").into()
                }
            })?;
        }
    }
    Completed::new(
        Value::Table(Box::new(crate::table_key::KeyProof::of(&row_key))),
        StaticType::Composition(vec![]),
    )
}

pub(super) fn read(formula: &CellFormula, fetch: &mut dyn ReadCells) -> Result<Completed> {
    let (domain_id, domain) = input(formula, 0, fetch)?;
    let StaticType::Set(domain) = domain.r#type else {
        return Err("implementation read requires a represented dimension".into());
    };
    if let Operation::ImplementationRead(binding) = &formula.operation {
        let binding = binding.clone();
        return Completed::new(
            Value::Set {
                plan: SetPlan::Static(domain.clone()),
                source: Some(Source::Read { binding }),
            },
            StaticType::Set(domain),
        );
    }
    if let Operation::ImplementationRole { column, .. } = &formula.operation {
        let (_, dtype) = input(formula, 2, fetch)?;
        let source = Source::Input(domain_id);
        return Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                expression: Expr::Node(Box::new(Expression {
                    meta: Default::default(),
                    kind: ExpressionKind::Field { plan: source.clone(), name: column.clone() },
                })),
                source,
                properties: Properties { nullable: true },
                unique: false,
            }),
            StaticType::Metric(MetricType { domain, result: set_type(&dtype)? }),
        );
    }
    let (_, selection) = input(formula, 1, fetch)?;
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
        let (value, _) = input(formula, 2, fetch)?;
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
    fetch: &mut dyn ReadCells,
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
    fetch: &mut dyn ReadCells,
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
