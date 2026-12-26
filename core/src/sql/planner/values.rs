//! Expressions as typed scalar nodes on rows: the translation of a cell,
//! and of each kind of expression node. A node's physical type and
//! nullability come from its children.
use super::scope::{Binding, RowsId, StageKey, TranslationKey, TranslationRows};
use super::layout::{ReadKind, Access, Value};
use super::{defect, guard, unsupported, Planner, Result};
use crate::formula::{ExpressionKind, Operator};
use crate::semantic_plan::values::{Completed, ScalarAccess, Value as Plan, ValueProperty};
use crate::semantic_plan::{identity::BuiltinKind, Expr, Type};
use crate::sql::relation::{Binary, Call, Expression, Literal, NativeOp, Unary, ValueOp};
use crate::sql::{scalar, scalar::PhysicalType, ParameterRole, Sql};
use crate::storage::{CellFormula, CellId, GraphCell};

pub(super) type Node = crate::formula::Expression<
    Expr,
    crate::semantic_plan::values::Source,
    crate::semantic_plan::values::Source,
>;

impl Planner<'_> {
    /// The value of a metric cell on `rows`.
    pub(super) fn metric(
        &mut self,
        formula: &CellFormula,
        value: &Completed,
        rows: RowsId,
    ) -> Result<Value> {
        match &value.value {
            Plan::Metric(plan) => {
                let crate::semantic_plan::values::StaticType::Metric(dtype) = &value.r#type else {
                    return self.expr(formula, &plan.expression, rows);
                };
                let layout = self.selection_layout(&dtype.result)?;
                let mut translated = self.expr_as(formula, &plan.expression, rows, None, layout)?;
                // A physical column is NULL exactly where its type admits
                // NULL: the row condition reads the nullable carrier, the
                // facts it keeps read the promised type. Rows of an optional
                // join stay nullable. Keep this local to the raw column cell.
                if matches!(formula.operation, crate::storage::cell_operation::Operation::ImplementationColumn(_))
                    && translated.sql.physical() != PhysicalType::Variant
                {
                    let null = crate::semantic_plan::Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
                    let nullable = !dtype.result.disjoint(&null)? || self.rows(rows).optional;
                    if nullable != translated.sql.nullable() {
                        translated.sql = translated.sql.with_nullable(nullable);
                    }
                }
                self.with_layout(translated, &dtype.result)
            }
            Plan::Literal { expression } => self.expr(formula, expression, rows),
            Plan::Error(cause) => Err(crate::CoreError::from(cause.clone()).into()),
            _ => defect("value of a non-metric cell"),
        }
    }

    /// The translation of a cell on `rows`: once per cell and rows.
    pub(super) fn cell(&mut self, id: &CellId, rows: RowsId) -> Result<Value> {
        if self.rows(rows).impossible { return Ok(Value::null()); }
        let address = (*id, rows);
        if let Some(known) = self.translation_keys.get(&address).and_then(|key| self.values.get(key)) {
            return Ok(known.clone());
        }
        crate::interrupt::planning_charge(1)?;
        let cell = self.fetch().cell(id)?;
        if matches!(cell.formula.operation, crate::storage::cell_operation::Operation::ImplementationChoice) {
            // Let the selected implementation determine row access and the
            // translation key. Other components may require different rows.
            return self.decode_component(*id, rows);
        }
        let (base, inputs) = self.reading_rows(*id, rows)?;
        let access = ScalarAccess::derive(id, self.fetch())?;
        // A constant metric may be read from a column. Two lookups of
        // the same table can find different rows, including a missing one.
        // Literals and constants on rows without a record still share SQL.
        let stored_constant = access == ScalarAccess::Constant
            && matches!(cell.result.value, Plan::Metric(_))
            && self.rows(base).bindings.iter().any(|(_, binding)| matches!(binding, Binding::Recovered(_)));
        let context = if inputs.is_empty() && !stored_constant {
            self.translation_rows(&access, base)
        } else {
            TranslationRows::Bound(base)
        };
        let key = TranslationKey { cell: *id, context, inputs };
        self.translation_keys.insert(address, key.clone());
        if let Some(known) = self.values.get(&key) { return Ok(known.clone()); }
        crate::interrupt::count_work(crate::interrupt::WorkKind::SqlTranslations);
        let rows = match context {
            TranslationRows::Bound(_) if !key.inputs.is_empty() => rows,
            TranslationRows::Bound(base) => base,
            TranslationRows::Input(_) | TranslationRows::Constant => self.without_part(base),
        };
        let value = self.translate_cell(id, &cell, rows)?;
        self.values.insert(key, value.clone());
        Ok(value)
    }

    fn translation_rows(&self, access: &ScalarAccess, rows: RowsId) -> TranslationRows {
        let current = self.rows(rows);
        match access {
            ScalarAccess::Constant => TranslationRows::Constant,
            ScalarAccess::Read(key) if !current.pending_population_guard
                && current.premises.is_empty() && current.branch_start.is_none()
                && current.alias().is_some()
                && matches!(current.binding(key), Some(Binding::Read { .. })) =>
            {
                TranslationRows::Input(current.origin.expect("interned rows"))
            }
            _ => TranslationRows::Bound(rows),
        }
    }

    fn translate_cell(
        &mut self,
        id: &CellId,
        cell: &GraphCell,
        rows: RowsId,
    ) -> Result<Value> {
        if self.untrusted.is_some() {
            if let Some(value) = self.linked_scalar(id, rows)? {
                return Ok(value);
            }
        }
        let formula = &cell.formula;
        let value = &cell.result;
        if matches!(value.value, Plan::Set { .. }) {
            return self.fact(cell, rows);
        }
        if matches!(formula.operation, crate::storage::cell_operation::Operation::KnownReference) {
            let Some(crate::storage::CellInput::Cell(raw)) = formula.inputs.first() else {
                return defect("missing primary reference key");
            };
            let Some(target) = self.declared_value_type(id)? else {
                return defect("missing primary reference type");
            };
            return Ok(self.cell(raw, rows)?.as_fact(super::stored::nominal_domain(&target)?, None));
        }
        // The value of a slot is its expression over the read, carried in the
        // physical type of its formula: the logical type never depends on
        // the physical one (semantics §5.3).
        if matches!(formula.operation, crate::storage::cell_operation::Operation::ImplementationSlot(_)) {
            let Some(crate::storage::CellInput::Cell(expression)) = formula.inputs.get(2) else {
                return defect("a slot without its expression");
            };
            let inner = self.cell(expression, rows)?;
            let target = match &value.r#type {
                crate::semantic_plan::values::StaticType::Metric(metric) => PhysicalType::logical(&metric.result).ok(),
                _ => None,
            };
            let source = inner.sql.physical();
            let nullable = match &value.value {
                Plan::Metric(plan) => plan.properties.nullable,
                _ => true,
            };
            return Ok(match target {
                Some(target) if target != PhysicalType::Variant && source != PhysicalType::Variant => {
                    let sql = if target == source { Ok(inner.sql.clone()) } else { scalar::widen(&inner.sql, source, target) };
                    match sql {
                        Ok(sql) => Value::plain(sql.typed_nullable(target, nullable && inner.sql.nullable())),
                        Err(_) => inner,
                    }
                }
                _ => inner,
            });
        }
        // A metric of groups read outside the stage of its groups is read
        // from that stage, on the current fact.
        if let Plan::Metric(plan) = &value.value {
            let mut own_stage = false;
            if let crate::semantic_plan::values::Source::Group { .. } = &plan.source {
                let key = StageKey {
                    input: super::scope::StageInput::grouped_cell(id, self.fetch())?,
                    level: self.aggregate_depth(id)?,
                };
                own_stage = !matches!(&plan.expression, Expr::Node(node) if matches!(node.kind, ExpressionKind::First { .. }))
                    && self.rows(rows).stage.is_some_and(|stage| {
                        self.stage_indices.get(&key) == Some(&stage)
                    });
                if !own_stage {
                    if let Some(stored) = self.stored_read(id, rows)? {
                        return Ok(stored);
                    }
                    return self.aggregate(id, None, rows);
                }
            }
            // A formula a table of the rows' record stores is read from it
            // when the decision says so (semantics §5.4.2, item 3): its
            // formula is not translated.
            if !own_stage {
                if let Some(stored) = self.stored_read(id, rows)? {
                    return Ok(stored);
                }
                let attempt = self.attempt;
                if let Some(path) = attempt.stored_continuation(*id, formula, &plan.expression, self)? {
                    return self.apply_continuation(path, rows);
                }
            }
        }
        let Some(dtype) = (match &value.r#type {
            crate::semantic_plan::values::StaticType::Metric(metric) => Some(metric.result.clone()),
            _ => None,
        }) else { return self.metric(formula, value, rows); };
        let null = crate::semantic_plan::Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
        let clean = dtype.without_null(&null)?;
        // Scalar, already typed pointwise cells keep their existing read.
        // A union or reference needs a carrier in the reader before its
        // alternatives or access path are translated.
        if !matches!(clean.logical_node(), Some(crate::sets::Node::Union { .. }))
            && super::stored::nominal_domain(&clean)?.is_none()
            && !matches!(&value.value, Plan::Metric(plan)
                if matches!(&plan.expression, Expr::Node(node) if node.meta.product_field.is_some()))
        {
            let result = self.metric(formula, value, rows)?;
            if result.sql.physical() != PhysicalType::Variant { return Ok(result); }
            let kind = self.read_kind(&dtype)?;
            return self.read_kind_value(result, kind.as_ref());
        }
        let narrowed = self.type_on_rows(id, dtype, rows)?;
        self.metric_as(formula, value, rows, &narrowed)
    }

    pub(super) fn metric_as(&mut self, formula: &CellFormula, value: &Completed, rows: RowsId,
        dtype: &crate::semantic_plan::Type,
    ) -> Result<Value> {
        let kind = self.read_kind(dtype)?;
        let layout = self.selection_layout(dtype)?;
        match (&value.value, &kind) {
            (Plan::Metric(plan), _) if kind.is_some() || layout.is_some() => {
                let translated = self.expr_as(formula, &plan.expression, rows, kind.as_ref(), layout)?;
                self.with_layout(translated, dtype)
            }
            _ => self.metric(formula, value, rows),
        }
    }

    fn expr_as(&mut self, formula: &CellFormula, expr: &Expr, rows: RowsId,
        kind: Option<&ReadKind>, layout: Option<usize>,
    ) -> Result<Value> {
        if kind.is_none() && layout.is_none() { return self.expr(formula, expr, rows); }
        if let Expr::Node(node) = expr {
            match &node.kind {
                ExpressionKind::Case { branches, default } => return self.case(formula, branches, default, rows, kind, layout),
                ExpressionKind::Coalesce { arguments } => {
                    let values = arguments.iter().map(|argument| {
                        self.expr_as(formula, argument, rows, kind, None)
                    }).collect::<Result<Vec<_>>>()?;
                    return Ok(self.coalesce_values(values, layout));
                }
                ExpressionKind::Call { arguments, .. } if node.meta.product_field.is_some() => {
                    if let (Some(ReadKind::Scalar(carrier)), Some(field), [product]) =
                        (kind, node.meta.product_field, arguments.as_slice())
                    {
                        let product = self.expr(formula, product, rows)?;
                        let projected = match &node.meta.field_name {
                            Some(role) => self.role_value(&product, role, *carrier),
                            None => self.field_value(&product, field.position, *carrier),
                        };
                        return self.read_kind_value(projected, kind);
                    }
                }
                _ => {}
            }
        }
        let value = self.expr(formula, expr, rows)?;
        self.read_kind_value(value, kind)
    }

    pub(super) fn expr(
        &mut self,
        formula: &CellFormula,
        expr: &Expr,
        rows: RowsId,
    ) -> Result<Value> {
        match expr {
            Expr::ImplementationChoice(_) => defect("an implementation choice outside its physical cell"),
            Expr::Input(id) => {
                let rows = self.input_rows(*id, rows)?;
                self.cell(id, rows)
            }
            Expr::Apply { function, receiver } => self.apply(function, receiver, rows),
            Expr::Lookup {
                function,
                receiver,
                lookup,
            } => self.lookup(function, receiver, lookup, rows),
            Expr::Node(node) => self.node_value(formula, node, rows),
        }
    }

    fn sql(&mut self, formula: &CellFormula, expr: &Expr, rows: RowsId) -> Result<Sql> {
        Ok(self.expr(formula, expr, rows)?.sql)
    }

    /// The current fact of a set whose population is bound to the rows.
    pub(super) fn fact(&mut self, cell: &GraphCell, rows: RowsId) -> Result<Value> {
        let Some(source) = self.set_source(cell)? else {
            return defect("fact of a non-set");
        };
        let key = source.address();
        if self.rows(rows).binding(key).is_none() {
            // A filter keeps its owning formula for predicate translation.
            let mut predicates = Vec::new();
            if let Some(binding) = self.holder(&source, &mut predicates, rows)? {
                let held = self.bind(rows, key, binding);
                let fact = self.fact_of(key, held)?;
                return self.where_holds(&cell.formula, &predicates, fact, held);
            }
        }
        self.fact_of(key, rows)
    }

    /// `value` where every predicate holds on the facts of `rows`, null
    /// elsewhere.
    pub(super) fn where_holds(
        &mut self,
        formula: &CellFormula,
        predicates: &[Expr],
        value: Value,
        rows: RowsId,
    ) -> Result<Value> {
        if predicates.is_empty() {
            return Ok(value);
        }
        let mut holds = Vec::new();
        for predicate in predicates {
            holds.push(self.expr(formula, predicate, rows)?.sql);
        }
        let holds = Sql::predicates(true, false, holds);
        let holds = Sql::native(
            crate::sql::relation::NativeOp::Coalesce,
            [holds, Sql::bool(false)],
        );
        let value = guard::guarded(value, &holds);
        Ok(self.choice(vec![(holds, value)], Value::null()))
    }

    /// A common inverse tells us which row to fetch. Its value is a
    /// canonical local key only for an actual projection of that key.
    /// Recover the nominal base from a stored, exhaustive rule-6 CASE on
    /// this same fact. Never infer the base from the number or its range.
    fn union_identity(
        &mut self,
        binding: &super::scope::RecoveredBinding,
        field: &str,
        dtype: &Type,
        local: &Value,
        rows: RowsId,
    ) -> Result<Option<Value>> {
        use crate::semantic_plan::{domains::Domain, subject::member_receiver};
        use crate::storage::cell_operation::Operation;
        let Some(roots) = dtype.nominal_roots().filter(|roots| roots.len() > 1) else {
            return Ok(None);
        };
        let recovery = &binding.record.recovery;
        let selection = recovery.target_selection.cell(self.store)?;
        let columns = crate::storage::bindings::columns(self.store, &selection)?;
        let Some((_, column)) = columns.iter().find(|(name, _)| name == field) else {
            return Ok(None);
        };
        let key = crate::semantic_plan::values::stored_key(*column, self.fetch())?;
        let key = self.fetch().cell(&key)?;
        if !matches!(&key.formula.operation, Operation::PiecewiseMember(m)
            if matches!(m.name.as_deref(), Some("@key[1]" | "@key.whole")))
        {
            return Ok(None);
        }
        let Some(receiver) = member_receiver(&key.formula) else { return Ok(None) };
        // A saved alias and the selected recovery may have distinct
        // addresses. Prove coverage in both directions on the logical sets.
        let target = recovery.target.cell(self.store)?;
        let Some(domain) = Domain::dimension_cell(&target, self.fetch())? else { return Ok(None) };
        let Some(key_domain) = Domain::dimension_cell(receiver, self.fetch())? else { return Ok(None) };
        if !domain.equivalent(&key_domain)? {
            return Ok(None);
        }
        for entry in &recovery.stored {
            if entry.read != Some(binding.read.index()) {
                continue;
            }
            let Some(slot) = &entry.cell else { continue };
            let Some(cases) = crate::recoverability::nominal_discriminator(
                entry.formula, &domain, &roots, self.fetch(),
            )? else { continue };
            let tag = self.decode(&slot.cell(self.store)?, rows)?;
            let mut arms = Vec::new();
            for (base, literal) in cases {
                let test = self.equal_values(tag.clone(), Value::plain(crate::sql::literal(&literal)?), false)?;
                arms.push((test, local.clone().as_fact(Some(base), Some(rows))));
            }
            let fact = self.choice(arms, Value::null());
            return Ok(Some(fact.with_common_row(rows, local.sql.clone())));
        }
        Ok(None)
    }

    /// The current fact of the population `key` bound to the rows: the value
    /// of its identifying property, or the value of a fact of an image.
    pub(super) fn fact_of(&mut self, key: &str, rows: RowsId) -> Result<Value> {
        let current = self.rows(rows).clone();
        match current.binding(key).cloned() {
            Some(super::scope::Binding::Product { fact }) => Ok(fact),
            Some(Binding::Projection(projection)) => {
                let fact = self.cell(&projection.fact, rows)?;
                Ok(fact.as_fact(current.domain, Some(rows)))
            }
            Some(super::scope::Binding::Value { physical, group }) => {
                let nullable = current.image_stage.is_some()
                    && group.as_ref().is_some_and(|group| group.sql.nullable());
                let sql = match physical {
                    // A composite value is laid out in columns; its logical
                    // column reads them back.
                    PhysicalType::Variant => current.logical("value"),
                    physical => current.at("value", physical, nullable),
                };
                let fact = match group {
                    // The value keeps the shape of the key it was grouped by.
                    Some(group) => {
                        let value = super::layout::reshaped(&group, sql);
                        if matches!(value.shape, Access::Plain) {
                            Value::fact(value.sql, current.domain.clone(), None)
                        } else {
                            value
                        }
                    }
                    None => Value::fact(sql, current.domain.clone(), None),
                };
                if let (Some(origin), Some(stage)) = (current.origin, current.image_stage) {
                    self.group_key_reads.insert((origin, fact.sql.1), stage);
                }
                Ok(fact)
            }
            Some(super::scope::Binding::Recovered(bound)) => {
                let recipe = |planner: &mut Self, name: &str| {
                    planner.identity_recipe(&bound.record, bound.read.index(), name)
                };
                // A fact that is the value of its key: the tuple of its fields.
                if !current.fact_value.is_empty() {
                    let mut projections = Vec::new();
                    for (path, field) in current.fact_value.clone() {
                        let decoded = recipe(self, &field)?;
                        projections.push((path, self.decode(&decoded, rows)?));
                    }
                    let dtype = current.recovered_type.as_ref().ok_or_else(|| {
                        crate::CoreError::Internal("recovered projections without their fact type".into())
                    })?;
                    return Ok(fact_tuple(self, dtype, projections)?
                        .as_fact(current.domain.clone(), Some(rows))
                        .from_part(current.part.as_deref()));
                }
                let Some(identity) = current.identity.clone() else {
                    return defect("fact without an identity");
                };
                // The record's join key is a physical choice. If this
                // base has a local key, read that property on the fact,
                // joining its supplier if the current read lacks it.
                if let Some(crate::semantic_plan::identity::BaseIdentity::Declared(root)) =
                    &current.domain
                {
                    if let Some(metric) = self.store.cell_base_key(root)? {
                        // No formula asked for this read, so the demand pass
                        // cannot foresee it, while the search still compares
                        // its suppliers. A formula that reads the key demands
                        // it on its own.
                        let misses = self.materialization_misses;
                        let identity = self.cell(&metric, rows);
                        self.materialization_misses = misses;
                        return Ok(identity?
                            .as_fact(current.domain.clone(), Some(rows))
                            .from_part(current.part.as_deref()));
                    }
                }
                let field = identity;
                let decoded = recipe(self, &field)?;
                let identity = self.decode(&decoded, rows)?;
                // Facts of several bases (a recovered union) are their
                // identities, each carrying its base.
                if current.domain.is_none() {
                    if identity.tagged() {
                        return Ok(identity);
                    }
                    if let Some(dtype) = &current.recovered_type {
                        if let Some(typed) = self.union_identity(&bound, &field, dtype, &identity, rows)? {
                            return Ok(typed);
                        }
                    }
                }
                Ok(Value::fact(
                    identity.sql,
                    current.domain.clone(),
                    Some(rows),
                ).from_part(current.part.as_deref()))
            }
            // require_public_fact excludes execution-local read identities;
            // recovery supplies a logical identity before facts are read.
            Some(super::scope::Binding::Read { .. }) => defect("the fact of a read row"),
            None => unsupported("a fact from a set unavailable in this view"),
        }
    }

    /// A node on `rows`, by the rows each of its operands is read on
    /// (`operands::reads`, the demand pass's owner too).
    fn node_value(&mut self, formula: &CellFormula, node: &Node, rows: RowsId) -> Result<Value> {
        use super::operands::Reads;
        Ok(match super::operands::reads(node) {
            Reads::Pointwise(_) => return self.pointwise(formula, node, rows),
            Reads::Field { plan, name } => return self.field(formula, plan, name, rows),
            Reads::Measure { name, metric, .. } => Value::plain(self.aggregated(formula, node, name, metric, rows)?),
            Reads::First { .. } => return defect("ordered selection outside its group"),
            Reads::Top { .. } => self.top(formula, node, rows)?,
            Reads::Window { .. } => self.windowed(formula, node, rows)?,
            Reads::InQuery { probe, candidate, candidates } => {
                Value::plain(self.in_query(formula, probe, candidate, candidates, rows)?)
            }
        })
    }

    /// A node whose operands are all read on `rows`.
    fn pointwise(&mut self, formula: &CellFormula, node: &Node, rows: RowsId) -> Result<Value> {
        Ok(match &node.kind {
            ExpressionKind::Null {} => Value::null(),
            ExpressionKind::Unit {} => Value::unit(),
            ExpressionKind::Literal { value: literal } => {
                if node.meta.nonfinite {
                    return Err(
                        crate::CoreError::from("SQL literals must be finite numbers").into(),
                    );
                }
                Value::plain(crate::sql::literal(literal)?)
            }
            ExpressionKind::Compare {
                left,
                right,
                operator,
            } => return self.compare(formula, left, right, *operator, rows),
            ExpressionKind::Binary {
                left,
                right,
                operator: Operator::Divide,
            } => {
                // `x / 0 = null`; a raw division by zero fails the whole query.
                let divisor = self.sql(formula, right, rows)?;
                // A nonzero literal needs no test. A divisor its type promises
                // nonzero takes the total form, typed without NULL: the promise
                // is of facts, and SQL may divide on rows that are not facts.
                let literal = divisor.nonzero_literal();
                let proven = !literal && self.operand_proof(right, rows, crate::semantic_plan::nonzero)?;
                let dividend = self.sql(formula, left, rows)?;
                let dividend = match dividend.physical() {
                    PhysicalType::Decimal => scalar::decimal_dividend(&dividend),
                    source => crate::sql::decimal_operand(&dividend, Some(source))?,
                };
                Value::plain(match (literal, proven) {
                    (true, _) => Sql::compare(Binary::NonzeroDivision, dividend, divisor, true),
                    (false, true) => Sql::compare(Binary::PromisedDivision, dividend, divisor, true),
                    (false, false) => Sql::binary(
                        Operator::Divide, dividend, Sql::call(Call::NullIf, [divisor, Sql::int(0)]), true,
                    ),
                })
            }
            ExpressionKind::Binary {
                left,
                right,
                operator,
            } => {
                let left = self.sql(formula, left, rows)?;
                let right = self.sql(formula, right, rows)?;
                Value::plain(Sql::value(ValueOp::Arithmetic(*operator), [left, right]))
            }
            ExpressionKind::Boolean {
                left,
                right,
                operator,
            } => {
                let left = self.sql(formula, left, rows)?;
                let and = *operator == Operator::And;
                let op = ValueOp::Boolean { and };
                let right = self.sql(formula, right, rows)?;
                if !right.row_may_raise() {
                    return Ok(Value::plain(Sql::value(op, [left, right])));
                }
                // An operand that may fail is evaluated only where the left
                // operand does not already decide the result.
                let (stop, decided) = if and {
                    (
                        Sql::unary(
                            Unary::Not,
                            Sql::native(
                                crate::sql::relation::NativeOp::Coalesce,
                                [left.clone(), Sql::bool(true)],
                            ),
                            false,
                        ),
                        false,
                    )
                } else {
                    (
                        Sql::native(
                            crate::sql::relation::NativeOp::Coalesce,
                            [left.clone(), Sql::bool(false)],
                        ),
                        true,
                    )
                };
                let undecided = Sql::unary(
                    Unary::Not,
                    Sql::native(
                        crate::sql::relation::NativeOp::Parenthesized,
                        [stop.clone()],
                    ),
                    false,
                );
                let right = guard::guard_sql(&right, &undecided);
                Value::plain(Sql::case(
                    [(stop, Sql::bool(decided))],
                    Sql::value(op, [left, right]),
                ))
            }
            ExpressionKind::Unary { operator, operand } => Value::plain(Sql::unary(
                if *operator == Operator::Not {
                    Unary::Not
                } else {
                    Unary::Negative
                },
                self.sql(formula, operand, rows)?,
                true,
            )),
            ExpressionKind::Call { name, arguments } => {
                if name == "typeql_id_type" {
                    let [Expr::Input(id)] = arguments.as_slice() else {
                        return defect("system type needs one typed input");
                    };
                    let shape = self.declared_value_type(id)?.ok_or_else(|| crate::CoreError::Internal("missing system ID type".into()))?;
                    let value = self.expr(formula, &arguments[0], rows)?;
                    return self.identity_type(value, &shape).map(Value::plain);
                }
                if let Some(field) = &node.meta.product_field {
                    // A role of a product value: the component of a tuple
                    // built here, otherwise the field of its layout.
                    let [product] = arguments.as_slice() else {
                        return defect("product field of several values");
                    };
                    let product = self.expr(formula, product, rows)?;
                    let carrier = node.meta.physical_type.unwrap_or(PhysicalType::Variant);
                    match &node.meta.field_name {
                        Some(role) => self.role_value(&product, role, carrier),
                        None => self.field_value(&product, field.position, carrier),
                    }
                } else if name == crate::formula::ValueShape::MATCHES {
                    // Whether a union value is of one alternative shape.
                    let [operand] = arguments.as_slice() else {
                        return defect("shape test of several values");
                    };
                    let shape = node.meta.shape.clone().ok_or_else(|| {
                        crate::CoreError::Internal("shape membership has no layout".into())
                    })?;
                    let operand = self.expr(formula, operand, rows)?;
                    // A fact has a base where the alternative taken is a
                    // fact of that base.
                    if let crate::formula::ValueShape::Domain(crate::model::FactDomain::Nominal(
                        base,
                    )) = &shape
                    {
                        if !matches!(operand.shape, Access::Plain) {
                            return Ok(Value::plain(self.of_base(&operand, base)?));
                        }
                    }
                    let operand = self.tag(&operand);
                    let shape = self.shape(shape);
                    Value::plain(Sql::value(ValueOp::ShapeMatches(shape), [operand]))
                } else if name == "tuple" {
                    let mut values = Vec::new();
                    for argument in arguments {
                        values.push(self.expr(formula, argument, rows)?);
                    }
                    let roles = node.meta.shape.clone().or_else(|| {
                        node.meta.named_fields.as_ref().map(|fields| {
                            crate::formula::ValueShape::Roles(
                                fields.iter().map(|field| field.name.clone()).collect(),
                            )
                        })
                    });
                    let shape = match roles {
                        Some(roles) => self.shape(roles),
                        None => crate::sql::relation::Shape::Product {
                            roles: None,
                            arity: values.len(),
                        },
                    };
                    self.construct_product(shape, values)
                } else if node.meta.physical_type.is_some() {
                    return defect(format!("call {name} with layout metadata"));
                } else {
                    Value::plain(self.call(formula, name, arguments, rows)?)
                }
            }
            ExpressionKind::NullCheck { value: operand } => {
                // A fact is missing exactly when its identity is; a choice
                // of facts where the fact of the taken alternative is.
                let operand = self.expr(formula, operand, rows)?;
                Value::plain(super::layout::missing(&operand, node.meta.negated))
            }
            ExpressionKind::Coalesce { arguments } => {
                let values = arguments.iter().map(|argument| {
                    self.expr(formula, argument, rows)
                }).collect::<Result<Vec<_>>>()?;
                self.coalesce_values(values, None)
            }
            ExpressionKind::Case { branches, default } => {
                return self.case(formula, branches, default, rows, None, None)
            }
            ExpressionKind::Parameter { name } => {
                self.parameter(parameter(name, name, &node.meta, ParameterRole::Value))?;
                Value::plain(Sql::parameter(
                    name,
                    node.meta.physical_type.unwrap_or(PhysicalType::Variant),
                    node.meta
                        .value_type
                        .as_ref()
                        .is_none_or(|data| data.nullable),
                ))
            }
            ExpressionKind::In {
                value: probe,
                candidates,
            } => {
                if candidates.is_empty() {
                    return Ok(Value::plain(Sql::bool(false)));
                }
                if let [candidate] = candidates.as_slice() {
                    if let (_, Expr::Node(set)) = self.resolved(formula, candidate)? {
                        if let ExpressionKind::Parameter { name } = &set.kind {
                            return Ok(Value::plain(
                                self.set_parameter(formula, probe, name, &set.meta, node, rows)?,
                            ));
                        }
                    }
                }
                let mut values = Vec::new();
                for candidate in candidates {
                    values.push(self.sql(formula, candidate, rows)?);
                }
                let probe = self.sql(formula, probe, rows)?;
                Value::plain(Sql::value(
                    ValueOp::In,
                    std::iter::once(probe).chain(values),
                ))
            }
            ExpressionKind::RangeContains {
                value: operand,
                parameter: range,
            } => {
                let (_, range) = self.resolved(formula, range)?;
                let Expr::Node(range) = range else {
                    return Err(crate::CoreError::from(
                        "range parameter must be a parameter expression",
                    )
                    .into());
                };
                let ExpressionKind::Parameter { name } = &range.kind else {
                    return Err(crate::CoreError::from(
                        "range parameter must be a parameter expression",
                    )
                    .into());
                };
                for (bound, role) in [
                    ("from", ParameterRole::RangeStart),
                    ("to", ParameterRole::RangeEnd),
                ] {
                    self.parameter(parameter(
                        &format!("{name}_{bound}"),
                        name,
                        &range.meta,
                        role,
                    ))?;
                }
                let operand = self.sql(formula, operand, rows)?;
                let physical = range.meta.physical_type.unwrap_or(operand.physical());
                let from = Sql::parameter(&format!("{name}_from"), physical, true);
                let to = Sql::parameter(&format!("{name}_to"), physical, true);
                Value::plain(Sql::native(
                    crate::sql::relation::NativeOp::Coalesce,
                    [
                        Sql::predicates(
                            true,
                            true,
                            [
                                Sql::binary(Operator::GreaterEqual, &operand, from, true),
                                Sql::binary(Operator::Less, operand, to, true),
                            ],
                        ),
                        Sql::bool(false),
                    ],
                ))
            }
            ExpressionKind::Field { .. }
            | ExpressionKind::Aggregate { .. }
            | ExpressionKind::First { .. }
            | ExpressionKind::Top { .. }
            | ExpressionKind::Window { .. }
            | ExpressionKind::InQuery { .. } => return defect("a node read on other rows translated pointwise"),
        })
    }

    /// `case`: each branch value where its condition holds and every earlier
    /// condition does not, the default elsewhere. On the facts of a part the
    /// narrowing engine decides which branches are taken (top down: only for
    /// a reached `case`). A branch value that may fail looks up its keys
    /// only where it is selected.
    fn case(
        &mut self,
        formula: &CellFormula,
        branches: &[crate::formula::Branch<Expr>],
        default: &Expr,
        rows: RowsId,
        kind: Option<&ReadKind>,
        layout: Option<usize>,
    ) -> Result<Value> {
        let (branches, default) = match self.rows(rows).part.clone() {
            Some(part) => self.part_branches(formula, branches, default, &part, rows)?,
            None => (branches.iter().collect(), default),
        };
        let mut prefix = None;
        let mut planned_tests = 0;
        let mut arms: Vec<(Sql, Value)> = Vec::new();
        let mut remaining = rows;
        for branch in branches {
            if self.rows(remaining).impossible { break; }
            let selected = self.branch_premise(remaining, &branch.when, true)?;
            if self.rows(selected).impossible { continue; }
            let mut when = self.sql(formula, &branch.when, remaining)?;
            // A nominal test may become false only after the current read
            // supplies the fact's concrete base. A disjoint branch has no
            // property binding on these rows and must not request one.
            if when.constant_bool() == Some(false) {
                continue;
            }
            if when.has_fallible_lookup() {
                for (earlier, _) in &arms[planned_tests..] {
                    prefix = Some(guard::reject(prefix, earlier));
                }
                planned_tests = arms.len();
                if let Some(prefix) = &prefix {
                    when = guard::guard_sql(&when, prefix);
                }
            }
            arms.push((when, self.expr_as(formula, &branch.then_value, selected, kind, None)?));
            remaining = self.branch_premise(remaining, &branch.when, false)?;
        }
        let mut otherwise = if self.rows(remaining).impossible {
            // Rejecting the last arm left no rows. Its value is the default
            // after the preceding tests, unless the test itself can fail or
            // guards a fallible value (including the probe of a lookup).
            arms.pop_if(|(when, value)| !when.may_raise() && !value.sql.may_raise())
                .map_or_else(Value::null, |(_, value)| value)
        } else {
            self.expr_as(formula, default, remaining, kind, None)?
        };
        if arms.is_empty() {
            return Ok(otherwise);
        }
        // One selected-arm number names the whole decision if its guard
        // needs the preceding tests. A sole condition, or a total Boolean
        // preceded only by null tests of that same value, can guard its
        // own arm: TRUE never selects any of those preceding arms.
        let sole_arm = arms.len() == 1;
        let direct = if sole_arm {
            Some((1, arms[0].0.clone()))
        } else {
            arms.iter().enumerate().skip(1).find_map(|(index, (when, _))| {
                (when.physical() == PhysicalType::Bool
                    && !when.row_may_raise()
                    && arms[..index].iter().all(|(earlier, _)| match earlier.0.as_ref() {
                        Expression::Value(ValueOp::IsNull(false), parts)
                        | Expression::Native(NativeOp::IsNull { negated: false, .. }, parts) => {
                            parts[0] == *when
                        }
                        _ => false,
                    }))
                .then(|| (index as i64 + 1, when.clone()))
            })
        };
        let selected = Sql::case(
            arms.iter()
                .enumerate()
                .map(|(index, (when, _))| (when.clone(), Sql::int(index as i64 + 1))),
            Sql::int(0),
        );
        let selects = |index| match (&direct, index) {
            (Some((arm, when)), index) if index == *arm => when.clone(),
            (Some((_, when)), 0) if sole_arm => Sql::unary(
                Unary::Not,
                Sql::value(ValueOp::Coalesce, [when.clone(), Sql::bool(false)]),
                true,
            ),
            _ => Sql::binary(Operator::Equal, selected.clone(), Sql::int(index), true),
        };
        for (index, (_, value)) in arms.iter_mut().enumerate() {
            let condition = selects(index as i64 + 1);
            *value = guard::guarded(value.clone(), &condition);
        }
        let condition = selects(0);
        otherwise = guard::guarded(otherwise, &condition);
        // Keep nullable selection explicit before matching grouping populations.
        if let [(missing, absent), (when, yes)] = arms.as_slice() {
            if absent.always_null()
                && matches!(yes.shape, Access::Plain)
                && matches!(otherwise.shape, Access::Plain)
                && matches!(
                    missing.0.as_ref(),
                    Expression::Value(ValueOp::IsNull(false), parts) if parts[0] == *when
                )
            {
                let choice = Sql::case([(when.clone(), yes.sql.clone())], otherwise.sql);
                return Ok(Value::plain(Sql::case(
                    [(when.clone().is_null(true), choice)],
                    Sql::null(),
                )));
            }
        }
        Ok(self.choose(arms, otherwise, layout))
    }

    /// `left operator right`. Facts compare by base and identity; values of
    /// different kinds are never equal (the relational lowering decides it).
    fn compare(
        &mut self,
        formula: &CellFormula,
        left: &Expr,
        right: &Expr,
        operator: Operator,
        rows: RowsId,
    ) -> Result<Value> {
        if let Some((_, range)) = self.truncation_range(formula, left, right, operator, rows)? {
            return Ok(Value::plain(range));
        }
        let left = self.expr(formula, left, rows)?;
        let right = self.expr(formula, right, rows)?;
        if matches!(operator, Operator::Equal | Operator::NotEqual) {
            return Ok(Value::plain(self.equal_values(left, right, operator == Operator::NotEqual)?));
        }
        if [left.sql.physical(), right.sql.physical()].contains(&PhysicalType::Variant) {
            return defect("an ordering of composite values");
        }
        let (left, right) = scalar_pair(left.sql, right.sql)?;
        Ok(Value::plain(Sql::binary(operator, left, right, true)))
    }

    /// The expression behind references to cells: the plan expression of
    /// the cell an input or an application names, with that cell's formula.
    /// It finds a literal or a parameter behind the cells that carry it.
    pub(super) fn resolved(
        &mut self,
        formula: &CellFormula,
        expr: &Expr,
    ) -> Result<(CellFormula, Expr)> {
        let (mut formula, mut expr) = (formula.clone(), expr.clone());
        while let Expr::Input(id) | Expr::Apply { function: id, .. } = &expr {
            let (inner, value) = self.fetch().read(id)?;
            expr = match value.value {
                Plan::Metric(plan) => plan.expression,
                Plan::Literal { expression } => expression,
                _ => break,
            };
            formula = inner;
        }
        Ok((formula, expr))
    }

    /// `instant:to_unit() operator literal` as the range of instants whose
    /// UTC truncation passes it (`truncation_preimage`): exact, the same in
    /// three-valued logic. Returns the receiver instant's expression with
    /// the range over it; `None` where the comparison is not of that form or
    /// no range is exact (`<>`, an unaligned equality, text parsed as a day).
    fn truncation_range(
        &mut self,
        formula: &CellFormula,
        left: &Expr,
        right: &Expr,
        operator: Operator,
        rows: RowsId,
    ) -> Result<Option<((CellFormula, Expr), Sql)>> {
        use crate::semantic_plan::evaluation::{truncation_preimage, TruncationTest as T};
        let flipped = |test: T| match test {
            T::Greater => T::Less,
            T::GreaterEqual => T::LessEqual,
            T::Less => T::Greater,
            T::LessEqual => T::GreaterEqual,
            T::Equal => T::Equal,
        };
        let test = match operator {
            Operator::Equal => T::Equal,
            Operator::Greater => T::Greater,
            Operator::GreaterEqual => T::GreaterEqual,
            Operator::Less => T::Less,
            Operator::LessEqual => T::LessEqual,
            _ => return Ok(None),
        };
        for (truncated, literal, test) in [(left, right, test), (right, left, flipped(test))] {
            let Some((instant_formula, unit, instant)) = self.truncation(formula, truncated)? else {
                continue;
            };
            let Some(literal) = self.instant_literal(formula, literal)? else {
                continue;
            };
            let Some((lower, upper)) = truncation_preimage(unit, test, literal) else {
                return Ok(None);
            };
            let field = self.sql(&instant_formula, &instant, rows)?;
            // An end in the receiver's own type: a day receiver meets a
            // midnight as a date, anything else as a widened instant.
            let bound = |operator, end: chrono::DateTime<chrono::Utc>| -> Result<Sql> {
                use chrono::Timelike;
                let midnight = end.num_seconds_from_midnight() == 0 && end.nanosecond() == 0;
                if field.physical() == PhysicalType::Date && midnight {
                    let day = end.format("%Y-%m-%d").to_string();
                    let literal = scalar::date_literal(&Sql::text(&day), &crate::datum::Datum::String(day.clone()))
                        .ok_or_else(|| crate::CoreError::Internal("a calendar day literal".into()))?;
                    return Ok(Sql::binary(operator, &field, literal, false));
                }
                let stamp = scalar::timestamp_literal(&end.format("%Y-%m-%dT%H:%M:%S%.f+00:00").to_string());
                let (left, right) = scalar_pair(field.clone(), stamp)?;
                Ok(Sql::binary(operator, left, right, false))
            };
            if !matches!(field.physical(), PhysicalType::Date | PhysicalType::Timestamp) {
                return Ok(None);
            }
            let bounds = lower
                .map(|lower| bound(Operator::GreaterEqual, lower))
                .into_iter()
                .chain(upper.map(|upper| bound(Operator::Less, upper)))
                .collect::<Result<Vec<_>>>()?;
            return Ok(Some(((instant_formula, instant), Sql::predicates(true, true, bounds))));
        }
        Ok(None)
    }

    /// The raw instant behind `predicate` when it compares a truncation of
    /// `raw:to_timezone(zone)` with a literal: the range over `raw` that
    /// every row passing the predicate satisfies. Only implied (a NULL or
    /// invalid zone makes the predicate NULL where the range holds), so it is
    /// a conjunct added beside the predicate of a filter, never a value.
    pub(super) fn implied_raw_range(
        &mut self,
        formula: &CellFormula,
        predicate: &Expr,
        rows: RowsId,
    ) -> Result<Option<Sql>> {
        let (formula, predicate) = self.resolved(formula, predicate)?;
        let Expr::Node(node) = &predicate else {
            return Ok(None);
        };
        let ExpressionKind::Compare { left, right, operator } = &node.kind else {
            return Ok(None);
        };
        let Some(((instant_formula, instant), range)) =
            self.truncation_range(&formula, left, right, *operator, rows)?
        else {
            return Ok(None);
        };
        let (raw_formula, zoned) = self.resolved(&instant_formula, &instant)?;
        let Expr::Node(zoned) = &zoned else {
            return Ok(None);
        };
        let ExpressionKind::Call { name, arguments } = &zoned.kind else {
            return Ok(None);
        };
        let ("convert_timezone", [raw, _]) = (name.as_str(), arguments.as_slice()) else {
            return Ok(None);
        };
        let raw = raw.clone();
        // The same bounds, over the raw instant instead of the zoned one.
        let zoned = self.sql(&instant_formula, &instant, rows)?;
        let raw = self.sql(&raw_formula, &raw, rows)?;
        Ok(Some(range.rewrite(&mut |node| (*node == zoned).then(|| raw.clone()))))
    }

    /// `instant:to_unit()` as its unit and receiver instant.
    fn truncation(
        &mut self,
        formula: &CellFormula,
        expr: &Expr,
    ) -> Result<Option<(CellFormula, crate::semantic_plan::dates::Unit, Expr)>> {
        let (formula, expr) = self.resolved(formula, expr)?;
        let Expr::Node(node) = &expr else {
            return Ok(None);
        };
        let ExpressionKind::Call { name, arguments } = &node.kind else {
            return Ok(None);
        };
        // A day read as the instant of its UTC midnight is the same instant.
        if let ("utc_date", [day]) = (name.as_str(), arguments.as_slice()) {
            return self.truncation(&formula, day);
        }
        let unit = match name.strip_prefix("utc_period_") {
            Some(unit) => crate::semantic_plan::dates::Unit::parse(unit).ok(),
            None => (name == "utc_week").then_some(crate::semantic_plan::dates::Unit::Week),
        };
        Ok(match (unit, arguments.as_slice()) {
            (Some(unit), [instant]) => Some((formula, unit, instant.clone())),
            _ => None,
        })
    }

    /// A typed instant or day literal as its UTC instant.
    fn instant_literal(
        &mut self,
        formula: &CellFormula,
        expr: &Expr,
    ) -> Result<Option<chrono::DateTime<chrono::Utc>>> {
        let (_, expr) = self.resolved(formula, expr)?;
        let Expr::Node(node) = &expr else {
            return Ok(None);
        };
        let ExpressionKind::Call { name, arguments } = &node.kind else {
            return Ok(None);
        };
        let ("cast_date" | "to_timestamp", [Expr::Node(text)]) = (name.as_str(), arguments.as_slice()) else {
            return Ok(None);
        };
        let ExpressionKind::Literal { value: crate::datum::Datum::String(text) } = &text.kind else {
            return Ok(None);
        };
        Ok(crate::temporal::utc_instant(text))
    }
}

/// Operands of a comparison in one physical type: an integer meets a fixed
/// point number as a fixed point number, a date meets a timestamp as one.
pub(super) fn scalar_pair(left: Sql, right: Sql) -> Result<(Sql, Sql)> {
    let widen_integer = |value: &Sql| {
        if let Some(Literal::Integer(integer)) = value.constant() {
            if integer.unsigned_abs() <= (1 << 53) {
                return Ok(Sql::decimal(*integer as f64).typed(PhysicalType::Decimal));
            }
        }
        crate::sql::decimal_operand(value, Some(PhysicalType::Int))
    };
    Ok(match (left.physical(), right.physical()) {
        (PhysicalType::Int, PhysicalType::Decimal) if !left.is_untyped_null() => {
            (widen_integer(&left)?, right)
        }
        (PhysicalType::Decimal, PhysicalType::Int) if !right.is_untyped_null() => {
            let right = widen_integer(&right)?;
            (left, right)
        }
        (PhysicalType::Date, PhysicalType::Timestamp) => (
            scalar::widen(&left, PhysicalType::Date, PhysicalType::Timestamp)?,
            right,
        ),
        (PhysicalType::Timestamp, PhysicalType::Date) => {
            let right = scalar::widen(&right, PhysicalType::Date, PhysicalType::Timestamp)?;
            (left, right)
        }
        _ => (left, right),
    })
}

pub(super) fn parameter<E, P, S>(
    name: &str,
    parameter: &str,
    meta: &crate::formula::Metadata<E, P, S>,
    role: ParameterRole,
) -> crate::sql::Parameter {
    crate::sql::Parameter {
        name: name.into(),
        binding: format!(":{name}"),
        value_type: meta.value_type.as_ref().map(ToString::to_string),
        role,
        parameter: parameter.into(),
        description: meta.description.clone(),
        encoding: (role == ParameterRole::Set).then_some(crate::sql::ParameterEncoding::JsonArray),
    }
}

/// Rebuild a fact from projections addressed by logical roles.
fn fact_tuple(
    planner: &mut Planner<'_>,
    dtype: &Type,
    projections: Vec<(Vec<String>, Value)>,
) -> Result<Value> {
    if let [(path, value)] = projections.as_slice() {
        if path.is_empty() {
            return Ok(value.clone());
        }
    }
    let null = Type::builtin(BuiltinKind::Null);
    let roles = dtype.product_layout(&null)?.ok_or_else(|| {
        crate::CoreError::Internal("recovered key projections without common product roles".into())
    })?;
    let shape = planner.shape(crate::formula::ValueShape::Roles(
        roles.iter().map(|role| role.name.clone()).collect(),
    ));
    let mut by_role = std::collections::HashMap::<_, Vec<_>>::new();
    for (path, value) in projections {
        let mut path = path.into_iter();
        let Some(role) = path.next() else {
            return defect("unexpected whole fact among recovered product roles");
        };
        by_role.entry(role).or_default().push((path.collect(), value));
    }
    let mut fields = Vec::with_capacity(roles.len());
    for role in roles.iter() {
        let Some(components) = by_role.remove(&role.name) else {
            return defect("missing recovered product role");
        };
        fields.push(fact_tuple(planner, &role.dtype, components)?);
    }
    Ok(planner.construct_product(shape, fields))
}
