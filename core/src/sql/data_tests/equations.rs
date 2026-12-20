//! Compare the actual left expression with an independently reconstructed
//! scalar. Only summary predicates already needed by an equation may become
//! counters. There is deliberately no traversal of named filters.
use super::{
    Argument, BuiltinKind, CellFormula, CellId, CellInput, CellOverlay, Cells, Method, Operation,
    Result, Store, Summary, TestRelation, TestRows, Type,
};
use crate::{
    data_tests::{batch::Batch, equations::AllowedInputs},
    recoverability::{self, Build, Recipe},
    semantic_plan::domains::Domain,
    sql::fact_predicate::{FactCheck, FactCheckKind},
    statistics::{CheckKind, CounterSource, Evidence, ObservationKey, Origin, Subset},
    storage::bindings::equations::Equation,
    storage::ReadCells,
};
use std::collections::BTreeSet;

fn scalar_inputs<'a>(relation: &'a TestRelation<'_>) -> Result<Vec<&'a Equation>> {
    let mut inputs = Vec::new();
    for equation in &relation.equations {
        if relation.scalar(equation)? {
            inputs.push(equation);
        }
    }
    Ok(inputs)
}

pub(super) fn independent(
    relation: &TestRelation<'_>,
    rows: &mut TestRows<'_, '_>,
    metrics: &[CellId],
) -> Result<Option<Vec<CellId>>> {
    let slots = scalar_inputs(relation)?;
    reconstruct(rows, &slots, AllowedInputs::IndependentTable, metrics)
}

fn reconstruct(
    rows: &mut TestRows<'_, '_>,
    slots: &[&Equation],
    allowed: AllowedInputs<'_>,
    metrics: &[CellId],
) -> Result<Option<Vec<CellId>>> {
    let candidates = slots.iter().copied().filter(|slot| allowed.allows(slot));
    let Some(values) = rows
        .rewrite(candidates, metrics)?
        .into_iter()
        .collect::<Option<Vec<_>>>()
    else {
        return Ok(None);
    };
    // Check the final implementation as well. A nested inverse, arithmetic
    // step or discriminator must not read any of the excluded columns.
    if !allowed.disjoint(&inputs(rows, &values)) {
        return Ok(None);
    }
    values
        .into_iter()
        .map(|value| on_read(rows, value))
        .collect::<Result<_>>()
        .map(Some)
}

// A full binding may store a constant. It still compares once per fact.
fn on_read(rows: &mut TestRows<'_, '_>, value: CellId) -> Result<CellId> {
    let mut fetch = CellOverlay {
        store: rows.cells.store,
        local: &rows.cells.local,
    };
    if matches!(
        fetch.read(&value)?.1.r#type,
        crate::semantic_plan::values::StaticType::Literal(_)
    ) {
        return rows.complete(CellFormula {
            operation: Operation::Case,
            inputs: Cells::cells([rows.read, value]),
        });
    }
    Ok(value)
}

fn binary(
    rows: &mut TestRows<'_, '_>,
    method: Method,
    left: CellId,
    right: CellId,
) -> Result<CellId> {
    rows.complete(CellFormula {
        operation: Operation::Call {
            method,
            arguments: vec![Argument::Input(1)],
        },
        inputs: Cells::cells([left, right]),
    })
}

fn absent(rows: &mut TestRows<'_, '_>, value: CellId) -> Result<CellId> {
    rows.complete(CellFormula {
        operation: Operation::Call {
            method: Method::Is,
            arguments: vec![Argument::NULL],
        },
        inputs: Cells::cells([value]),
    })
}

fn mismatch(
    rows: &mut TestRows<'_, '_>,
    actual: CellId,
    expected: CellId,
    nullable: bool,
) -> Result<CellId> {
    let unequal = binary(rows, Method::Ne, actual, expected)?;
    if !nullable {
        // Missing mandatory operands have their own not_null checks.
        return Ok(unequal);
    }
    let left = absent(rows, actual)?;
    let right = absent(rows, expected)?;
    let presence = binary(rows, Method::Ne, left, right)?;
    binary(rows, Method::Or, presence, unequal)
}

/// Visit only the temporary implementation DAG. A column's other inputs
/// describe the entire publication, not the physical inputs to this check.
fn dependencies(rows: &TestRows<'_, '_>, roots: &[CellId]) -> (BTreeSet<CellId>, BTreeSet<String>) {
    let mut seen = BTreeSet::new();
    let mut pending = roots.to_vec();
    let mut columns = BTreeSet::new();
    while let Some(cell) = pending.pop() {
        if !seen.insert(cell) {
            continue;
        }
        let Some(node) = rows
            .cells
            .local
            .get(&cell)
            .cloned()
            .or_else(|| rows.cells.store.cell(&cell))
        else {
            continue;
        };
        match &node.formula.operation {
            Operation::ImplementationColumn(name) => {
                columns.insert(name.clone());
            }
            Operation::ImplementationRead(_) => {}
            _ => pending.extend(node.formula.inputs.iter().filter_map(|input| match input {
                CellInput::Cell(cell) => Some(*cell),
                _ => None,
            })),
        }
    }
    (seen, columns)
}

pub(super) fn inputs(rows: &TestRows<'_, '_>, roots: &[CellId]) -> BTreeSet<String> {
    dependencies(rows, roots).1
}

fn parameterized(store: &Store, roots: &[CellId]) -> Result<bool> {
    let mut pending = roots.to_vec();
    let mut seen = BTreeSet::new();
    while let Some(cell) = pending.pop() {
        if !seen.insert(cell) {
            continue;
        }
        let node = store.require_cell(&cell)?;
        if matches!(
            node.formula.operation,
            Operation::Call {
                method: Method::Parameter,
                ..
            }
        ) {
            return Ok(true);
        }
        pending.extend(node.formula.inputs.iter().filter_map(|input| match input {
            CellInput::Cell(cell) => Some(*cell),
            _ => None,
        }));
    }
    Ok(false)
}

fn logical(domain: Domain) -> Result<ObservationKey> {
    Ok(ObservationKey::Logical {
        population: domain.key()?.to_string(),
    })
}

/// Both the enumerator and any filter over it count facts only when the
/// identity and the columns used by the row predicate have been checked.
fn prerequisites(
    batch: &Batch,
    name: &str,
    key: &[String],
    scalar_key: bool,
    facts: &[std::sync::Arc<FactCheck>],
    columns: BTreeSet<String>,
    equation: Option<String>,
) -> Option<Vec<String>> {
    let mut required = BTreeSet::from([batch.ids.get(&format!("row_key:{name}"))?.clone()]);
    required.extend(equation);
    if scalar_key {
        required.insert(batch.ids.get(&format!("fact_key:{name}"))?.clone());
    }
    // A population depending on a conditional value also depends on the
    // applicability check and its operands. Conversely, testing an operand
    // alone does not require checking every property it can guard.
    let mut operands = BTreeSet::new();
    for fact in facts {
        if fact.kind == FactCheckKind::When
            && (fact.source.is_empty()
                || fact
                    .source
                    .iter()
                    .any(|c| columns.contains(c) || key.contains(c)))
        {
            required.insert(
                batch
                    .ids
                    .get(&format!("when:{name}:{}", fact.column))?
                    .clone(),
            );
            operands.extend(fact.inputs.iter());
        }
    }
    for column in columns.iter().chain(key).chain(operands) {
        for kind in ["not_null", "value_type", "fact_version"] {
            if let Some(id) = batch.ids.get(&format!("{kind}:{name}:{column}")) {
                required.insert(id.clone());
            }
        }
    }
    Some(required.into_iter().collect())
}

fn include_result_checks(summary: &Summary, needed: &BTreeSet<CellId>, required: &mut Vec<String>) {
    for (check, _, fields) in &summary.checks {
        if matches!(check.kind, CheckKind::NotNull | CheckKind::ValueType)
            && fields.iter().any(|(_, field)| needed.contains(field))
        {
            required.push(check.id.clone());
        }
    }
    required.sort();
    required.dedup();
}

pub(super) fn population_prerequisites(
    relation: &TestRelation<'_>,
    batch: &Batch,
    rows: &TestRows<'_, '_>,
    scope: CellId,
    summary: &Summary,
) -> Result<Option<Vec<String>>> {
    let store = rows.cells.store;
    let table = relation.representation;
    if table.optional
        || parameterized(store, &[table.domain.cell(store)?])?
        || parameterized(store, &relation.conditions)?
    {
        return Ok(None);
    }
    let (needed, columns) = dependencies(rows, &[scope]);
    let Some(mut required) = prerequisites(
        batch,
        &table.name,
        &relation.key,
        relation.row_key.null_excludes_row,
        &relation.fact_checks,
        columns,
        None,
    ) else {
        return Ok(None);
    };
    include_result_checks(summary, &needed, &mut required);
    Ok(Some(required))
}

/// Use the logical predicate to name a population, and the same rewritten
/// predicate used by the comparison to count its members. Neither the name
/// of the table nor a type hash identifies this filter.
fn observation(
    relation: &TestRelation<'_>,
    batch: &Batch,
    rows: &mut TestRows<'_, '_>,
    equation: &Equation,
    id: String,
    expected: CellId,
    scope: CellId,
) -> Result<Option<(CounterSource, Subset)>> {
    let null = Type::builtin(BuiltinKind::Null);
    let clean = equation.result.without_null(&null)?;
    if relation.representation.optional
        || clean.is_empty()?
        || !clean.subtype(&Type::builtin(BuiltinKind::Bool))?
    {
        return Ok(None);
    }
    let mut columns = inputs(rows, &[expected]);
    if columns.is_empty() || !columns.is_disjoint(&equation.columns) {
        return Ok(None);
    }
    columns.extend(inputs(rows, &[scope]));
    columns.extend(equation.columns.iter().cloned());
    let Some(prerequisites) = prerequisites(
        batch,
        &relation.representation.name,
        &relation.key,
        relation.row_key.null_excludes_row,
        &relation.fact_checks,
        columns,
        Some(id),
    ) else {
        return Ok(None);
    };
    let store = rows.cells.store;
    let domain = relation.representation.domain.cell(store)?;
    if parameterized(store, &[domain, equation.target])?
        || parameterized(store, &relation.conditions)?
    {
        return Ok(None);
    }
    let filter = binary(rows, Method::Filter, domain, equation.target)?;
    let mut fetch = CellOverlay {
        store,
        local: &rows.cells.local,
    };
    let Some(child) = Domain::dimension_cell(&filter, &mut fetch)? else {
        return Ok(None);
    };
    let Some(parent) = Domain::dimension_cell(&domain, &mut fetch)? else {
        return Ok(None);
    };
    let fingerprint = child.key()?.to_string();
    let subset = Subset {
        child: logical(child)?,
        parent: logical(parent)?,
    };
    if subset.child == subset.parent {
        return Ok(None);
    }
    Ok(Some((
        CounterSource::Observation {
            key: subset.child.clone(),
            fingerprint,
            prerequisites,
            origin: Origin::Summary,
        },
        subset,
    )))
}

fn result_checks(
    store: &Store,
    relation: &TestRelation<'_>,
    rows: &mut TestRows<'_, '_>,
    summary: &mut Summary,
    equation: &Equation,
    actual: CellId,
) -> Result<()> {
    if equation.column.is_some() {
        return Ok(());
    }
    let null = Type::builtin(BuiltinKind::Null);
    let mut fetch = CellOverlay {
        store,
        local: &rows.cells.local,
    };
    let crate::semantic_plan::values::StaticType::Metric(dtype) = fetch.read(&actual)?.1.r#type
    else {
        return Ok(());
    };
    let fields = vec![("actual".to_owned(), actual)];
    if equation.result.disjoint(&null)? && !dtype.result.disjoint(&null)? {
        let check = equation.check(
            store,
            relation,
            CheckKind::NotNull,
            "выражение строки должно иметь значение",
        )?;
        summary.violation(check, absent(rows, actual)?, fields.clone());
    }
    let allowed = equation.result.union(&null)?;
    if !dtype.result.subtype(&allowed)? {
        let target =
            crate::module_graph::type_cell_for(&allowed, &mut |formula| rows.cells.put(formula))?;
        let outside = rows.complete(CellFormula {
            operation: Operation::Call {
                method: Method::IsNot,
                arguments: vec![Argument::Dimension(1)],
            },
            inputs: Cells::cells([actual, target]),
        })?;
        let check = equation.check(
            store,
            relation,
            CheckKind::ValueType,
            "результат выражения строки должен принадлежать типу формулы",
        )?;
        summary.violation(check, outside, fields);
    }
    Ok(())
}

pub(super) fn append(
    store: &Store,
    relation: &TestRelation<'_>,
    batch: &mut Batch,
    rows: &mut TestRows<'_, '_>,
    summary: &mut Summary,
) -> Result<()> {
    let slots = scalar_inputs(relation)?;
    let scope = rows.population(relation)?;
    let mut counted = BTreeSet::new();
    let mut observations = Vec::new();
    for equation in &relation.equations {
        let inverse = recoverability::explicit(&equation.term, &mut store.fetch())?;
        let forward = inverse
            .as_ref()
            .map_or(equation.target, |rule| rule.forward);
        let mut check = equation.check(
            store,
            relation,
            CheckKind::Equation,
            "значение строки совпадает с формулой, вычисленной по другим колонкам",
        )?;
        if !relation.scalar(equation)? {
            check.evidence = Evidence::NoEvidence {
                reason: "Нужна независимая типизированная раскладка ключа или значения.".into(),
            };
            batch.add_check(check);
            continue;
        }
        let actual = match rows
            .column(&equation.label)
            .and_then(|value| on_read(rows, value))
        {
            Ok(value) => value,
            Err(error) => {
                check.evidence = Evidence::NoEvidence {
                    reason: error.data_test_reason()?,
                };
                batch.add_check(check);
                continue;
            }
        };
        result_checks(store, relation, rows, summary, equation, actual)?;
        let independent = |rows: &mut TestRows<'_, '_>, metric| {
            reconstruct(rows, &slots, AllowedInputs::Except(equation), &[metric])
                .map(|values| values.and_then(|mut values| values.pop()))
        };
        let compare = |rows: &mut TestRows<'_, '_>,
                       left,
                       metric,
                       nullable|
         -> Result<Option<(CellId, CellId)>> {
            let Some(expected) = independent(rows, metric)? else {
                return Ok(None);
            };
            if left == expected {
                return Ok(None);
            }
            Ok(Some((expected, mismatch(rows, left, expected, nullable)?)))
        };
        let nullable = !equation
            .result
            .disjoint(&Type::builtin(BuiltinKind::Null))?;
        match compare(rows, actual, forward, nullable) {
            Ok(Some((expected, wrong))) => {
                let id = check.id.clone();
                summary.violation(
                    check,
                    wrong,
                    vec![("actual".into(), actual), ("expected".into(), expected)],
                );
                if let Some((source, subset)) =
                    observation(relation, batch, rows, equation, id, expected, scope)?
                {
                    if counted.insert(subset.child.clone()) {
                        observations.push((source, subset, expected, actual));
                    }
                }
            }
            // A direct column may already have its own independent SQL
            // comparison against the supplier. Keep any executable row
            // comparison too, with its own identity and guarantee.
            Ok(None) if batch.history_compares(relation.binding, &equation.label) => {}
            Ok(None) => batch.add_check(check),
            Err(error) => {
                check.evidence = Evidence::NoEvidence {
                    reason: error.data_test_reason()?,
                };
                batch.add_check(check);
            }
        }
        if let Some(inverse) = inverse {
            let mut check = equation.check(
                store,
                relation,
                CheckKind::Inverse,
                "обратная от значения выражения строки восстанавливает исходное значение",
            )?;
            let test = (|| -> Result<Option<(CellId, CellId, CellId)>> {
                let Some(expected) = independent(rows, inverse.input)? else {
                    return Ok(None);
                };
                let recipe = Recipe::Inverse {
                    value: std::sync::Arc::new(Recipe::Column {
                        column: equation.label.clone(),
                    }),
                    inverse: inverse.clone(),
                };
                let decoded = recoverability::implementation(&recipe, rows, &mut store.fetch())?;
                let wrong = mismatch(rows, decoded, expected, true)?;
                Ok(Some((decoded, expected, wrong)))
            })();
            match test {
                Ok(Some((decoded, expected, wrong))) => summary.violation(
                    check,
                    wrong,
                    vec![("actual".into(), decoded), ("expected".into(), expected)],
                ),
                Ok(None) => batch.add_check(check),
                Err(error) => {
                    check.evidence = Evidence::NoEvidence {
                        reason: error.data_test_reason()?,
                    };
                    batch.add_check(check);
                }
            }
        }
    }
    // A computed slot used by a filter can have a narrower promise than
    // its physical operands. Include its own result checks even when the
    // supplier appeared after the predicate in publication order.
    for (mut source, subset, expected, actual) in observations {
        if let CounterSource::Observation { prerequisites, .. } = &mut source {
            let needed = dependencies(rows, &[expected, scope, actual]).0;
            include_result_checks(summary, &needed, prerequisites);
        }
        batch.subsets.push(subset);
        summary.observation(source, expected);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_obligations_of_the_measured_rows_gate_the_filter() {
        let mut batch = Batch::default();
        for (check, id) in [
            ("row_key:d", "distinct"),
            ("fact_key:d", "present"),
            ("value_type:d:ID", "valid_id"),
            ("not_null:d:STATUS", "status"),
            ("not_null:d:FLAG", "receipt"),
            ("not_null:d:PHONE", "phone"),
        ] {
            batch.ids.insert(check.into(), id.into());
        }
        let columns = BTreeSet::from(["STATUS".into(), "FLAG".into()]);
        let key = ["ID".to_owned()];
        let required = prerequisites(
            &batch,
            "d",
            &key,
            true,
            &[],
            columns.clone(),
            Some("equation".into()),
        )
        .unwrap();
        assert_eq!(
            required,
            ["distinct", "equation", "present", "receipt", "status", "valid_id"]
        );
        let scope = BTreeSet::from(["STATUS".into()]);
        assert_eq!(
            prerequisites(&batch, "d", &key, true, &[], scope.clone(), None).unwrap(),
            ["distinct", "present", "status", "valid_id"]
        );
        batch.ids.remove("fact_key:d");
        assert!(prerequisites(&batch, "d", &key, true, &[], scope, None).is_none());
        assert!(prerequisites(
            &batch,
            "d",
            &key,
            true,
            &[],
            columns,
            Some("equation".into())
        )
        .is_none());
    }
    #[test]
    fn nullable_role_is_not_a_missing_scalar_key() {
        let mut batch = Batch::default();
        batch.ids.insert("row_key:d".into(), "distinct".into());
        batch.ids.insert("not_null:d:DAY".into(), "day".into());
        let key = ["DAY".into(), "REGION".into()];
        let required = prerequisites(
            &batch,
            "d",
            &key,
            false,
            &[],
            BTreeSet::new(),
            Some("equation".into()),
        )
        .unwrap();
        assert_eq!(required, ["day", "distinct", "equation"]);
        assert_eq!(
            prerequisites(&batch, "d", &key, false, &[], BTreeSet::new(), None).unwrap(),
            ["day", "distinct"]
        );
        // With DAY fixed by a literal filter only REGION is stored.
        assert_eq!(
            prerequisites(&batch, "d", &key[1..], false, &[], BTreeSet::new(), None).unwrap(),
            ["distinct"]
        );
        batch.ids.remove("row_key:d");
        assert!(prerequisites(&batch, "d", &key, false, &[], BTreeSet::new(), None).is_none());
    }
}
