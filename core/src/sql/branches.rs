//! Branch-local evaluation of a population decoded from a disjoint `one_of`.
//!
//! When every branch of a union holds each fact at most once and no two
//! branches can share a fact, a value chosen by `case` over `x:is(branch)` is
//! known per branch. Each branch then evaluates its own value next to its
//! read, and the population is the concatenation of the branches: no read
//! identity, no join back to the read rows and no repeated branch choice.
use super::*;

/// A literal normalized so that equal SQL values have equal keys: an integer
/// and a float with the same value are one key.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum LiteralKey {
    Boolean(bool),
    Integer(i128),
    Float(u64),
    String(String),
}

impl LiteralKey {
    fn of(value: &crate::datum::Datum) -> Option<Self> {
        use crate::datum::Datum;
        Some(match value {
            Datum::Boolean(value) => Self::Boolean(*value),
            Datum::String(value) => Self::String(value.clone()),
            Datum::Integer(value) => Self::Integer((*value).into()),
            Datum::Unsigned(value) => Self::Integer((*value).into()),
            Datum::Number(value)
                if value.fract() == 0.0
                    && *value >= i64::MIN as f64
                    && *value < (u64::MAX as f64) =>
            {
                Self::Integer(*value as i128)
            }
            Datum::Number(value) => Self::Float(value.to_bits()),
            _ => return None,
        })
    }
}

type Literals = BTreeMap<String, BTreeSet<LiteralKey>>;

/// What a branch of a union reads: its input plan and the filter terms.
struct BranchInput {
    input: Id,
    conditions: Vec<Id>,
}

impl Compiler {
    fn branch_input(&mut self, branch: Id) -> Result<BranchInput> {
        Ok(match self.plan(branch)?.plan {
            Plan::Project { input, conditions } => BranchInput { input, conditions },
            _ => BranchInput {
                input: branch,
                conditions: Vec::new(),
            },
        })
    }

    /// `column = literal`, a disjunction of such terms over one column, or
    /// `column IN (literals)`, where the column is a field of `input`.
    fn literal_disjunction(
        &mut self,
        id: Id,
        input: Id,
    ) -> Result<Option<(String, BTreeSet<LiteralKey>)>> {
        let literal = |c: &Self, id: Id| -> Result<Option<LiteralKey>> {
            Ok(match c.expr(id)?.kind {
                ExpressionKind::Literal { value } => LiteralKey::of(&value),
                _ => None,
            })
        };
        let column = |c: &Self, id: Id| -> Result<Option<String>> {
            Ok(match c.expr(id)?.kind {
                ExpressionKind::Field { plan, name } if plan == input && name != FACT => Some(name),
                _ => None,
            })
        };
        Ok(match self.expr(id)?.kind {
            ExpressionKind::Compare {
                operator: Operator::Equal,
                left,
                right,
            } => {
                let (field, value) = match (column(self, left)?, literal(self, right)?) {
                    (Some(field), Some(value)) => (field, value),
                    _ => match (column(self, right)?, literal(self, left)?) {
                        (Some(field), Some(value)) => (field, value),
                        _ => return Ok(None),
                    },
                };
                Some((field, BTreeSet::from([value])))
            }
            ExpressionKind::In { value, candidates } => {
                let Some(field) = column(self, value)? else {
                    return Ok(None);
                };
                let mut values = BTreeSet::new();
                for candidate in candidates {
                    let Some(value) = literal(self, candidate)? else {
                        return Ok(None);
                    };
                    values.insert(value);
                }
                Some((field, values))
            }
            ExpressionKind::Boolean {
                operator: Operator::Or,
                left,
                right,
            } => {
                let (Some((a, mut left)), Some((b, right))) = (
                    self.literal_disjunction(left, input)?,
                    self.literal_disjunction(right, input)?,
                ) else {
                    return Ok(None);
                };
                if a != b {
                    return Ok(None);
                }
                left.extend(right);
                Some((a, left))
            }
            ExpressionKind::Coalesce { arguments } => match arguments.as_slice() {
                [value, otherwise]
                    if matches!(
                        self.expr(*otherwise)?.kind,
                        ExpressionKind::Literal {
                            value: crate::datum::Datum::Boolean(false)
                        }
                    ) =>
                {
                    self.literal_disjunction(*value, input)?
                }
                _ => None,
            },
            _ => None,
        })
    }

    /// Columns that every row of a filtered branch has equal to one of a
    /// finite set of literals. A null column satisfies no equality.
    fn branch_literals(&mut self, branch: &BranchInput) -> Result<Literals> {
        let mut pending = branch.conditions.clone();
        let mut literals = Literals::new();
        while let Some(condition) = pending.pop() {
            if let ExpressionKind::Boolean {
                operator: Operator::And,
                left,
                right,
            } = self.expr(condition)?.kind
            {
                pending.extend([left, right]);
                continue;
            }
            if let Some((column, values)) = self.literal_disjunction(condition, branch.input)? {
                let entry = literals.entry(column).or_insert_with(|| values.clone());
                *entry = entry.intersection(&values).cloned().collect();
            }
        }
        Ok(literals)
    }

    /// Two filters over one input that restrict one column to disjoint
    /// literal sets cannot select the same row.
    pub(super) fn disjoint_filters(&mut self, left: Id, right: Id) -> Result<bool> {
        let (left, right) = (self.branch_input(left)?, self.branch_input(right)?);
        if left.input != right.input {
            return Ok(false);
        }
        let (left, right) = (self.branch_literals(&left)?, self.branch_literals(&right)?);
        Ok(left.iter().any(|(column, values)| {
            right
                .get(column)
                .is_some_and(|other| values.is_disjoint(other))
        }))
    }

    /// The union branch exactly tested by `x:is(P)`, as in `branch_membership`.
    fn tested_branch(&mut self, when: Id, union: Id, branches: &[Id]) -> Result<Option<usize>> {
        let when = match self.expr(when)?.kind {
            ExpressionKind::Coalesce { arguments } => match arguments.as_slice() {
                [value, otherwise]
                    if matches!(
                        self.expr(*otherwise)?.kind,
                        ExpressionKind::Literal {
                            value: crate::datum::Datum::Boolean(false)
                        }
                    ) =>
                {
                    *value
                }
                _ => return Ok(None),
            },
            _ => when,
        };
        let ExpressionKind::InQuery {
            value,
            candidate,
            candidate_source,
        } = self.expr(when)?.kind
        else {
            return Ok(None);
        };
        if !matches!(self.expr(value)?.kind, ExpressionKind::Field { plan, name } if plan == union && name == FACT)
        {
            return Ok(None);
        }
        let ExpressionKind::Field {
            plan: population,
            name,
        } = self.expr(candidate)?.kind
        else {
            return Ok(None);
        };
        if name != FACT {
            return Ok(None);
        }
        let filter = match candidate_source.as_ref() {
            Source::Plan { id } if *id == population => None,
            Source::Filter {
                input,
                dimension_filter,
                ..
            } if **input == Source::relation(population) => Some(*dimension_filter),
            _ => return Ok(None),
        };
        for (index, branch) in branches.iter().enumerate() {
            if let Plan::Project { input, conditions } = self.plan(*branch)?.plan {
                if input == population && conditions == filter.into_iter().collect::<Vec<_>>() {
                    return Ok(Some(index));
                }
            }
        }
        Ok(None)
    }

    /// Rewrite `id` for the rows of one branch: membership tests of the
    /// union become literals, a `case` keeps its selected arm and properties
    /// of the union fact become columns of the branch input. `None` when the
    /// value still depends on the union population.
    fn branch_value(
        &mut self,
        id: Id,
        scope: &BranchScope<'_>,
        memo: &mut HashMap<Id, Option<Id>>,
    ) -> Result<Option<Id>> {
        if let Some(value) = memo.get(&id) {
            return Ok(*value);
        }
        let value = self.branch_value_uncached(id, scope, memo)?;
        memo.insert(id, value);
        Ok(value)
    }

    fn branch_value_uncached(
        &mut self,
        id: Id,
        scope: &BranchScope<'_>,
        memo: &mut HashMap<Id, Option<Id>>,
    ) -> Result<Option<Id>> {
        let expression = self.expr(id)?;
        let boolean = |c: &mut Self, value: bool| {
            c.graph.expressions.add(Expression {
                meta: Default::default(),
                kind: ExpressionKind::Literal {
                    value: value.into(),
                },
            })
        };
        match &expression.kind {
            ExpressionKind::Field { plan, .. } if *plan == scope.input => return Ok(Some(id)),
            ExpressionKind::Field { plan, name } if *plan == scope.result => {
                let result = self.shared_plan(*plan)?;
                let is_fact = name == FACT;
                let name = if name == FACT {
                    result.identity.as_deref().unwrap_or(name)
                } else {
                    name
                };
                let Some(value) = result
                    .schema
                    .iter()
                    .find(|column| column.name == name)
                    .and_then(|column| column.expression)
                else {
                    return Ok(None);
                };
                let Some(carrier) = self.branch_value(value, scope, memo)? else {
                    return Ok(None);
                };
                if is_fact {
                    if let Some(domain @ FactDomain::Nominal(_)) = &result.fact_domain {
                        // Moving a lookup or filter to a stored key changes
                        // its carrier, while its nominal identity stays the
                        // same fact of the recovered dimension.
                        let key = self.tag_fact(carrier, domain.clone())?;
                        return Ok(Some(self.graph.expressions.add(Expression {
                            meta: Default::default(),
                            kind: ExpressionKind::KeyedValue { carrier, key },
                        })?));
                    }
                }
                return Ok(Some(carrier));
            }
            ExpressionKind::Field { plan, .. }
                if *plan == scope.union || scope.branches.contains(plan) =>
            {
                return Ok(None);
            }
            ExpressionKind::Aggregate { .. }
            | ExpressionKind::Window { .. }
            | ExpressionKind::Top { .. }
            | ExpressionKind::TopKey { .. }
            | ExpressionKind::Group { .. } => return Ok(None),
            ExpressionKind::Property { parent, name } => {
                if matches!(self.expr(*parent)?.kind, ExpressionKind::Field { plan, name } if plan == scope.union && name == FACT)
                {
                    let target = expression.meta.target_plan;
                    if target != Some(scope.input)
                        || !self
                            .plan(scope.input)?
                            .schema
                            .iter()
                            .any(|column| column.name == *name)
                    {
                        return Ok(None);
                    }
                    return Ok(Some(self.graph.expressions.add(Expression {
                        meta: Default::default(),
                        kind: ExpressionKind::Field {
                            plan: scope.input,
                            name: name.clone(),
                        },
                    })?));
                }
            }
            ExpressionKind::InQuery {
                value,
                candidate,
                candidate_source,
            } if self.key(*value)? == self.key(*candidate)?
                && matches!(self.expr(*value)?.kind, ExpressionKind::Field { plan, name } if plan == scope.result && name == FACT) =>
            {
                let mut predicates = Vec::new();
                let mut source = candidate_source.as_ref();
                while let Source::Filter {
                    input,
                    dimension_filter,
                    ..
                } = source
                {
                    let Some(predicate) = self.branch_value(*dimension_filter, scope, memo)? else {
                        return Ok(None);
                    };
                    predicates.push(predicate);
                    source = input;
                }
                if *source == Source::relation(scope.result) {
                    let mut result = boolean(self, true)?;
                    for predicate in predicates.into_iter().rev() {
                        result = self.graph.expressions.add(Expression {
                            meta: Default::default(),
                            kind: ExpressionKind::Boolean {
                                operator: Operator::And,
                                left: result,
                                right: predicate,
                            },
                        })?;
                    }
                    return Ok(Some(result));
                }
            }
            ExpressionKind::InQuery { .. } | ExpressionKind::Coalesce { .. } => {
                if let Some(tested) = self.tested_branch(id, scope.union, scope.branches)? {
                    return Ok(Some(boolean(self, tested == scope.index)?));
                }
            }
            ExpressionKind::Case { branches, default } => {
                let mut arms = Vec::new();
                let mut selected_fallback = None;
                for arm in branches {
                    let when = match self.tested_branch(arm.when, scope.union, scope.branches)? {
                        Some(tested) if tested != scope.index => continue,
                        Some(_) => None,
                        None => match self.branch_value(arm.when, scope, memo)? {
                            Some(when) => match self.constant(when, 0)? {
                                Some(crate::datum::Datum::Boolean(true)) => None,
                                Some(
                                    crate::datum::Datum::Boolean(false) | crate::datum::Datum::Null,
                                ) => continue,
                                _ => Some(when),
                            },
                            None => return Ok(None),
                        },
                    };
                    let Some(then_value) = self.branch_value(arm.then_value, scope, memo)? else {
                        return Ok(None);
                    };
                    match when {
                        None if arms.is_empty() => {
                            return self.variant_arm(then_value, expression.meta.value_kind);
                        }
                        // Earlier arms may still hold for these rows.
                        None => {
                            selected_fallback = Some(then_value);
                            break;
                        }
                        Some(when) => arms.push(crate::formula::Branch { when, then_value }),
                    }
                }
                let default = match selected_fallback {
                    Some(value) => value,
                    None => {
                        let Some(value) = self.branch_value(*default, scope, memo)? else {
                            return Ok(None);
                        };
                        value
                    }
                };
                if arms.is_empty() {
                    return self.variant_arm(default, expression.meta.value_kind);
                }
                return Ok(Some(self.graph.expressions.add(Expression {
                    meta: expression.meta.clone(),
                    kind: ExpressionKind::Case {
                        branches: arms,
                        default,
                    },
                })?));
            }
            _ => {}
        }
        // Lookup target expressions belong to their own source. In
        // particular, a target aggregate does not aggregate the current row.
        let local = match &expression.kind {
            ExpressionKind::MetricRelation {
                parent,
                value_source,
                ..
            } => Some((*parent, value_source.as_ref())),
            ExpressionKind::InQuery {
                value,
                candidate_source,
                ..
            } => Some((*value, candidate_source.as_ref())),
            _ => None,
        };
        if let Some((input, source)) = local {
            if self.source_reads(source, scope)? {
                return Ok(None);
            }
            let Some(value) = self.branch_value(input, scope, memo)? else {
                return Ok(None);
            };
            if value == input {
                return Ok(Some(id));
            }
            let mut kind = expression.kind;
            match &mut kind {
                ExpressionKind::MetricRelation { parent, .. }
                | ExpressionKind::InQuery { value: parent, .. } => *parent = value,
                _ => unreachable!(),
            }
            return Ok(Some(self.graph.expressions.add(Expression {
                meta: expression.meta,
                kind,
            })?));
        }
        // Generic node: rewrite the children of this scope. Nested sources
        // (lookups, candidates) keep their own scope and must not read the
        // union population.
        let mut sources = Vec::new();
        expression
            .kind
            .visit_refs(&mut |_| Ok(()), &mut |_| Ok(()), &mut |source: &Box<
                Source,
            >| {
                sources.push(source.as_ref().clone());
                Ok(())
            })?;
        for source in &sources {
            if self.source_reads(source, scope)? {
                return Ok(None);
            }
        }
        let mut failed = false;
        let mut changed = false;
        let kind = expression.kind.clone().try_map_refs(
            &mut |child| {
                if failed || child == 0 {
                    return Ok(child);
                }
                match self.branch_value(child, scope, memo)? {
                    Some(value) => {
                        changed |= value != child;
                        Ok(value)
                    }
                    None => {
                        failed = true;
                        Ok(child)
                    }
                }
            },
            &mut Ok,
            &mut Ok,
        )?;
        if failed {
            return Ok(None);
        }
        if let ExpressionKind::Call { name, arguments } = &kind {
            if let Some(value) = self.tuple_slot(name, arguments)? {
                return Ok(Some(value));
            }
        }
        if !changed {
            return Ok(Some(id));
        }
        Ok(Some(self.graph.expressions.add(Expression {
            meta: expression.meta,
            kind,
        })?))
    }

    fn source_reads(&mut self, source: &Source, scope: &BranchScope<'_>) -> Result<bool> {
        Ok(match source {
            Source::Plan { id } => {
                *id == scope.union || *id == scope.result || scope.branches.contains(id)
            }
            Source::Unit => false,
            Source::Group { input, .. } | Source::Filter { input, .. } => {
                self.source_reads(input, scope)?
            }
        })
    }

    /// A case of mixed carriers renders each arm as VARIANT; keep that for
    /// the selected arm so all branches share one column type.
    fn variant_arm(&mut self, value: Id, kind: Option<StorageKind>) -> Result<Option<Id>> {
        if kind != Some(StorageKind::Any) {
            return Ok(Some(value));
        }
        Ok(Some(self.graph.expressions.add(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Call {
                name: "to_variant".into(),
                arguments: vec![value],
            },
        })?))
    }

    /// A tuple constructed in the same row exposes its component directly.
    /// Materializing it as VARIANT and extracting it again loses numeric
    /// precision and is unnecessary for both the carrier and the fact key.
    pub(super) fn tuple_slot(&mut self, name: &str, arguments: &[Id]) -> Result<Option<Id>> {
        let index = if name.starts_with("tuple_left_") {
            0
        } else if name.starts_with("tuple_right_") {
            1
        } else if name.starts_with("tuple_element_") {
            let Some(&index) = arguments.get(1) else {
                return Ok(None);
            };
            let ExpressionKind::Literal { value } = self.expr(index)?.kind else {
                return Ok(None);
            };
            match value {
                crate::datum::Datum::Integer(index) => match usize::try_from(index) {
                    Ok(index) => index,
                    Err(_) => return Ok(None),
                },
                crate::datum::Datum::Unsigned(index) => match usize::try_from(index) {
                    Ok(index) => index,
                    Err(_) => return Ok(None),
                },
                _ => return Ok(None),
            }
        } else {
            return Ok(None);
        };
        let Some(&tuple) = arguments.first() else {
            return Ok(None);
        };
        let mut tuple = self.expr(tuple)?;
        if let ExpressionKind::Call { name, arguments } = &tuple.kind {
            if name == "to_variant" {
                if let [inner] = arguments.as_slice() {
                    tuple = self.expr(*inner)?;
                }
            }
        }
        Ok(match tuple.kind {
            ExpressionKind::Call { name, arguments } if name == "tuple" => {
                arguments.get(index).copied()
            }
            ExpressionKind::Field { plan, name: column }
                if !name.contains("_keyed_")
                    && PhysicalType::from_projection(name.rsplit('_').next().unwrap_or(""))
                        .is_some_and(|kind| kind != PhysicalType::Variant) =>
            {
                self.tuple_column_slot(plan, &column, index)?
            }
            _ => None,
        })
    }

    fn tuple_column_slot(&mut self, plan: Id, column: &str, index: usize) -> Result<Option<Id>> {
        let key = (plan, column.to_owned(), index);
        if let Some(&field) = self.tuple_fields.get(&key) {
            return Ok(Some(field));
        }
        let relation = self.shared_plan(plan)?;
        if !matches!(relation.plan, Plan::Project { .. } | Plan::Result { .. }) {
            return Ok(None);
        }
        let column = if column == FACT {
            let Some(identity) = relation.identity.as_deref() else {
                return Ok(None);
            };
            identity
        } else {
            column
        };
        let Some(value) = relation
            .schema
            .iter()
            .find(|field| field.name == column)
            .and_then(|field| field.expression)
        else {
            return Ok(None);
        };
        let ExpressionKind::Call { name, arguments } = self.expr(value)?.kind else {
            return Ok(None);
        };
        if name != "tuple" {
            return Ok(None);
        }
        let Some(&component) = arguments.get(index) else {
            return Ok(None);
        };
        let physical = self.physical(component)?;
        let Some(physical) = physical.filter(|physical| *physical != PhysicalType::Variant) else {
            return Ok(None);
        };
        let leaf = format!("__typeql_tuple_{column}_{index}");
        let nullable = self.may_be_null(component)?;
        drop(relation);
        let relation = self
            .plans
            .get_mut(&plan)
            .ok_or("missing tuple projection")?;
        let relation = std::sync::Arc::make_mut(relation);
        if !relation.schema.iter().any(|field| field.name == leaf) {
            relation.schema.push(Column {
                name: leaf.clone(),
                physical_type: Some(physical),
                nullable,
                expression: Some(component),
                ..Default::default()
            });
        }
        let field = self.graph.expressions.add(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Field { plan, name: leaf },
        })?;
        self.tuple_fields.insert(key, field);
        Ok(Some(field))
    }

    /// The constant value of `id` when it depends only on literals: a
    /// projection of a tuple built with a literal role, a comparison of
    /// literals and boolean logic over them. A branch whose pushed filter is
    /// constant needs no condition or no rows at all.
    pub(super) fn constant(&mut self, id: Id, depth: usize) -> Result<Option<crate::datum::Datum>> {
        use crate::datum::Datum;
        if depth > crate::semantic_plan::depth::MAX_FORMULA_DEPTH {
            return Ok(None);
        }
        let boolean = |value: Option<Datum>| match value {
            Some(Datum::Boolean(value)) => Some(Some(value)),
            Some(Datum::Null) => Some(None),
            _ => None,
        };
        Ok(match self.expr(id)?.kind {
            ExpressionKind::Literal { value } => Some(value),
            ExpressionKind::Null {} => Some(Datum::Null),
            ExpressionKind::Call { name, arguments }
                if matches!(name.as_str(), "typeof" | "is_array") =>
            {
                let [argument] = arguments.as_slice() else {
                    return Ok(None);
                };
                let Some((tag, value)) = self.known_variant_tag(*argument)? else {
                    return Ok(None);
                };
                if self.may_be_null(value)? {
                    None
                } else if name == "typeof" {
                    Some(tag.into())
                } else {
                    Some(Datum::Boolean(tag == "ARRAY"))
                }
            }
            ExpressionKind::Call { name, arguments } => {
                match self.tuple_slot(&name, &arguments)? {
                    Some(role) => self.constant(role, depth + 1)?,
                    None => None,
                }
            }
            ExpressionKind::Compare {
                operator: operator @ (Operator::Equal | Operator::NotEqual),
                left,
                right,
            } => {
                let (Some(left), Some(right)) = (
                    self.constant(left, depth + 1)?,
                    self.constant(right, depth + 1)?,
                ) else {
                    return Ok(None);
                };
                if left.is_null() || right.is_null() {
                    return Ok(Some(Datum::Null));
                }
                let (Some(left), Some(right)) = (LiteralKey::of(&left), LiteralKey::of(&right))
                else {
                    return Ok(None);
                };
                Some(Datum::Boolean(
                    (left == right) == (operator == Operator::Equal),
                ))
            }
            ExpressionKind::Coalesce { arguments } => {
                let mut result = None;
                for argument in arguments {
                    match self.constant(argument, depth + 1)? {
                        Some(Datum::Null) => continue,
                        value => {
                            result = value;
                            break;
                        }
                    }
                }
                result
            }
            ExpressionKind::Boolean {
                operator: operator @ (Operator::And | Operator::Or),
                left,
                right,
            } => {
                let left = boolean(self.constant(left, depth + 1)?);
                let right = boolean(self.constant(right, depth + 1)?);
                let and = operator == Operator::And;
                match (left, right) {
                    // `false AND x` and `true OR x` do not depend on `x`.
                    (Some(Some(value)), _) | (_, Some(Some(value))) if value != and => {
                        Some(Datum::Boolean(value))
                    }
                    (Some(left), Some(right)) => Some(match (left, right) {
                        (Some(_), Some(_)) => Datum::Boolean(and),
                        _ => Datum::Null,
                    }),
                    _ => None,
                }
            }
            _ => None,
        })
    }

    /// Materialize row-only cases and tuple projections before a common
    /// aggregate or window. Their consumers still run over the full input.
    pub(super) fn branch_row_stage(
        &mut self,
        plan: Id,
        expressions: &[Id],
        wanted: &BTreeSet<String>,
        alias: &str,
        filters: &[Id],
    ) -> Result<Option<(Query, Renderer)>> {
        if wanted.contains(FACT) || !matches!(self.plan(plan)?.plan, Plan::Result { .. }) {
            return Ok(None);
        }
        let mut pending = expressions.to_vec();
        let mut seen = HashSet::new();
        let mut values = Vec::new();
        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            let stage = self.expression_properties(id)? & Self::STAGE != 0;
            if stage {
                // An arm of a case cannot be materialized on its own.
                if !matches!(self.expr(id)?.kind, ExpressionKind::Case { .. }) {
                    pending.extend(self.children(id)?);
                }
                continue;
            }
            let mut nodes = Vec::new();
            self.walk(id, &mut nodes)?;
            let mut useful = nodes.iter().any(|id| {
                self.graph
                    .expressions
                    .get(*id)
                    .is_some_and(|expr| match &expr.kind {
                        ExpressionKind::Case { .. } => expr.meta.ordered_case,
                        ExpressionKind::Call { name, .. } => name.starts_with("tuple_"),
                        _ => false,
                    })
            });
            if !useful {
                for node in nodes {
                    if self.lookup_from_projection(node)? {
                        useful = true;
                        break;
                    }
                }
            }
            if useful && !self.required(&[id], plan)?.is_empty() {
                values.push(id);
                if let Some(key) = self.fact_key(id)? {
                    values.push(key);
                }
            }
        }
        if values.is_empty() && filters.is_empty() {
            return Ok(None);
        }
        let result = self.plan(plan)?;
        let mut selected = result
            .schema
            .iter()
            .filter(|column| wanted.contains(&column.name))
            .cloned()
            .collect::<Vec<_>>();
        let base_columns = selected.len();
        let mut renderer = Renderer::at(plan, alias.to_owned());
        let mut sequence = 0;
        for expression in self.unique(values)? {
            let name = loop {
                sequence += 1;
                let candidate = format!("__typeql_row_{sequence}");
                if !result.schema.iter().any(|column| column.name == candidate) {
                    break candidate;
                }
            };
            renderer
                .overrides
                .insert(self.key(expression)?, Sql::column(alias, &name));
            selected.push(Column {
                name,
                expression: Some(expression),
                ..Default::default()
            });
        }
        let sql = match self.branch_local(&result, &selected, filters, true)? {
            Some(sql) => sql,
            None if !filters.is_empty() && selected.len() > base_columns => {
                let Some(sql) =
                    self.branch_local(&result, &selected[..base_columns], filters, true)?
                else {
                    return Ok(None);
                };
                renderer.overrides.clear();
                sql
            }
            None => return Ok(None),
        };
        for filter in filters {
            renderer
                .input_filters
                .extend(self.filter_terms(*filter)?.into_iter().map(|(key, _)| key));
        }
        Ok(Some((sql, renderer)))
    }

    /// SQL of a result population over a disjoint union, evaluated per
    /// branch and concatenated. `filters` are predicates over the result
    /// columns moved into every branch; a branch whose filter is a constant
    /// false or null is dropped. `None` keeps the general plan.
    pub(super) fn branch_local(
        &mut self,
        result: &Relation,
        selected: &[Column],
        filters: &[Id],
        allow_single: bool,
    ) -> Result<Option<Query>> {
        let Plan::Result {
            result_source: Source::Plan { id: union },
        } = result.plan
        else {
            return Ok(None);
        };
        let branches = match self.plan(union)?.plan {
            Plan::Union { branches } if self.disjoint_union(&branches)? => branches,
            Plan::Project { .. } | Plan::Table { .. } if allow_single => vec![union],
            _ => return Ok(None),
        };
        let identity = result
            .identity
            .as_ref()
            .and_then(|name| result.schema.iter().find(|column| column.name == *name))
            .and_then(|column| column.expression);
        let mut resolved = Vec::new();
        for (index, branch) in branches.iter().enumerate() {
            let input = self.branch_input(*branch)?;
            if self.plan(input.input)?.fact_domain.is_none() {
                return Ok(None);
            }
            let scope = BranchScope {
                result: result.id,
                union,
                branches: &branches,
                index,
                input: input.input,
            };
            let mut memo = HashMap::new();
            let mut pushed = Vec::new();
            let mut incomplete = false;
            let mut empty = false;
            let mut seen = HashSet::new();
            'filters: for filter in filters {
                for (key, term) in self.filter_terms(*filter)? {
                    if !seen.insert(key) {
                        continue;
                    }
                    let Some(term) = self.branch_value(term, &scope, &mut memo)? else {
                        incomplete = true;
                        continue;
                    };
                    match self.constant(term, 0)? {
                        Some(crate::datum::Datum::Boolean(true)) => {}
                        Some(crate::datum::Datum::Boolean(false) | crate::datum::Datum::Null) => {
                            empty = true;
                            break 'filters;
                        }
                        _ => pushed.push(term),
                    }
                }
            }
            if empty {
                continue;
            }
            if incomplete {
                return Ok(None);
            }
            let mut values = Vec::new();
            for column in selected {
                let value = column.expression.ok_or("result field has no expression")?;
                let Some(value) = self.branch_value(value, &scope, &mut memo)? else {
                    return Ok(None);
                };
                values.push(value);
            }
            let mut predicates = Vec::new();
            for condition in &input.conditions {
                if self.expression_properties(*condition)? & Self::WINDOW != 0 {
                    return Ok(None);
                }
            }
            if let Some(identity) = identity {
                let Some(identity) = self.branch_value(identity, &scope, &mut memo)? else {
                    return Ok(None);
                };
                if self.fact_key(identity)?.is_none() && self.may_be_null(identity)? {
                    predicates.push(identity);
                }
            }
            // Only current-row fields can move to the physical read. A
            // populated outer scope may still supply fields to the old plan.
            for value in values.iter().chain(&predicates).chain(&pushed) {
                if self.contains(*value, |node| {
                    matches!(node, ExpressionKind::Field { plan, .. } if *plan != input.input)
                })? {
                    return Ok(None);
                }
            }
            resolved.push((input, values, predicates, pushed));
        }
        if resolved.is_empty() {
            // The regular filter keeps the output layout, including the
            // fields of a grouped aggregate over an empty input.
            return Ok(None);
        }
        // Only a fully resolved union registers SQL views.
        let mut common_types: Vec<Option<PhysicalType>> = vec![None; selected.len()];
        let mut mixed = vec![false; selected.len()];
        for (_, values, _, _) in &resolved {
            for (index, value) in values.iter().enumerate() {
                if let Some(actual) = self.physical(*value)? {
                    let common = &mut common_types[index];
                    if let Some(previous) = *common {
                        mixed[index] |= previous != actual;
                        *common = Some(previous.common(actual));
                    } else {
                        *common = Some(actual);
                    }
                }
            }
        }
        let mut parts = Vec::new();
        for (input, values, predicates, pushed) in resolved {
            let mut expressions = values.clone();
            expressions.extend(&input.conditions);
            expressions.extend(&predicates);
            expressions.extend(&pushed);
            let wanted = self.required(&expressions, input.input)?;
            let mut sql = self.compile_plan(input.input, Some(wanted))?;
            let alias = self.alias(input.input, "b");
            let mut renderer = Renderer::at(input.input, alias.clone());
            let mut columns = Vec::new();
            for (index, (column, value)) in selected.iter().zip(&values).enumerate() {
                let mut sql = self.render(*value, &mut renderer)?;
                if let (true, Some(target)) = (mixed[index], common_types[index]) {
                    let source = self.physical(*value)?;
                    sql = match source {
                        Some(source) => convert(&sql, source, target, CastPolicy::Exact)?,
                        None => sql!("CAST(", sql, " AS ", target.name(), ")"),
                    };
                }
                columns.push(sql.aliased(&column.name));
            }
            if columns.is_empty() {
                columns.push(Sql::from("1").aliased("__row"));
            }
            let mut conditions = input.conditions;
            // A null identity key identifies no fact («Нарушенный ключ»).
            for identity in predicates {
                conditions.push(self.graph.expressions.add(Expression {
                    meta: crate::formula::Metadata {
                        negated: true,
                        ..Default::default()
                    },
                    kind: ExpressionKind::NullCheck { value: identity },
                })?);
            }
            conditions.extend(pushed);
            if !renderer.joins.is_empty() {
                if let Some(filtered) =
                    self.filter_time_read(input.input, &sql, &alias, &conditions)?
                {
                    sql = filtered;
                    conditions.clear();
                }
            }
            let tail = if conditions.is_empty() {
                Vec::new()
            } else {
                vec![Clause::Where(
                    self.render_predicates(&conditions, &mut renderer)?,
                )]
            };
            parts.push(self.select(columns, sql, &alias, &renderer, tail)?);
        }
        Ok(Some(Query::union(parts, true)))
    }

    fn filter_time_read(
        &mut self,
        input: Id,
        read: &Query,
        alias: &str,
        predicates: &[Id],
    ) -> Result<Option<Query>> {
        let Plan::Table { table } = self.plan(input)?.plan else {
            return Ok(None);
        };
        let mut has_range = false;
        for &predicate in predicates {
            if self.expression_properties(predicate)?
                & (Self::STAGE | Self::FALLIBLE | Self::ARITHMETIC)
                != 0
                || self.contains(predicate, |node| {
                    matches!(node, ExpressionKind::Field { plan, .. } if *plan != input)
                        || matches!(
                            node,
                            ExpressionKind::Property { .. }
                                | ExpressionKind::InQuery { .. }
                                | ExpressionKind::MetricRelation { .. }
                        )
                })?
            {
                return Ok(None);
            }
            if let ExpressionKind::Compare {
                operator:
                    Operator::Less | Operator::LessEqual | Operator::Greater | Operator::GreaterEqual,
                left,
                right,
            } = self.expr(predicate)?.kind
            {
                for operand in [left, right] {
                    let operand = match self.expr(operand)?.kind {
                        ExpressionKind::Call { name, arguments }
                            if name == "normalize_time_carrier" && arguments.len() == 1 =>
                        {
                            arguments[0]
                        }
                        _ => operand,
                    };
                    has_range |= matches!(self.expr(operand)?.kind, ExpressionKind::Field { plan, .. } if plan == input)
                        && self.physical(operand)? == Some(PhysicalType::Timestamp);
                }
            }
        }
        if !has_range {
            return Ok(None);
        }
        let mut renderer = Renderer::at(input, alias.to_owned());
        let predicates = self.render_predicates(predicates, &mut renderer)?;
        if !renderer.joins.is_empty() {
            return Ok(None);
        }
        Ok(read.filter_table_read(table, alias, predicates))
    }

    /// `R:filter(p)` displayed without aggregates or windows: the filter is
    /// evaluated next to the reads of every branch instead of on the result.
    pub(super) fn pushed_filter(
        &mut self,
        entries: &[Entry],
        source: &Source,
    ) -> Result<Option<Query>> {
        // A chain of filters moves conjunct by conjunct.
        let mut filters = Vec::new();
        let mut input = source;
        while let Source::Filter {
            input: inner,
            dimension_filter,
            ..
        } = input
        {
            filters.push(*dimension_filter);
            input = inner;
        }
        if filters.is_empty() {
            return Ok(None);
        }
        filters.reverse();
        let Source::Plan { id } = input else {
            return Ok(None);
        };
        let blocked = |node: &ExpressionKind| {
            matches!(
                node,
                ExpressionKind::Aggregate { .. }
                    | ExpressionKind::Window { .. }
                    | ExpressionKind::Top { .. }
                    | ExpressionKind::TopKey { .. }
                    | ExpressionKind::Group { .. }
            )
        };
        for value in entries
            .iter()
            .map(|entry| entry.expression)
            .chain(filters.iter().copied())
        {
            if self.contains(value, blocked)? {
                return Ok(None);
            }
        }
        let result = self.plan(*id)?;
        if !matches!(result.plan, Plan::Result { .. }) {
            return Ok(None);
        }
        let expressions = entries
            .iter()
            .map(|entry| entry.expression)
            .collect::<Vec<_>>();
        let wanted = self.required(&expressions, *id)?;
        let selected = result
            .schema
            .iter()
            .filter(|column| wanted.contains(&column.name))
            .cloned()
            .collect::<Vec<_>>();
        let alias = self.alias(*id, "q");
        let (sql, mut renderer) = if let Some(stage) =
            self.branch_row_stage(*id, &expressions, &wanted, &alias, &filters)?
        {
            stage
        } else {
            let Some(sql) = self.branch_local(&result, &selected, &filters, false)? else {
                return Ok(None);
            };
            (sql, Renderer::at(*id, alias.clone()))
        };
        let columns = self.aggregate_columns(entries, &mut renderer)?;
        Ok(Some(self.select(
            columns,
            sql,
            &alias,
            &renderer,
            Vec::new(),
        )?))
    }
}

struct BranchScope<'a> {
    result: Id,
    union: Id,
    branches: &'a [Id],
    index: usize,
    input: Id,
}
