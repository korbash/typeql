//! Facts found by a key: `function:inverse(key)` (one lookup of the rows of
//! the function's population, or of each part of its recovered union), the
//! historical value of `asof`, and membership in a population or a set
//! parameter. Each is a lookup node (`relation::Lookup`); equal lookups are
//! one join.
use super::scope::{Binding, RowsId};
use super::value::{always_null, Value};
use super::{defect, Planner, Result};
use crate::formula::ExpressionKind;
use crate::semantic_plan::values::{Source, Value as Plan};
use crate::semantic_plan::Expr;
use crate::sql::relation::{JoinKey, Lookup, LookupKind, ValueOp};
use crate::sql::{scalar, scalar::PhysicalType, ParameterRole, Sql};
use crate::storage::{CellFormula, CellId};
use std::sync::Arc;

impl Planner<'_> {
    /// `function:inverse(receiver)`: the fact of the function's population
    /// whose value of `function` is the receiver, read by a lookup of its
    /// rows on that column (of each part's rows, for a recovered union).
    pub(super) fn lookup(
        &mut self,
        function: &CellId,
        receiver: &CellId,
        lookup: &crate::semantic_plan::Lookup,
        rows: RowsId,
    ) -> Result<Value> {
        let probe = match lookup {
            crate::semantic_plan::Lookup::Inverse => self.cell(receiver, rows)?,
            crate::semantic_plan::Lookup::DiscriminatedInverse { selected } => {
                Value::plain(self.discriminated_probe(function, receiver, selected, rows)?)
            }
            crate::semantic_plan::Lookup::Asof { next } => {
                return self.asof(function, receiver, *next, rows)
            }
        };
        let (formula, value) = self.fetch().read(function)?;
        let Plan::Metric(plan) = &value.value else {
            return defect("inverse of a non-metric");
        };
        let key = self.population_key(&plan.source, &formula)?;
        // The rows of the population, or of each part of a recovered union:
        // a part found by the key is joined on the key's columns.
        let targets = match self.store.selected_recovery(&key)? {
            Some((_, recovery)) if !recovery.parts.is_empty() => {
                let mut targets = Vec::new();
                for part in self.parts(&key, &recovery, &[])? {
                    targets.push(self.lookup_target(part)?);
                }
                targets
            }
            Some(_) => vec![self.recovered_rows(&key)?],
            // An image is looked up in its own rows by the columns of its key.
            None => self
                .rows_of(&formula, &plan.source, &[])?
                .into_iter()
                .map(|scope| self.lookup_target(scope))
                .collect::<Result<Vec<_>>>()?,
        };
        let mut found = Vec::new();
        for target in targets {
            let stored = self.cell(function, target)?;
            let (target, stored) = self.keyed(target, &stored.sql)?;
            let probe = match probe.tagged() {
                true => self.tag(&probe),
                false => probe.sql.clone(),
            };
            let Some((keys, tests)) = lookup_keys(&stored, &probe)? else {
                // The key never names a fact of these rows.
                continue;
            };
            let current = self.rows(target).clone();
            // A non-null-safe equality cannot match a null key. For tuples
            // use a nonnullable component, or project an explicit row marker.
            let witness = keys
                .iter()
                .find(|key| !key.null_safe || !key.probe.nullable())
                .map(|key| (key.column.clone(), key.probe.physical()));
            let (relation, witness, carrier) = match witness {
                Some((column, carrier)) => (current.relation.clone(), column, carrier),
                None => {
                    let alias = current.alias().ok_or_else(|| {
                        crate::CoreError::Internal("lookup target without an alias".into())
                    })?;
                    let mut select = crate::sql::relation::Select::new(vec![
                        Sql::all_columns(alias),
                        Sql::bool(true).aliased("__typeql_present"),
                    ]);
                    select.from = Some(crate::sql::relation::From::aliased(
                        current.relation.clone(),
                        alias,
                    ));
                    (
                        self.cte(&select.query(), "lookup_rows")?,
                        "__typeql_present".into(),
                        PhysicalType::Bool,
                    )
                }
            };
            let lookup = Lookup::keys(relation, keys, "q");
            let rows_found = self.found(target, lookup.clone());
            let identity = self.fact_of(&key, rows_found)?;
            let witness = Sql::found(&lookup, &witness, carrier);
            let strict = identity.sql.nulls_with(&witness);
            let present = witness.is_null(true);
            // Tuple reconstruction is not strict in its components. Guard
            // the whole decoded fact by evidence that a row actually matched.
            let needs_guard = !strict || !tests.is_empty();
            let present = Sql::predicates(true, false, tests.into_iter().chain([present]));
            let identity = if needs_guard {
                self.choice(vec![(present.clone(), identity)], Value::null())
            } else {
                identity
            };
            found.push((present, identity));
        }
        Ok(match found.len() {
            0 => Value::null(),
            1 => found.pop().expect("one fact").1,
            _ => self.choice(found, Value::null()),
        })
    }

    /// A filtered population is looked up in its filtered relation, while
    /// keeping the typed row bindings used to decode the found fact.
    fn lookup_target(&mut self, scope: super::scope::Scope) -> Result<RowsId> {
        // Scope joins are products. Their projections/tuples have no checked
        // injectivity proof (tuple injectivity requires one source image), so
        // inverse() rejects them. Physical vertical joins live in Rows instead.
        if !scope.joins.is_empty() {
            return defect("a lookup into joined rows");
        }
        let rows = scope.rows;
        if scope.conditions.is_empty() && !scope.has_read_conditions() {
            return Ok(rows);
        }
        let alias = self
            .rows(rows)
            .alias()
            .ok_or_else(|| crate::CoreError::Internal("lookup population without an alias".into()))?
            .to_owned();
        let query = self.select(vec![Sql::all_columns(&alias)], scope)?;
        let relation = self.cte(&query, "lookup_population")?;
        Ok(self.derive(rows, format!("lookup:{relation:?}"), |rows| {
            rows.relation = relation
        }))
    }

    /// The rows of a lookup with each computed component of the key they
    /// are found by (a decoded property) projected as a column of theirs,
    /// so the lookup joins on columns.
    fn keyed(&mut self, rows: RowsId, target: &Sql) -> Result<(RowsId, Sql)> {
        fn columns(
            value: &Sql,
            at: &dyn Fn(&str, &Sql) -> Sql,
            computed: &mut Vec<(String, Sql)>,
        ) -> Sql {
            use crate::sql::relation::Expression;
            let unshared = super::values::unshared(value);
            if let Expression::Value(ValueOp::Product(shape), parts) = unshared.0.as_ref() {
                return Sql::value(
                    ValueOp::Product(*shape),
                    parts.iter().map(|part| columns(part, at, computed)),
                );
            }
            if unshared.as_column().is_some() || value.constant().is_some() {
                return value.clone();
            }
            let name = format!("__typeql_key_{}", computed.len() + 1);
            computed.push((name.clone(), value.clone()));
            at(&name, value)
        }
        let current = self.rows(rows).clone();
        let Some(alias) = current.alias().map(str::to_owned) else {
            return Ok((rows, target.clone()));
        };
        let mut computed = Vec::new();
        let target = columns(
            target,
            &|name, value| Sql::column(&alias, name, value.physical(), true),
            &mut computed,
        );
        if computed.is_empty() {
            return Ok((rows, target));
        }
        let mut projection = vec![Sql::all_columns(&alias)];
        projection.extend(
            computed
                .into_iter()
                .map(|(name, value)| value.aliased(&name)),
        );
        let mut select = crate::sql::relation::Select::new(projection);
        select.from = Some(crate::sql::relation::From::aliased(
            current.relation.clone(),
            &alias,
        ));
        let relation = self.cte(&select.query(), "keyed")?;
        let keyed = self.derive(rows, format!("keyed:{relation:?}"), |rows| {
            rows.relation = relation
        });
        Ok((keyed, target))
    }

    /// The key of a lookup into a union of kinds stored in one column: where
    /// `selected` holds, the stored value read as the kind of the function.
    fn discriminated_probe(
        &mut self,
        function: &CellId,
        receiver: &CellId,
        selected: &CellId,
        rows: RowsId,
    ) -> Result<Sql> {
        let crate::semantic_plan::values::StaticType::Metric(metric) =
            self.fetch().read(function)?.1.r#type
        else {
            return defect("discriminated lookup of a non-metric");
        };
        let carrier = PhysicalType::logical(&metric.result)?;
        let (receiver_formula, _) = self.fetch().read(receiver)?;
        let (formula, expr) = self.resolved(&receiver_formula, &Expr::Input(*receiver))?;
        let Expr::Node(node) = &expr else {
            return defect("discriminated key that is not a stored column");
        };
        let ExpressionKind::Field { plan, name } = &node.kind else {
            return defect("discriminated key that is not a stored column");
        };
        let key = self.population_key(plan, &formula)?;
        let current = self.rows(rows).clone();
        // DiscriminatedInverse is generated by rule 4 over this read's column;
        // the public inverse API cannot construct its selected-column operand.
        let Some(Binding::Read { binding }) = current.binding(&key).cloned() else {
            return defect("a discriminated key outside the read");
        };
        let guard = self.cell(selected, rows)?.sql;
        // A column of one kind is read as it is stored; a mixed column is
        // read as stored and converted where the discriminator selects it.
        let stored = self.column(&binding, &current, name)?;
        if stored.physical() == carrier {
            return Ok(Sql::case([(guard, stored)], Sql::null()));
        }
        let raw = self.raw_column(&binding, &current, name)?;
        Ok(scalar::selected_payload(&raw, carrier, guard)?)
    }

    /// `function:asof(receiver)`: the value of a metric of groups keyed by
    /// time at the latest key at or before the receiver (or the earliest
    /// later one with `next`), read by a temporal lookup of its stage.
    fn asof(
        &mut self,
        function: &CellId,
        receiver: &CellId,
        next: bool,
        rows: RowsId,
    ) -> Result<Value> {
        let probe = self.cell(receiver, rows)?.sql;
        let (index, column) = self.stage_column(function)?;
        let physical = self.stage_physical(index, column);
        let stage = crate::sql::relation::RelationRef::Cte(self.stage_name(index));
        let group = self
            .stage_group_physical(index)
            .ok_or_else(|| crate::CoreError::Internal("asof of an ungrouped metric".into()))?;
        let alias = "s";
        let mut observations = crate::sql::relation::Select::new(vec![
            Sql::column(alias, "value", group, true).aliased("__key"),
            Sql::column(alias, &format!("__value_{}", column + 1), physical, true)
                .aliased("__value"),
        ]);
        observations.from = Some(crate::sql::relation::From::aliased(stage, alias));
        let target = self.cte(&observations.query(), "observed")?;
        let lookup = Arc::new(Lookup {
            relation: target,
            kind: LookupKind::Temporal { probe, next },
            hint: "asof_",
        });
        Ok(Value::plain(
            Sql::found(&lookup, "__value", physical).typed_nullable(physical, true),
        ))
    }

    /// `x:is(parameter)` for a set parameter: one lookup of the distinct
    /// values of the JSON array.
    pub(super) fn set_parameter(
        &mut self,
        formula: &CellFormula,
        probe: &Expr,
        name: &str,
        meta: &crate::formula::Metadata<Expr, Source, Source>,
        node: &super::values::Node,
        rows: RowsId,
    ) -> Result<Sql> {
        self.parameter(super::values::parameter(
            name,
            name,
            meta,
            ParameterRole::Set,
        ))?;
        let target = meta
            .physical_type
            .or(node.meta.physical_type)
            .ok_or_else(|| crate::CoreError::Internal("set parameter has no SQL carrier".into()))?;
        let member = scalar::recover(&Sql::flatten_value(), PhysicalType::Variant, target)?;
        let mut set = crate::sql::relation::Select::new(vec![member.aliased("__value")]);
        set.distinct = true;
        set.inline = true;
        let json = Sql::parameter(
            name,
            PhysicalType::Text,
            meta.value_type.as_ref().is_none_or(|data| data.nullable),
        );
        set.from = Some(crate::sql::relation::From::plain(
            crate::sql::relation::RelationRef::Flatten(json),
        ));
        let set = self.cte(&set.query(), "members")?;
        let probe = self.expr(formula, probe, rows)?.sql;
        let lookup = Lookup::equal(set, probe.clone(), "__value", false, "member_");
        let matched = Sql::found(&lookup, "__value", probe.physical());
        Ok(Sql::case(
            [(probe.is_null(false), Sql::null())],
            matched.is_null(true),
        ))
    }

    /// `x:is(P)` on the current fact: decided by the part of the rows, by a
    /// lookup that found the fact among the facts of `P`, by the base of a
    /// fact of several bases, or by membership among the distinct facts of
    /// `P`.
    pub(super) fn in_query(
        &mut self,
        formula: &CellFormula,
        probe: &Expr,
        candidate: &Expr,
        candidate_source: &Source,
        rows: RowsId,
    ) -> Result<Sql> {
        // The current fact of a part that decides the population.
        if let Some(part) = self.rows(rows).part.clone() {
            if let Some(inside) = self.part_member(formula, probe, candidate_source, &part, rows)? {
                return Ok(Sql::bool(inside));
            }
        }
        let found = self.expr(formula, probe, rows)?;
        // A fact found among the facts of the population is in it exactly
        // when it is found.
        if self.fact_identity(formula, candidate)? {
            let key = self.population_key(candidate_source, formula)?;
            if let super::value::Shape::Fact { rows: Some(at), .. } = &found.shape {
                if self.rows(*at).optional && self.rows(*at).binding(&key).is_some() {
                    return Ok(found.sql.is_null(true));
                }
            }
            // A known base decides membership without enumerating that base.
            if let super::value::Shape::Fact {
                base: Some(base), ..
            } = &found.shape
            {
                if let Some(candidate) = self.whole_base(formula, candidate_source)? {
                    return Ok(if *base == candidate {
                        found.sql.clone().is_null(true)
                    } else {
                        Sql::bool(false)
                    });
                }
            }
            // A fact whose identity carries its base is in a whole base when
            // it has that base.
            if found.tagged() {
                if let Some(base) = self.whole_base(formula, candidate_source)? {
                    return Ok(self.of_base(&found, &base));
                }
            }
        }
        self.membership(formula, &found, candidate, candidate_source)
    }

    /// Whether `probe` is a value of `candidate` on some fact of `source`: a
    /// lookup of the distinct non-null candidates. A null probe gives null.
    fn membership(
        &mut self,
        formula: &CellFormula,
        probe: &Value,
        candidate: &Expr,
        source: &Source,
    ) -> Result<Sql> {
        let mut candidates = Vec::new();
        for scope in self.rows_of(formula, source, &[])? {
            let member = self.expr(formula, candidate, scope.rows)?;
            candidates.push((member, scope));
        }
        // The members and the probe are laid out alike.
        let mut values = candidates
            .iter()
            .map(|(member, _)| member.clone())
            .collect::<Vec<_>>();
        values.push(probe.clone());
        let mut laid = self.alike(&values);
        let probe_sql = laid.pop().expect("the probe");
        let mut parts = Vec::new();
        for ((_, mut scope), member) in candidates.into_iter().zip(laid) {
            scope.conditions.push(member.clone().is_null(true));
            parts.push((vec![member.aliased("__value_1")], scope));
        }
        // One select of the distinct members, or the distinct members of the
        // union of the parts' selects.
        let relation = if parts.len() == 1 {
            let (projection, scope) = parts.pop().expect("one part");
            let mut select = crate::sql::relation::Select::new(projection);
            select.distinct = true;
            let query = self.select_from(select, scope, Vec::new())?;
            self.cte(&query, "members")?
        } else {
            let mut selects = Vec::new();
            for (projection, scope) in parts {
                selects.push(self.select(projection, scope)?);
            }
            self.cte(
                &crate::sql::relation::Query::union(selects, false),
                "members",
            )?
        };
        let lookup = Lookup::equal(relation, probe_sql.clone(), "__value_1", false, "member_");
        let matched = Sql::found(&lookup, "__value_1", probe_sql.physical());
        Ok(Sql::case(
            [(probe_sql.is_null(false), Sql::null())],
            matched.is_null(true),
        ))
    }
}

/// The join keys of a lookup of `probe` on the stored key `target`: one
/// column, or a tuple matched component by component. A component the
/// target holds as a literal is a condition on the probe; `None` when a
/// literal component never matches.
fn lookup_keys(target: &Sql, probe: &Sql) -> Result<Option<(Vec<JoinKey>, Vec<Sql>)>> {
    use crate::sql::relation::Expression;
    // The components of a tuple; a tuple present only under a condition (a
    // decoded stored tuple) has components present under it.
    fn parts(value: &Sql) -> Option<Vec<Sql>> {
        match super::values::unshared(value).0.as_ref() {
            Expression::Value(ValueOp::Product(_), parts) => Some(parts.clone()),
            Expression::Value(ValueOp::Scalar { .. }, inner) => parts(&inner[0]),
            Expression::Value(ValueOp::Case, arms) if arms.len() == 3 && always_null(&arms[2]) => {
                let condition = &arms[0];
                Some(
                    parts(&arms[1])?
                        .into_iter()
                        .map(|part| Sql::case([(condition.clone(), part)], Sql::null()))
                        .collect(),
                )
            }
            _ => None,
        }
    }
    // The leaves of a tuple (nested tuples flattened).
    fn leaves(value: &Sql, into: &mut Vec<Sql>) {
        match parts(value) {
            Some(parts) => parts.iter().for_each(|part| leaves(part, into)),
            None => into.push(value.clone()),
        }
    }
    let pairs = match (
        super::values::unshared(target).as_column(),
        parts(target),
        parts(probe),
    ) {
        (Some(_), _, _) => vec![(target.clone(), probe.clone())],
        (None, Some(_), Some(_)) => {
            let (mut columns, mut values) = (Vec::new(), Vec::new());
            leaves(target, &mut columns);
            leaves(probe, &mut values);
            if columns.len() != values.len() {
                return defect("an inverse of a key of another shape");
            }
            columns.into_iter().zip(values).collect()
        }
        // A tuple read from one stored column: its components are its
        // fields, in the kinds of the stored key's components.
        (None, Some(_), None) if probe.physical() == PhysicalType::Variant => {
            fn fields(probe: &Sql, target: &Sql, into: &mut Vec<Sql>) {
                for (position, component) in parts(target).unwrap_or_default().iter().enumerate() {
                    let carrier = match parts(component) {
                        Some(_) => PhysicalType::Variant,
                        None => component.physical(),
                    };
                    let field = Sql::value(ValueOp::Field { position, carrier }, [probe.clone()]);
                    match parts(component) {
                        Some(_) => fields(&field, component, into),
                        None => into.push(field),
                    }
                }
            }
            let (mut columns, mut values) = (Vec::new(), Vec::new());
            leaves(target, &mut columns);
            fields(probe, target, &mut values);
            columns.into_iter().zip(values).collect()
        }
        _ => return defect("an inverse of a computed key"),
    };
    let mut keys = Vec::new();
    let mut conditions = Vec::new();
    for (stored, value) in pairs {
        if let Some(literal) = stored.constant() {
            match value.constant() {
                Some(other) if other == literal => {}
                Some(_) => return Ok(None),
                None => conditions.push(Sql::value(ValueOp::Equal(false), [value, stored.clone()])),
            }
            continue;
        }
        let Some(column) = super::values::unshared(&stored).as_column().cloned() else {
            return defect("an inverse of a computed key component");
        };
        // An exact conversion to the stored kind; otherwise SQL compares the
        // values as they are.
        let value = if value.physical() == column.physical || value.is_literal_null() {
            value
        } else {
            match (
                value.physical().conversion(column.physical),
                column.physical.conversion(value.physical()),
            ) {
                (scalar::Conversion::Exact, _) => {
                    scalar::widen(&value, value.physical(), column.physical)?
                }
                // The relational equality widens the stored side instead.
                (_, scalar::Conversion::Exact) => value,
                _ => return Ok(None),
            }
        };
        keys.push((value, column.name));
    }
    if keys.is_empty() {
        return defect("an inverse of a key without stored columns");
    }
    // Components of a tuple compare null-safely (a tuple with a null
    // component is still a fact).
    let tuple = keys.len() > 1;
    let keys = keys
        .into_iter()
        .map(|(value, column)| JoinKey {
            probe: value,
            column,
            null_safe: tuple,
        })
        .collect();
    Ok(Some((keys, conditions)))
}
