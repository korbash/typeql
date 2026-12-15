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
    sql::{
        planner::row_scalars,
        relation::{Call, Unary},
        PhysicalType,
    },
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
    Version,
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
    Version(Option<Vec<i64>>),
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
    if let Some(contract) = fact::contract(store, relation.representation)? {
        result.push(FactCheck {
            kind: FactCheckKind::Version,
            column: contract.version.clone(),
            source: vec![contract.version],
            inputs: Vec::new(),
            required: true,
            reason: None,
            rule: Rule::Version(contract.versions),
            rows: None,
        });
    }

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

fn invalid_version(value: Sql, versions: Option<&[i64]>) -> Sql {
    let mut problems = vec![
        value.clone().is_null(false),
        Sql::binary(Operator::Less, &value, Sql::int(1), true),
    ];
    // Data tests widen promised integers to the raw numeric carrier.
    if value.physical() != PhysicalType::Int {
        problems.push(Sql::unary(
            Unary::Not,
            Sql::call(Call::IsInteger, [value.clone()]),
            true,
        ));
    }
    if let Some(allowed) = versions {
        let member = Sql::in_list(value, allowed.iter().copied().map(Sql::int), true);
        problems.push(Sql::unary(Unary::Not, member, true));
    }
    Sql::predicates(false, true, problems)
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
            Rule::Version(versions) => {
                Ok(invalid_version(column(&check.column)?, versions.as_deref()))
            }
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

/// A writable publication has one incoming row per fact. Rule 7 may
/// recover a filter from that row. Test it before any selection, including
/// the case where the publication also stores a copy of the predicate.
fn incoming_filters(
    store: &Store,
    relation: &TestRelation<'_>,
    column: &impl Fn(&str) -> Result<Sql>,
) -> Result<Vec<(Sql, String)>> {
    if relation.conditions.is_empty() {
        return Ok(Vec::new());
    }
    let mut cells = cells_for(store)?;
    let (mut rows, untrusted) = rows_with_carriers(&mut cells, relation, RowSource::Incoming)?;
    let fields = fact::observed_fields(
        relation.conditions.iter().map(|&id| (relation.binding, id)),
        &mut store.fetch(),
    )?
    .into_keys()
    .collect();
    let filters = rows.with_deriver(
        relation.equations.iter(),
        &relation.conditions,
        |deriver, rows, mut values| {
            let mut tests = deriver.filter_tests(&relation.conditions, rows, &values)?;
            if values.exclude_filter_results(&relation.conditions, deriver.fetch)? {
                tests.extend(deriver.filter_tests(&relation.conditions, rows, &values)?);
            }
            if values.retain_filter_fields(&fields) {
                tests.extend(deriver.filter_tests(&relation.conditions, rows, &values)?);
            }
            Ok(tests)
        },
    )?;
    // Where rule 7 yields no implementation, the table itself enumerates
    // the subset. Other, independently recoverable filters still apply.
    if filters.is_empty() {
        return Ok(Vec::new());
    }
    let predicates = row_scalars(
        store,
        &rows.cells.local,
        rows.read,
        &untrusted,
        filters,
        column,
    )?;
    Ok(predicates
        .into_iter()
        .map(|(id, predicate)| {
            let inputs = super::equations::inputs(&rows, &[id])
                .into_iter()
                .collect::<Vec<_>>();
            let message = if inputs.is_empty() {
                "row outside declared filter".to_owned()
            } else {
                format!("row outside declared filter on {}", inputs.join(", "))
            };
            // Both NULL and false are outside the stored population.
            (
                Sql::case([(predicate, Sql::bool(false))], Sql::bool(true)),
                message,
            )
        })
        .collect())
}

/// Build all counterexamples on one raw row before snapshot/delta folding.
/// No evidence for a required fact check blocks the incoming batch.
pub(in crate::sql) fn violations(
    store: &Store,
    relation: &TestRelation<'_>,
    column: impl Fn(&str) -> Result<Sql>,
) -> Result<Vec<(Sql, String)>> {
    let checks = checks_on(store, relation, RowSource::Incoming)?;
    let problems = lower(store, &checks, &column)?;
    let mut violations = problems
        .into_iter()
        .zip(&checks)
        .map(|(problem, check)| {
            let message = match check.kind {
                FactCheckKind::Version => "invalid version for",
                FactCheckKind::When => "condition violated for",
            };
            (problem, format!("{message} {}", check.column))
        })
        .collect::<Vec<_>>();
    violations.extend(incoming_filters(store, relation, &column)?);
    Ok(violations)
}

#[cfg(test)]
mod tests;
