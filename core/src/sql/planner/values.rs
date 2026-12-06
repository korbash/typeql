//! Expressions as typed scalar nodes on rows: the translation of a cell,
//! and of each kind of expression node. A node's physical type and
//! nullability come from its children.
use super::scope::{Binding, RowsId, StageKey, TranslationKey, TranslationRows};
use super::value::{Shape, Value};
use super::{defect, guard, unsupported, Planner, Result};
use crate::formula::{ExpressionKind, Operator};
use crate::semantic_plan::values::{Completed, Value as Plan};
use crate::semantic_plan::Expr;
use crate::sql::relation::{Call, Expression, Literal, NativeOp, Unary, ValueOp};
use crate::sql::{scalar, scalar::PhysicalType, ParameterRole, Sql};
use crate::storage::{CellFormula, CellId};

pub(super) type Node = crate::formula::Expression<
    Expr,
    crate::semantic_plan::values::Source,
    crate::semantic_plan::values::Source,
>;

/// Which context a scalar can observe. Operations that consult narrowing
/// (for example membership, a case or a lookup on another fact) keep the
/// entire context. Pointwise expressions over a single physical binding
/// inherit just that input when their type already has a scalar carrier.
#[derive(Clone, PartialEq, Eq)]
pub(super) enum CellRows {
    Constant,
    Read(String),
    Context,
}

impl CellRows {
    fn with(self, other: Self) -> Self {
        match (self, other) {
            (Self::Constant, value) | (value, Self::Constant) => value,
            (Self::Read(left), Self::Read(right)) if left == right => Self::Read(left),
            _ => Self::Context,
        }
    }
}

impl Planner<'_> {
    /// The value of a metric cell on `rows`.
    pub(super) fn metric(
        &mut self,
        formula: &CellFormula,
        value: &Completed,
        rows: RowsId,
    ) -> Result<Value> {
        match &value.value {
            Plan::Metric(plan) => self.expr(formula, &plan.expression, rows),
            Plan::Literal { expression } => self.expr(formula, expression, rows),
            Plan::Set { .. } => self.fact(formula, value, rows),
            Plan::Error(cause) => Err(crate::CoreError::from(cause.clone()).into()),
            _ => defect("value of a non-metric cell"),
        }
    }

    /// The translation of a cell on `rows`: once per cell and rows.
    pub(super) fn cell(&mut self, id: &CellId, rows: RowsId) -> Result<Value> {
        crate::interrupt::planning_charge(1)?;
        let bound = TranslationKey { cell: *id, context: TranslationRows::Bound(rows) };
        let constant = TranslationKey { cell: *id, context: TranslationRows::Constant };
        if let Some(known) = self.values.get(&bound).or_else(|| self.values.get(&constant)) {
            return Ok(known.clone());
        }
        let context = match self.cell_rows.get(id) {
            Some(access) => self.translation_rows(access, rows),
            None => TranslationRows::Bound(rows),
        };
        if let Some(known) = self.values.get(&TranslationKey { cell: *id, context }) {
            return Ok(known.clone());
        }
        let (formula, value) = self.fetch().read(id)?;
        let access = self.cell_access(id, &value)?;
        let context = self.translation_rows(&access, rows);
        let key = TranslationKey { cell: *id, context };
        crate::interrupt::count_work(crate::interrupt::WorkKind::SqlTranslations);
        let rows = match context {
            TranslationRows::Bound(_) => rows,
            TranslationRows::Input(_) | TranslationRows::Constant => self.without_part(rows),
        };
        let value = self.translate_cell(id, &formula, &value, rows)?;
        self.values.insert(key, value.clone());
        Ok(value)
    }

    fn translation_rows(&self, access: &CellRows, rows: RowsId) -> TranslationRows {
        let current = self.rows(rows);
        match access {
            CellRows::Constant => TranslationRows::Constant,
            CellRows::Read(key) if current.alias().is_some()
                && matches!(current.binding(key), Some(Binding::Read { .. })) =>
            {
                TranslationRows::Input(current.origin.expect("interned rows"))
            }
            _ => TranslationRows::Bound(rows),
        }
    }

    fn cell_access(&mut self, cell: &CellId, value: &Completed) -> Result<CellRows> {
        if let Some(known) = self.cell_rows.get(cell) {
            return Ok(known.clone());
        }
        let access = self.value_access(value)?;
        self.cell_rows.insert(*cell, access.clone());
        Ok(access)
    }

    fn value_access(&mut self, value: &Completed) -> Result<CellRows> {
        use crate::semantic_plan::values::StaticType;
        let expression = match &value.value {
            Plan::Metric(plan)
                if !matches!(plan.source, crate::semantic_plan::values::Source::Group { .. }) =>
            {
                &plan.expression
            }
            Plan::Literal { expression } => expression,
            _ => return Ok(CellRows::Context),
        };
        let access = self.expression_access(expression)?;
        if matches!(access, CellRows::Read(_)) {
            let StaticType::Metric(dtype) = &value.r#type else {
                return Ok(CellRows::Context);
            };
            if !PhysicalType::logical(&dtype.result).is_ok_and(|kind| kind != PhysicalType::Variant) {
                return Ok(CellRows::Context);
            }
        }
        Ok(access)
    }

    fn expression_access(&mut self, expression: &Expr) -> Result<CellRows> {
        match expression {
            Expr::Input(id) => {
                if let Some(known) = self.cell_rows.get(id) {
                    return Ok(known.clone());
                }
                let (_, value) = self.fetch().read(id)?;
                self.cell_access(id, &value)
            }
            Expr::Node(node) => {
                use ExpressionKind::*;
                match &node.kind {
                    Literal { .. } | Null {} | Unit {} => Ok(CellRows::Constant),
                    Field { plan: plan @ crate::semantic_plan::values::Source::Read { .. }, name }
                        if name != crate::model::FACT_IDENTITY =>
                    {
                        Ok(CellRows::Read(plan.population_key()?))
                    }
                    Binary { left, right, .. } | Compare { left, right, .. }
                    | Boolean { left, right, .. } => {
                        let left = self.expression_access(left)?;
                        if left == CellRows::Context {
                            return Ok(left);
                        }
                        Ok(left.with(self.expression_access(right)?))
                    }
                    Unary { operand, .. } | NullCheck { value: operand } => {
                        self.expression_access(operand)
                    }
                    Call { arguments, .. } | Coalesce { arguments } => {
                        let mut access = CellRows::Constant;
                        for argument in arguments {
                            access = access.with(self.expression_access(argument)?);
                            if access == CellRows::Context {
                                break;
                            }
                        }
                        Ok(access)
                    }
                    _ => Ok(CellRows::Context),
                }
            }
            _ => Ok(CellRows::Context),
        }
    }

    fn translate_cell(
        &mut self,
        id: &CellId,
        formula: &CellFormula,
        value: &Completed,
        rows: RowsId,
    ) -> Result<Value> {
        // A metric of groups read outside the stage of its groups is read
        // from that stage, on the current fact.
        if let Plan::Metric(plan) = &value.value {
            if let crate::semantic_plan::values::Source::Group { .. } = &plan.source {
                let population = self.population_key(&plan.source, formula)?;
                let key = StageKey::Group {
                    population,
                    level: self.aggregate_depth(id)?,
                };
                let own_stage = self.rows(rows).stage.is_some_and(|stage| {
                    self.stage_indices.get(&key) == Some(&stage)
                });
                if !own_stage {
                    if let Some(stored) = self.stored_metric(id, rows)? {
                        return Ok(stored);
                    }
                    return self.aggregate(id, None, rows);
                }
            }
        }
        let result = self.metric(formula, value, rows)?;
        self.narrowed(id, result, rows)
    }

    /// A value laid out for several physical kinds whose type has one (its
    /// static type, or on the facts of a part the type the narrowing engine
    /// gives the cell under the part's assumption) is read as that kind; a
    /// fact of several bases narrowed to one base is its payload.
    fn narrowed(&mut self, id: &CellId, value: Value, rows: RowsId) -> Result<Value> {
        if value.sql.physical() != PhysicalType::Variant || matches!(value.shape, Shape::Tuple(..))
        {
            return Ok(value);
        }
        let null =
            crate::semantic_plan::Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
        let declared = match self.fetch().read(id)?.1.r#type {
            crate::semantic_plan::values::StaticType::Metric(metric) => Some(metric.result),
            _ => None,
        };
        let choice = match &declared {
            Some(dtype) => matches!(
                dtype.without_null(&null)?.set_node(),
                Some(crate::sets::Node::Union { .. })
            ),
            None => true,
        };
        let dtype = match self.rows(rows).part.clone() {
            Some(part) if choice => self.assuming(&[*id], &part)?.pop().flatten(),
            _ => declared,
        };
        let Some(dtype) = dtype else {
            return Ok(value);
        };
        let dtype = dtype.without_null(&null)?;
        if let Some(base) = super::stored::nominal_domain(&dtype)? {
            if !value.tagged() {
                return Ok(value);
            }
            let (_, Some(carrier)) = self.reference_kind(&dtype)? else {
                return Ok(value);
            };
            if carrier == PhysicalType::Variant {
                return Ok(value);
            }
            let payload = self.payload(&value, &base, carrier);
            return Ok(Value::fact(payload, Some(base), None));
        }
        if value.tagged() {
            return Ok(value);
        }
        let target = PhysicalType::logical(&dtype)?;
        if target == PhysicalType::Variant {
            return Ok(value);
        }
        let refined = scalar::refine(&value.sql, PhysicalType::Variant, target, None)?;
        Ok(Value {
            sql: refined,
            shape: value.shape,
        })
    }

    pub(super) fn expr(
        &mut self,
        formula: &CellFormula,
        expr: &Expr,
        rows: RowsId,
    ) -> Result<Value> {
        match expr {
            Expr::Input(id) => self.cell(id, rows),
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
    pub(super) fn fact(
        &mut self,
        formula: &CellFormula,
        value: &Completed,
        rows: RowsId,
    ) -> Result<Value> {
        let Some(source) = crate::semantic_plan::values::population_of(value.value.clone()) else {
            return defect("fact of a non-set");
        };
        let key = self.population_key(&source, formula)?;
        if self.rows(rows).binding(&key).is_none() {
            // A set read on facts of a population that holds its facts (a
            // filter of it, `f:defined()`): the fact where it belongs to the
            // set, null elsewhere.
            let resolved =
                crate::semantic_plan::values::resolve_source(&source, formula, self.fetch())?;
            let mut predicates = Vec::new();
            if let Some(binding) = self.holder(&resolved, formula, &mut predicates, rows)? {
                let held = self.bind(rows, &key, binding);
                let fact = self.fact_of(&key, held)?;
                return self.where_holds(formula, &predicates, fact, held);
            }
        }
        self.fact_of(&key, rows)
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

    /// The current fact of the population `key` bound to the rows: the value
    /// of its identifying property, or the value of a fact of an image.
    pub(super) fn fact_of(&mut self, key: &str, rows: RowsId) -> Result<Value> {
        let current = self.rows(rows).clone();
        match current.binding(key).cloned() {
            Some(super::scope::Binding::Product { fact }) => Ok(fact),
            Some(super::scope::Binding::Value { physical, group }) => {
                let sql = match physical {
                    // A composite value is laid out in columns; its logical
                    // column reads them back.
                    PhysicalType::Variant => current.logical("value"),
                    physical => current.at("value", physical, false),
                };
                Ok(match group {
                    // The value keeps the shape of the key it was grouped by.
                    Some(group) => super::value::reshaped(&group, sql),
                    None => Value::fact(sql, current.domain.clone(), None),
                })
            }
            Some(super::scope::Binding::Recovered { fields, .. }) => {
                // A fact that is the value of its key: the tuple of its fields.
                if !current.fact_value.is_empty() {
                    let mut projections = Vec::new();
                    for (path, field) in current.fact_value.clone() {
                        let Some(decoded) = fields.get(&field) else {
                            return defect("key projection without a recovered field");
                        };
                        projections.push((path, self.cell(decoded, rows)?.sql));
                    }
                    return Ok(Value::fact(
                        fact_tuple(projections)?,
                        current.domain.clone(),
                        Some(rows),
                    ));
                }
                let Some(identity) = current.identity.clone() else {
                    return defect("fact without an identity");
                };
                let Some(decoded) = fields.get(&identity) else {
                    return defect("identity without a recovered field");
                };
                let identity = self.cell(decoded, rows)?;
                // Facts of several bases (a recovered union) are their
                // identities, each carrying its base.
                if current.domain.is_none() && identity.tagged() {
                    return Ok(identity);
                }
                Ok(Value::fact(
                    identity.sql,
                    current.domain.clone(),
                    Some(rows),
                ))
            }
            // require_public_fact excludes execution-local read identities;
            // recovery supplies a logical identity before facts are read.
            Some(super::scope::Binding::Read { .. }) => defect("the fact of a read row"),
            None => unsupported("a fact from a set unavailable in this view"),
        }
    }

    fn node_value(&mut self, formula: &CellFormula, node: &Node, rows: RowsId) -> Result<Value> {
        Ok(match &node.kind {
            ExpressionKind::Field { plan, name } => return self.field(formula, plan, name, rows),
            ExpressionKind::Null {} => Value::null(),
            ExpressionKind::Unit {} => Value::plain(Sql::value(
                ValueOp::Product(crate::sql::relation::Shape::Unit),
                [],
            )),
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
                let nonzero = matches!(
                    right,
                    Expr::Node(node) if matches!(&node.kind, ExpressionKind::Literal { value } if value.as_f64().is_some_and(|v| v != 0.0))
                );
                let divisor = self.sql(formula, right, rows)?;
                let dividend = self.sql(formula, left, rows)?;
                let dividend = match dividend.physical() {
                    PhysicalType::Decimal => scalar::decimal_dividend(&dividend),
                    source => crate::sql::decimal_operand(&dividend, Some(source))?,
                };
                Value::plain(Sql::binary(
                    Operator::Divide,
                    dividend,
                    if nonzero {
                        divisor
                    } else {
                        Sql::call(Call::NullIf, [divisor, Sql::int(0)])
                    },
                    true,
                ))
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
                if let Some(field) = &node.meta.product_field {
                    // A role of a product value: the component of a tuple
                    // built here, otherwise the field of its layout.
                    let [product] = arguments.as_slice() else {
                        return defect("product field of several values");
                    };
                    let product = self.expr(formula, product, rows)?;
                    let carrier = node.meta.physical_type.unwrap_or(PhysicalType::Variant);
                    if let Some(component) = product
                        .components()
                        .and_then(|parts| parts.get(field.position))
                    {
                        // A tuple built here: its component. A tuple read back
                        // from a column: the field in the role's carrier, with
                        // the shape the component had.
                        return Ok(component.clone());
                    }
                    let sql = Sql::value(
                        ValueOp::Field {
                            position: field.position,
                            carrier,
                        },
                        [product.sql.clone()],
                    );
                    // A composite role of a tuple whose facts carry their
                    // bases carries them too.
                    match carrier == PhysicalType::Variant && product.tagged() {
                        true => Value {
                            sql,
                            shape: Shape::Tagged,
                        },
                        false => Value::plain(sql),
                    }
                } else if name == crate::sql::SHAPE_MATCHES {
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
                        if !matches!(operand.shape, Shape::Plain) {
                            return Ok(Value::plain(self.of_base(&operand, base)));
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
                    Value {
                        sql: Sql::value(
                            ValueOp::Product(shape),
                            values.iter().map(|value| value.sql.clone()),
                        ),
                        shape: Shape::Tuple(shape, values),
                    }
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
                Value::plain(super::value::missing(&operand, node.meta.negated))
            }
            ExpressionKind::Coalesce { arguments } => {
                let mut values = Vec::new();
                for argument in arguments {
                    values.push(self.sql(formula, argument, rows)?);
                }
                Value::plain(Sql::value(ValueOp::Coalesce, values))
            }
            ExpressionKind::Case { branches, default } => {
                return self.case(formula, branches, default, rows)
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
            ExpressionKind::InQuery {
                value: probe,
                candidate,
                candidate_source,
            } => Value::plain(self.in_query(formula, probe, candidate, candidate_source, rows)?),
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
            ExpressionKind::Aggregate { name, metric, .. } => {
                Value::plain(self.aggregated(formula, node, *name, metric, rows)?)
            }
            ExpressionKind::Top { .. } => self.top(formula, node, rows)?,
            ExpressionKind::Window { .. } => self.windowed(formula, node, rows)?,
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
    ) -> Result<Value> {
        let (branches, default) = match self.rows(rows).part.clone() {
            Some(part) => self.part_branches(formula, branches, default, &part, rows)?,
            None => (branches.iter().collect(), default),
        };
        let mut outer: Option<std::sync::Arc<crate::sql::relation::Guard>> = None;
        let mut arms = Vec::new();
        for branch in branches {
            let when = self.sql(formula, &branch.when, rows)?;
            let when = match &outer {
                Some(guard) => guard::guard_sql(&when, &guard.condition()),
                None => when,
            };
            arms.push((when.clone(), self.expr(formula, &branch.then_value, rows)?));
            outer = Some(guard::branch(outer.as_ref(), &when, false));
        }
        let mut otherwise = self.expr(formula, default, rows)?;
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
                && matches!(yes.shape, Shape::Plain)
                && matches!(otherwise.shape, Shape::Plain)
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
        Ok(self.choice(arms, otherwise))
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
        if operator == Operator::Equal {
            for (day, target) in [(left, right), (right, left)] {
                if let Some(range) = self.utc_day_range(formula, day, target, rows)? {
                    return Ok(Value::plain(range));
                }
            }
        }
        let left = self.expr(formula, left, rows)?;
        let right = self.expr(formula, right, rows)?;
        let equality = matches!(operator, Operator::Equal | Operator::NotEqual);
        let negated = operator == Operator::NotEqual;
        // Facts of different bases, and composite values, compare by their
        // layouts (the identity carries the base).
        let composite = [left.sql.physical(), right.sql.physical()]
            .contains(&PhysicalType::Variant)
            || super::value::bases_differ(&left, &right);
        if composite {
            if !equality {
                return defect("an ordering of composite values");
            }
            let (left, right) = self.meet(&left, &right);
            return Ok(Value::plain(Sql::value(
                ValueOp::Equal(negated),
                [left, right],
            )));
        }
        let (left, right) = scalar_pair(left.sql, right.sql)?;
        Ok(Value::plain(match equality {
            true => {
                let typed = |value: Sql| {
                    let physical = value.physical();
                    let nullable = value.nullable();
                    match value.is_untyped_null() {
                        true => value,
                        false => value.typed_nullable(physical, nullable),
                    }
                };
                Sql::value(ValueOp::Equal(negated), [typed(left), typed(right)])
            }
            false => Sql::binary(operator, left, right, true),
        }))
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

    /// `instant:to_day() = day` as a range of instants on that UTC day.
    fn utc_day_range(
        &mut self,
        formula: &CellFormula,
        day: &Expr,
        target: &Expr,
        rows: RowsId,
    ) -> Result<Option<Sql>> {
        let (day_formula, day) = self.resolved(formula, day)?;
        let (_, target) = self.resolved(formula, target)?;
        let (Expr::Node(day), Expr::Node(target)) = (&day, &target) else {
            return Ok(None);
        };
        let (
            ExpressionKind::Call { name, arguments },
            ExpressionKind::Call {
                name: cast,
                arguments: date,
            },
        ) = (&day.kind, &target.kind)
        else {
            return Ok(None);
        };
        let ([instant], [date], "utc_period_day", "cast_date") = (
            arguments.as_slice(),
            date.as_slice(),
            name.as_str(),
            cast.as_str(),
        ) else {
            return Ok(None);
        };
        let Expr::Node(date) = date else {
            return Ok(None);
        };
        let ExpressionKind::Literal {
            value: crate::datum::Datum::String(date),
        } = &date.kind
        else {
            return Ok(None);
        };
        let start = scalar::timestamp_literal(&format!("{date}T00:00:00+00:00"));
        let field = self.sql(&day_formula, instant, rows)?;
        let end = Sql::call(
            Call::DateAdd,
            [Sql::text("day"), Sql::int(1), start.clone()],
        );
        Ok(Some(Sql::predicates(
            true,
            true,
            [
                Sql::binary(Operator::GreaterEqual, &field, start, false),
                Sql::binary(Operator::Less, field, end, false),
            ],
        )))
    }
}

/// Operands of a comparison in one physical type: an integer meets a fixed
/// point number as a fixed point number, a date meets a timestamp as one.
fn scalar_pair(left: Sql, right: Sql) -> Result<(Sql, Sql)> {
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

/// The tuple whose components at `path`s (`left`/`right` steps) are the
/// values; a value at the empty path is the whole fact.
fn fact_tuple(projections: Vec<(Vec<String>, Sql)>) -> Result<Sql> {
    if let [(path, value)] = projections.as_slice() {
        if path.is_empty() {
            return Ok(value.clone());
        }
    }
    let (mut left, mut right) = (Vec::new(), Vec::new());
    for (mut path, value) in projections {
        if path.is_empty() {
            return defect("key projections of different depths");
        }
        match path.remove(0).as_str() {
            "left" => left.push((path, value)),
            "right" => right.push((path, value)),
            _ => return defect("key projection of another shape"),
        }
    }
    if left.is_empty() || right.is_empty() {
        return defect("key projections without both sides");
    }
    Ok(Sql::product([fact_tuple(left)?, fact_tuple(right)?]))
}

