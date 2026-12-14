//! The scalar promises needed for ingestion. Read the complete physical row
//! stream before the ordinary key/row conditions or any collapse by key.
use super::super::planner::QueryRecoveries;
use super::*;

/// Project the raw values and membership decisions together. The caller
/// substitutes the pinned batch for this scan before printing.
pub(in crate::sql) fn values(
    store: &Store,
    table: &TestRelation<'_>,
    checked: &[String],
) -> Result<(crosschecks::Ctes, Query)> {
    let mut cells = cells_for(store)?;
    let (mut rows, pin) = rows_with_carriers(&mut cells, table, RowSource::Incoming)?;
    let mut columns = Vec::new();
    let mut predicates = Vec::new();
    let mut shown = table.key.clone();
    for name in checked {
        if !shown.contains(name) {
            shown.push(name.clone());
        }
    }
    for name in &shown {
        let value = rows.column_value(name)?;
        let field = member(rows.cells, rows.read, name, value)?;
        columns.push((name.clone(), Some(field)));
        if checked.contains(name) {
            let valid = membership(rows.cells, value, &table.columns[name])?;
            let label = free_name(&format!("__valid_{}", predicates.len()), &shown);
            let field = member(rows.cells, rows.read, &label, valid)?;
            predicates.push((label, Some(field)));
        }
    }
    columns.extend(predicates);
    let population = rows.read;
    let (mut ctes, query, result) =
        QueryRecoveries::pinned(store, &cells.local, &population, &columns, &pin)?;
    if result.len() != columns.len() {
        return Err("unsupported validation column layout".into());
    }
    let source = "input_values";
    ctes.push((source.into(), query));
    let mut bad = Vec::new();
    let mut output = Vec::new();
    let mut checks = result[shown.len()..].iter();
    for (name, column) in shown.iter().zip(&result) {
        let raw = Sql::column("v", &column.name, physical(column.kind), true);
        output.push(raw.clone().aliased(name));
        if checked.contains(name) {
            let check = checks.next().ok_or("missing membership decision")?;
            let valid = Sql::column("v", &check.name, PhysicalType::Bool, false);
            bad.push(Sql::predicates(
                true,
                true,
                [raw.is_null(true), Sql::unary(Unary::Not, valid, true)],
            ));
        }
    }
    let mut violations = Select::new(output);
    violations.from = Some(From::aliased(RelationRef::Cte(source.into()), "v"));
    violations
        .clauses
        .push(Clause::Where(vec![Sql::predicates(false, true, bad)]));
    Ok((ctes, violations.query()))
}
