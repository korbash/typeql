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
    Number(u64),
    String(String),
}

impl LiteralKey {
    fn of(value: &crate::datum::Datum) -> Option<Self> {
        use crate::datum::Datum;
        Some(match value {
            Datum::Boolean(value) => Self::Boolean(*value),
            Datum::String(value) => Self::String(value.clone()),
            value => {
                let number = value.as_f64()?;
                Self::Number(if number == 0.0 { 0 } else { number.to_bits() })
            }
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
        scope: &BranchScope,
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
        scope: &BranchScope,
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
            ExpressionKind::Field { plan, name } if *plan == scope.result => {
                let Some(value) = self
                    .plan(*plan)?
                    .schema
                    .into_iter()
                    .find(|column| column.name == *name)
                    .and_then(|column| column.expression)
                else {
                    return Ok(None);
                };
                return self.branch_value(value, scope, memo);
            }
            ExpressionKind::Field { plan, .. }
                if *plan == scope.union || scope.branches.contains(plan) =>
            {
                return Ok(None)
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
            ExpressionKind::InQuery { .. } | ExpressionKind::Coalesce { .. } => {
                if let Some(tested) = self.tested_branch(id, scope.union, &scope.branches)? {
                    return Ok(Some(boolean(self, tested == scope.index)?));
                }
            }
            ExpressionKind::Case { branches, default } => {
                let mut arms = Vec::new();
                for arm in branches {
                    let when = match self.tested_branch(arm.when, scope.union, &scope.branches)? {
                        Some(tested) if tested != scope.index => continue,
                        Some(_) => None,
                        None => match self.branch_value(arm.when, scope, memo)? {
                            Some(when) => Some(when),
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
                            arms.push(crate::formula::Branch {
                                when: boolean(self, true)?,
                                then_value,
                            });
                            break;
                        }
                        Some(when) => arms.push(crate::formula::Branch { when, then_value }),
                    }
                }
                let Some(default) = self.branch_value(*default, scope, memo)? else {
                    return Ok(None);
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
        if !changed {
            return Ok(Some(id));
        }
        Ok(Some(self.graph.expressions.add(Expression {
            meta: expression.meta,
            kind,
        })?))
    }

    fn source_reads(&mut self, source: &Source, scope: &BranchScope) -> Result<bool> {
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

    /// The constant value of `id` when it depends only on literals: a
    /// projection of a tuple built with a literal role, a comparison of
    /// literals and boolean logic over them. A branch whose pushed filter is
    /// constant needs no condition or no rows at all.
    fn constant(&mut self, id: Id, depth: usize) -> Result<Option<crate::datum::Datum>> {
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
            ExpressionKind::Call { name, arguments } => {
                let index = if name.starts_with("tuple_left_") {
                    Some(0)
                } else if name.starts_with("tuple_right_") {
                    Some(1)
                } else if name.starts_with("tuple_element_") {
                    match arguments.get(1) {
                        Some(&index) => match self.constant(index, depth + 1)? {
                            Some(value) => value.as_f64().map(|index| index as usize),
                            None => None,
                        },
                        None => None,
                    }
                } else {
                    None
                };
                let tuple = match (index, arguments.first()) {
                    (Some(index), Some(&tuple)) => match self.expr(tuple)?.kind {
                        ExpressionKind::Call { name, arguments } if name == "tuple" => {
                            arguments.get(index).copied()
                        }
                        _ => None,
                    },
                    _ => None,
                };
                match tuple {
                    // A string or boolean role keeps its literal through the
                    // cast of the projection.
                    Some(role) => match self.constant(role, depth + 1)? {
                        Some(value @ (Datum::String(_) | Datum::Boolean(_) | Datum::Null)) => {
                            Some(value)
                        }
                        _ => None,
                    },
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

    /// SQL of a result population over a disjoint union, evaluated per
    /// branch and concatenated. `filters` are predicates over the result
    /// columns moved into every branch; a branch whose filter is a constant
    /// false or null is dropped. `None` keeps the general plan.
    pub(super) fn branch_local(
        &mut self,
        result: &Relation,
        selected: &[Column],
        filters: &[Id],
    ) -> Result<Option<String>> {
        let Plan::Result {
            result_source: Source::Plan { id: union },
        } = result.plan
        else {
            return Ok(None);
        };
        let Plan::Union { branches } = self.plan(union)?.plan else {
            return Ok(None);
        };
        if !self.disjoint_union(&branches)? {
            return Ok(None);
        }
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
                branches: branches.clone(),
                index,
                input: input.input,
            };
            let mut memo = HashMap::new();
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
                if self.contains(*condition, |node| {
                    matches!(node, ExpressionKind::Window { .. })
                })? {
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
            let mut pushed = Vec::new();
            let mut empty = false;
            // Each conjunct of each filter is decided on its own.
            let mut conjuncts = Vec::new();
            for filter in filters {
                let Some(filter) = self.branch_value(*filter, &scope, &mut memo)? else {
                    return Ok(None);
                };
                let mut pending = vec![filter];
                while let Some(term) = pending.pop() {
                    match self.expr(term)?.kind {
                        ExpressionKind::Boolean {
                            operator: Operator::And,
                            left,
                            right,
                        } => pending.extend([right, left]),
                        // An outer filter of a chain may repeat the inner one.
                        _ => {
                            if !conjuncts
                                .iter()
                                .any(|known| self.key(*known).ok() == self.key(term).ok())
                            {
                                conjuncts.push(term)
                            }
                        }
                    }
                }
            }
            for filter in conjuncts {
                match self.constant(filter, 0)? {
                    Some(crate::datum::Datum::Boolean(true)) => {}
                    Some(crate::datum::Datum::Boolean(false) | crate::datum::Datum::Null) => {
                        empty = true
                    }
                    _ => pushed.push(filter),
                }
            }
            resolved.push((input, values, predicates, pushed, empty));
        }
        // A filter that holds in no branch keeps one branch with no rows: the
        // result keeps its columns and types.
        if resolved.iter().all(|branch| branch.4) {
            resolved.truncate(1);
            let never = self.graph.expressions.add(Expression {
                meta: Default::default(),
                kind: ExpressionKind::Literal {
                    value: false.into(),
                },
            })?;
            if let Some(branch) = resolved.first_mut() {
                branch.3 = vec![never];
                branch.4 = false;
            }
        }
        // Only a fully resolved union registers SQL views.
        let mut parts = Vec::new();
        for (input, values, predicates, pushed, empty) in resolved {
            if empty {
                continue;
            }
            let mut expressions = values.clone();
            expressions.extend(&input.conditions);
            expressions.extend(&predicates);
            expressions.extend(&pushed);
            let wanted = self.required(&expressions, input.input)?;
            let sql = self.compile_plan(input.input, Some(wanted))?;
            let alias = self.alias(input.input, "b");
            let mut renderer = Renderer::at(input.input, alias.clone());
            let mut columns = Vec::new();
            for (column, value) in selected.iter().zip(&values) {
                let value = self.render(*value, &mut renderer)?;
                columns.push(format!("{value} AS {}", quote(&column.name)));
            }
            if columns.is_empty() {
                columns.push("1 AS \"__row\"".into());
            }
            let mut conditions = Vec::new();
            for condition in &input.conditions {
                conditions.push(self.render(*condition, &mut renderer)?);
            }
            // A null identity key identifies no fact («Нарушенный ключ»).
            for identity in predicates {
                conditions.push(format!(
                    "{} IS NOT NULL",
                    self.render(identity, &mut renderer)?
                ));
            }
            for pushed in pushed {
                conditions.push(self.render(pushed, &mut renderer)?);
            }
            let tail = if conditions.is_empty() {
                Vec::new()
            } else {
                vec![format!("WHERE {}", conditions.join(" AND "))]
            };
            parts.push(self.select(columns, sql, &alias, &renderer, tail)?);
        }
        Ok(Some(parts.join("\nUNION ALL\n")))
    }

    /// `R:filter(p)` displayed without aggregates or windows: the filter is
    /// evaluated next to the reads of every branch instead of on the result.
    pub(super) fn pushed_filter(
        &mut self,
        entries: &[Entry],
        source: &Source,
    ) -> Result<Option<String>> {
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
        let Some(sql) = self.branch_local(&result, &selected, &filters)? else {
            return Ok(None);
        };
        let alias = self.alias(*id, "q");
        let mut renderer = Renderer::at(*id, alias.clone());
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

pub(super) struct BranchScope {
    result: Id,
    union: Id,
    branches: Vec<Id>,
    index: usize,
    input: Id,
}
