//! Checks shared by data-tests and ingestion. Reconstruct the condition on
//! the original nullable operands and evaluate the *left* side of the
//! equation. Reading a masked logical value would conceal invalid rows.
use super::{
    cells_for, membership, rows_with_carriers, Result, RowSource, Sql, TestRelation, TestRows,
    Untrusted,
};
use crate::{
    data_tests::equations::AllowedInputs,
    formula::Operator,
    recoverability::Build,
    semantic_plan::{
        evaluation::{set_type, when_fields},
        identity::BuiltinKind,
        Type,
    },
    sql::{planner::row_scalars, relation::Unary},
    storage::{
        bindings::{equations::Equation, fact},
        CellId, LocalCells, Store,
    },
    CoreError,
};
use std::collections::BTreeMap;
use std::sync::Arc;

pub(in crate::sql) mod history;
pub(in crate::sql) use history::history_violations;
pub(crate) use history::HistoryCheck;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FactCheckKind {
    When,
}

#[derive(Clone)]
pub(crate) struct FactCheck {
    pub kind: FactCheckKind,
    /// Slot label. A full binding need not itself name a physical column.
    pub column: String,
    pub source: Vec<String>,
    pub inputs: Vec<String>,
    pub required: bool,
    pub reason: Option<String>,
    rule: Rule,
    rows: Option<Arc<Prepared>>,
}

/// The read and its temporary implementation cells are shared by all
/// checks of a table. Their SQL nodes belong only to the caller's interner.
struct Prepared {
    read: CellId,
    local: LocalCells,
    untrusted: Untrusted,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Rule {
    When {
        condition: CellId,
        observed: CellId,
        belongs: Option<CellId>,
    },
    Unavailable,
}

// Summary deduplication compares immutable formula IDs, not the storage
// holding the temporary cells. Each column ID already includes its read.
impl PartialEq for FactCheck {
    fn eq(&self, other: &Self) -> bool {
        self.column == other.column
            && self.rule == other.rule
            && self.required == other.required
            && self.reason == other.reason
    }
}
impl Eq for FactCheck {}

impl std::fmt::Debug for FactCheck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FactCheck")
            .field("column", &self.column)
            .field("rule", &self.rule)
            .field("reason", &self.reason)
            .finish()
    }
}

pub(crate) fn checks(store: &Store, relation: &TestRelation<'_>) -> Result<Vec<FactCheck>> {
    checks_on(store, relation, RowSource::Independent)
}

/// Check promises made by readers against the unmasked, nullable carrier.
/// A successful observation never becomes an assumption for planning.
pub(in crate::sql) fn reader_violations(
    store: &Store,
    contract: &crate::sql::refresh_integrity::ReaderContract<'_>,
    column: impl Fn(&str) -> Result<Sql>,
) -> Result<Vec<(Sql, Sql)>> {
    let table = &contract.table;
    let label = &table.representation.name;
    let mut failures = Vec::new();
    let null = Type::builtin(BuiltinKind::Null);
    let mut cells = cells_for(store)?;
    let (mut rows, untrusted) = rows_with_carriers(&mut cells, table, RowSource::Incoming)?;
    let mut tests = Vec::new();
    for name in &contract.narrower {
        let required = &table.columns[name];
        let value = column(name)?;
        if required.disjoint(&null)? {
            failures.push((
                value.is_null(false),
                Sql::text(format!("{label}: missing {name}")),
            ));
        }
        if required.has_product_type() {
            failures.push((
                crate::sql::document::invalid(column(name)?, required, table.documents.get(name).copied())?,
                Sql::text(format!("{label}: invalid stored product for {name}")),
            ));
        } else if let Some(test) = history::refinement(&mut rows, &untrusted, name, required)? {
            tests.push((name, test));
        }
    }
    // Only the reader's explicit row inverse limits its promises. Rebuild
    // it on the very same nullable carriers as the checks, before assuming
    // anything about the selected variant (including its required fields).
    let selectors = if table.representation.row_inverse.is_empty() {
        Vec::new()
    } else {
        rows.row_conditions(table)?
    };
    let mut selected = None;
    if !tests.is_empty() || !selectors.is_empty() {
        let sql = row_scalars(
            store,
            &rows.cells.local,
            rows.read,
            &untrusted,
            tests
                .iter()
                .map(|(_, test)| *test)
                .chain(selectors.iter().copied()),
            &column,
        )?;
        if !selectors.is_empty() {
            selected = Some(Sql::predicates(
                true,
                true,
                selectors.iter().map(|id| sql[id].clone()),
            ));
        }
        for (name, test) in tests {
            let invalid = Sql::unary(Unary::Not, sql[&test].clone(), true);
            failures.push((
                Sql::predicates(true, true, [column(name)?.is_null(true), invalid]),
                Sql::text(format!(
                    "{label}: expected {} for {name}",
                    table.columns[name].qualified()?
                )),
            ));
        }
    }
    for (check, bad) in contract
        .conditions
        .iter()
        .zip(lower(store, &contract.conditions, column)?)
    {
        failures.push((
            bad,
            Sql::text(format!("{label}: condition violated for {}", check.column)),
        ));
    }
    if let Some(selected) = selected {
        for (bad, _) in &mut failures {
            *bad = Sql::case([(selected.clone(), bad.clone())], Sql::bool(false));
        }
    }
    Ok(failures)
}

#[derive(Clone, Copy)]
enum Projection {
    Direct,
    ReferenceKey,
    Inverse,
}

struct Observation<'a> {
    slot: &'a Equation,
    field: CellId,
    projection: Projection,
}

fn pending(slot: &Equation) -> FactCheck {
    FactCheck {
        kind: FactCheckKind::When,
        column: slot.label.clone(),
        source: slot.columns.iter().cloned().collect(),
        inputs: Vec::new(),
        required: false,
        reason: None,
        rule: Rule::Unavailable,
        rows: None,
    }
}

fn checks_on(
    store: &Store,
    relation: &TestRelation<'_>,
    source: RowSource,
) -> Result<Vec<FactCheck>> {
    let mut result = Vec::new();

    let domain = store
        .cell_dimension_domain(&relation.representation.domain.cell(store)?)?
        .ok_or("missing table domain")?;
    let mut fields = BTreeMap::<CellId, Vec<&Equation>>::new();
    let mut conditional = Vec::new();
    let mut fetch = store.fetch();
    for slot in &relation.equations {
        let used = fact::row_when_fields(slot.target, &domain, &mut fetch)?;
        if !used.partial.is_empty() {
            let names = used
                .partial
                .iter()
                .map(|field| crate::module_graph::metric_name(store, field))
                .collect::<Result<Vec<_>>>()?;
            let mut check = pending(slot);
            check.reason = Some(format!(
                "не доказана область применимости {} для проверки when",
                names.join(", ")
            ));
            result.push(check);
        } else if let Some(field) = fact::conditional_field(slot.target, &mut fetch)? {
            let projection = if fact::direct_field(slot.target, &mut fetch)? == Some(field) {
                Projection::Direct
            } else {
                Projection::ReferenceKey
            };
            conditional.push(Observation {
                slot,
                field,
                projection,
            });
        } else if let Some(field) = fact::direct_field(slot.target, &mut fetch)? {
            fields.entry(field).or_default().push(slot);
        } else if !used.covered.is_empty() {
            // A second encoding can be wrong even when the direct value is
            // correct. Probe each scalar slot in isolation before folding.
            if relation.scalar(slot)?
                && (used.covered.len() == 1 || matches!(source, RowSource::Incoming))
            {
                conditional.extend(used.covered.into_iter().map(|field| Observation {
                    slot,
                    field,
                    projection: Projection::Inverse,
                }));
            } else if matches!(source, RowSource::Independent) {
                let mut check = pending(slot);
                check.reason = Some(
                    "нельзя независимо восстановить условные свойства для проверки when".into(),
                );
                result.push(check);
            }
        }
    }
    if conditional.is_empty() {
        return Ok(result);
    }
    let mut cells = cells_for(store)?;
    let (mut rows, untrusted) = rows_with_carriers(&mut cells, relation, source)?;
    let read = rows.read;
    let null = Type::builtin(BuiltinKind::Null);
    for observation in conditional {
        let declaration = store.require_cell(&observation.field)?;
        let predicate = declaration
            .formula
            .source_when()
            .ok_or("missing field condition")?;
        let target = declaration
            .formula
            .source_declared_type()
            .ok_or("missing declared type")?;
        let declared = set_type(&store.require_result(&target)?)?;
        let mut check = pending(observation.slot);
        check.required = declared.disjoint(&null)?;
        match condition(
            &mut rows,
            relation,
            &fields,
            observation,
            predicate,
            &declared,
        ) {
            Ok(Some((rule, inputs))) => {
                check.rule = rule;
                check.inputs = inputs;
            }
            // Changes publications already require the field or a proven
            // key. Other expressions without a local inverse do not supply
            // another observation of it. General equation tests are separate.
            Ok(None) if matches!(source, RowSource::Incoming) => continue,
            Ok(None) => {
                check.reason =
                    Some("условное свойство не восстанавливается из проверяемого уравнения".into())
            }
            Err(error) => check.reason = Some(error.data_test_reason()?),
        }
        result.push(check);
    }
    let prepared = Arc::new(Prepared {
        read,
        local: cells.local,
        untrusted,
    });
    for check in &mut result {
        if matches!(check.rule, Rule::When { .. }) {
            check.rows = Some(prepared.clone());
        }
    }
    Ok(result)
}

fn condition(
    rows: &mut TestRows<'_, '_>,
    relation: &TestRelation<'_>,
    fields: &BTreeMap<CellId, Vec<&Equation>>,
    observation: Observation<'_>,
    predicate: CellId,
    declared: &Type,
) -> Result<Option<(Rule, Vec<String>)>> {
    let store = rows.cells.store;
    let mut fetch = store.fetch();
    let Observation {
        slot,
        field,
        projection,
    } = observation;
    // Never ask the ordinary read planner for this value. An inverse
    // must apply to the observed slot before any applicability guard.
    let observed = match projection {
        Projection::Direct | Projection::ReferenceKey => rows.column(&slot.label)?,
        Projection::Inverse => {
            let Some(recovered) = rows.rewrite(std::iter::once(slot), &[field])?[0] else {
                return Ok(None);
            };
            recovered
        }
    };
    let allowed = AllowedInputs::Except(slot);
    let needed = when_fields(predicate, &mut fetch)?;
    let mut operands = Vec::new();
    for input in &needed {
        // Prefer a small set of direct inputs, even on a wide table.
        for &candidate in fields.get(input).into_iter().flatten() {
            if allowed.allows(candidate) && relation.scalar(candidate)? {
                operands.push(candidate);
                break;
            }
        }
    }
    if operands.len() < needed.len() {
        // A missing operand may be encoded by a reversible equation.
        // Unfold it with the ordinary rules, then allow substitution of
        // only the source fields, never any precomputed part of P.
        operands.clear();
        for candidate in &relation.equations {
            if allowed.allows(candidate) && relation.scalar(candidate)? {
                operands.push(candidate);
            }
        }
    }
    let condition = rows.rewrite_with_fields(operands.into_iter(), &[predicate], Some(&needed))?[0]
        .ok_or_else(|| {
            CoreError::UnavailableReference(
                "условие when не вычисляется по независимым входным колонкам".into(),
            )
        })?;
    let inputs = super::equations::inputs(rows, &[condition]);
    if !allowed.disjoint(&inputs) {
        return Err(CoreError::UnavailableReference(
            "условие when зависит от проверяемой колонки".into(),
        ));
    }
    // A reference stored as an injective key is present iff that key is
    // present. The independent foreign key check verifies membership.
    let belongs = if !matches!(projection, Projection::ReferenceKey) && relation.scalar(slot)? {
        Some(membership(rows.cells, observed, declared)?)
    } else {
        None
    };
    Ok(Some((
        Rule::When {
            condition,
            observed,
            belongs,
        },
        inputs.into_iter().collect(),
    )))
}

fn invalid_when(condition: Sql, observed: Sql, belongs: Option<Sql>, required: bool) -> Sql {
    let absent = observed.clone().is_null(false);
    let outside = observed.is_null(true);
    let inside = match belongs {
        Some(member) => Sql::case(
            [(absent, Sql::bool(required))],
            Sql::unary(Unary::Not, member, true),
        ),
        None if required => absent,
        None => Sql::bool(false),
    };
    // A NULL predicate, like FALSE, chooses the outside obligation.
    Sql::case([(condition, inside)], outside)
}

impl FactCheck {
    pub(in crate::sql) fn violation(
        &self,
        store: &Store,
        column: impl Fn(&str) -> Result<Sql>,
    ) -> Result<Sql> {
        lower(store, std::slice::from_ref(self), column)?
            .pop()
            .ok_or("missing fact check".into())
    }
}

fn lower(
    store: &Store,
    checks: &[FactCheck],
    column: impl Fn(&str) -> Result<Sql>,
) -> Result<Vec<Sql>> {
    let mut values = Vec::new();
    for check in checks {
        if let Rule::When {
            condition,
            observed,
            belongs,
        } = &check.rule
        {
            values.extend([*condition, *observed]);
            values.extend(belongs.iter().copied());
        }
    }
    let sql = match checks.iter().find_map(|check| check.rows.as_deref()) {
        Some(rows) => row_scalars(
            store,
            &rows.local,
            rows.read,
            &rows.untrusted,
            values,
            &column,
        )?,
        None => BTreeMap::new(),
    };
    checks
        .iter()
        .map(|check| match &check.rule {
            Rule::When {
                condition,
                observed,
                belongs,
            } => Ok(invalid_when(
                sql[condition].clone(),
                sql[observed].clone(),
                belongs.map(|id| sql[&id].clone()),
                check.required,
            )),
            Rule::Unavailable => Err(CoreError::UnavailableReference(
                check
                    .reason
                    .clone()
                    .unwrap_or_else(|| "нет данных для проверки when".into()),
            )),
        })
        .collect()
}

#[cfg(test)]
mod tests;
