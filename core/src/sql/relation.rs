//! Query nodes and the Snowflake printer. CTEs refer to named relation nodes.
use super::{indent, qualified, quote, PhysicalType, Result};

use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    fmt,
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};

/// A scalar SQL expression retains its column references until the dialect
/// printer runs. Concatenation combines fixed syntax with child expressions
/// without moving those children out of their evaluation scope.
#[derive(Clone, Debug)]
pub(super) struct Sql(pub(super) Arc<Expression>, u64);

impl PartialEq for Sql {
    fn eq(&self, other: &Self) -> bool {
        self.1 == other.1 && (Arc::ptr_eq(&self.0, &other.0) || self.0 == other.0)
    }
}

impl Eq for Sql {}

impl Hash for Sql {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.1.hash(state);
    }
}

impl Ord for Sql {
    fn cmp(&self, other: &Self) -> Ordering {
        self.1.cmp(&other.1).then_with(|| {
            if Arc::ptr_eq(&self.0, &other.0) {
                Ordering::Equal
            } else {
                self.0.cmp(&other.0)
            }
        })
    }
}

impl PartialOrd for Sql {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Expression {
    Syntax(String),
    Column(ColumnRef),
    Alias { name: String, value: Sql },
    AllColumns(String),
    GroupAggregate(Sql),
    Shared(usize, Sql),
    Sequence(Vec<Sql>),
    Value(ValueOp, Vec<Sql>),
}

/// Operations whose result layout depends on that of their operands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum ValueOp {
    Null,
    Scalar(PhysicalType),
    MovablePredicate,
    WindowResult,
    Product,
    Field {
        position: usize,
        carrier: Option<PhysicalType>,
    },
    Variant,
    Case,
    Coalesce,
    IsNull(bool),
    Equal(bool),
    ComponentEqual,
    In,
    IsUnit,
    IsProduct,
    TypeName,
    Display(u8),
    Decode {
        mask: u16,
        unit: bool,
    },
    KeyList,
    DistinctCount,
    Count,
    Lag,
    Order {
        nulls_last: bool,
    },
    Cast {
        source: PhysicalType,
        target: PhysicalType,
        policy: super::CastPolicy,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct ColumnRef {
    pub(super) relation: String,
    pub(super) name: String,
}

impl Sql {
    fn new(expression: Expression) -> Self {
        let mut hash = DefaultHasher::new();
        expression.hash(&mut hash);
        Self(Arc::new(expression), hash.finish())
    }

    pub(super) fn value(operation: ValueOp, operands: impl IntoIterator<Item = Self>) -> Self {
        Self::new(Expression::Value(operation, operands.into_iter().collect()))
    }

    pub(super) fn null() -> Self {
        Self::value(ValueOp::Null, [])
    }

    pub(super) fn product(values: impl IntoIterator<Item = Self>) -> Self {
        Self::value(ValueOp::Product, values)
    }

    pub(super) fn case(branches: impl IntoIterator<Item = (Self, Self)>, fallback: Self) -> Self {
        Self::value(
            ValueOp::Case,
            branches
                .into_iter()
                .flat_map(|(when, then)| [when, then])
                .chain([fallback]),
        )
    }

    pub(super) fn is_null(self, negated: bool) -> Self {
        Self::value(ValueOp::IsNull(negated), [self])
    }

    pub(super) fn type_name(self) -> Self {
        Self::value(ValueOp::TypeName, [self])
    }

    pub(super) fn typed(self, carrier: PhysicalType) -> Self {
        Sql::value(ValueOp::Scalar(carrier), [self])
    }

    pub(super) fn column(relation: &str, name: &str) -> Self {
        Self::new(Expression::Column(ColumnRef {
            relation: relation.into(),
            name: name.into(),
        }))
    }

    pub(super) fn aliased(self, name: &str) -> Self {
        Self::new(Expression::Alias {
            name: name.into(),
            value: self,
        })
    }

    pub(super) fn shared(self, key: usize) -> Self {
        Self::new(Expression::Shared(key, self))
    }

    pub(super) fn visit_shared(
        &self,
        seen: &mut HashSet<*const Expression>,
        visit: &mut impl FnMut(usize, &Sql),
    ) {
        if !seen.insert(Arc::as_ptr(&self.0)) {
            if let Expression::Shared(key, value) = self.0.as_ref() {
                visit(*key, value);
            }
            return;
        }
        match self.0.as_ref() {
            Expression::Alias { value, .. } | Expression::GroupAggregate(value) => {
                value.visit_shared(seen, visit);
            }
            Expression::Shared(key, value) => {
                value.visit_shared(seen, visit);
                visit(*key, value);
            }
            Expression::Sequence(values) | Expression::Value(_, values) => {
                for value in values {
                    value.visit_shared(seen, visit);
                }
            }
            _ => {}
        }
    }

    pub(super) fn replace_shared(&self, replace: &impl Fn(usize) -> Option<Sql>) -> Self {
        match self.0.as_ref() {
            Expression::Shared(key, value) => {
                replace(*key).unwrap_or_else(|| value.replace_shared(replace).shared(*key))
            }
            Expression::Alias { name, value } => value.replace_shared(replace).aliased(name),
            Expression::GroupAggregate(value) => value.replace_shared(replace).group_aggregate(),
            Expression::Sequence(values) => {
                Self::concat(values.iter().map(|value| value.replace_shared(replace)))
            }
            Expression::Value(op, values) => Self::value(
                *op,
                values.iter().map(|value| value.replace_shared(replace)),
            ),
            _ => self.clone(),
        }
    }

    pub(super) fn all_columns(relation: &str) -> Self {
        Self::new(Expression::AllColumns(relation.into()))
    }

    pub(super) fn group_aggregate(self) -> Self {
        Self::new(Expression::GroupAggregate(self))
    }

    fn output_name(&self) -> Option<&str> {
        match self.0.as_ref() {
            Expression::Alias { name, .. } => Some(name),
            Expression::Column(column) => Some(&column.name),
            _ => None,
        }
    }

    fn contains_group_aggregate(&self) -> bool {
        match self.0.as_ref() {
            Expression::GroupAggregate(_) => true,
            Expression::Alias { value, .. } | Expression::Shared(_, value) => {
                value.contains_group_aggregate()
            }
            Expression::Sequence(values) | Expression::Value(_, values) => {
                values.iter().any(Self::contains_group_aggregate)
            }
            _ => false,
        }
    }

    fn contains_window(&self) -> bool {
        match self.0.as_ref() {
            Expression::Value(ValueOp::WindowResult, _) => true,
            Expression::Alias { value, .. }
            | Expression::GroupAggregate(value)
            | Expression::Shared(_, value) => value.contains_window(),
            Expression::Sequence(values) | Expression::Value(_, values) => {
                values.iter().any(Self::contains_window)
            }
            _ => false,
        }
    }

    pub(super) fn concat(parts: impl IntoIterator<Item = Self>) -> Self {
        let mut parts = parts.into_iter().collect::<Vec<_>>();
        if parts.len() == 1 {
            parts.pop().unwrap()
        } else {
            Self::new(Expression::Sequence(parts))
        }
    }

    pub(super) fn push(&mut self, suffix: Self) {
        *self = Self::concat([self.clone(), suffix]);
    }

    pub(super) fn as_column(&self) -> Option<&ColumnRef> {
        match self.0.as_ref() {
            Expression::Column(column) => Some(column),
            Expression::Value(ValueOp::Scalar(_), operands) => operands[0].as_column(),
            _ => None,
        }
    }

    pub(super) fn visit_columns(&self, visit: &mut impl FnMut(&ColumnRef)) {
        match self.0.as_ref() {
            Expression::Syntax(_) | Expression::AllColumns(_) => {}
            Expression::Column(column) => visit(column),
            Expression::Alias { value, .. }
            | Expression::GroupAggregate(value)
            | Expression::Shared(_, value) => value.visit_columns(visit),
            Expression::Sequence(parts) | Expression::Value(_, parts) => {
                for part in parts {
                    part.visit_columns(visit);
                }
            }
        }
    }

    pub(super) fn map_columns(&mut self, map: &impl Fn(&ColumnRef) -> Option<Self>) {
        match self.0.as_ref() {
            Expression::Syntax(_) | Expression::AllColumns(_) => {}
            Expression::Alias { name, value } => {
                let mut value = value.clone();
                value.map_columns(map);
                *self = value.aliased(name);
            }
            Expression::Shared(key, value) => {
                let mut value = value.clone();
                value.map_columns(map);
                *self = value.shared(*key);
            }
            Expression::GroupAggregate(value) => {
                let mut value = value.clone();
                value.map_columns(map);
                *self = value.group_aggregate();
            }
            Expression::Column(column) => {
                if let Some(value) = map(column) {
                    *self = value;
                }
            }
            Expression::Value(op, parts) => {
                let mut parts = parts.clone();
                for part in &mut parts {
                    part.map_columns(map);
                }
                *self = Self::value(*op, parts);
            }
            Expression::Sequence(parts) => {
                let mut parts = parts.clone();
                for part in &mut parts {
                    part.map_columns(map);
                }
                *self = Self::concat(parts);
            }
        }
    }
}

impl std::convert::From<String> for Sql {
    fn from(value: String) -> Self {
        Self::new(Expression::Syntax(value))
    }
}

impl std::convert::From<&str> for Sql {
    fn from(value: &str) -> Self {
        value.to_owned().into()
    }
}

impl std::convert::From<&String> for Sql {
    fn from(value: &String) -> Self {
        value.as_str().into()
    }
}

impl std::convert::From<&Sql> for Sql {
    fn from(value: &Sql) -> Self {
        value.clone()
    }
}

impl fmt::Display for Sql {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0.as_ref() {
            Expression::Syntax(value) => out.write_str(value),
            Expression::Alias { name, value } => write!(out, "{value} AS {}", quote(name)),
            Expression::AllColumns(relation) => write!(out, "{}.*", quote(relation)),
            Expression::GroupAggregate(value) | Expression::Shared(_, value) => value.fmt(out),
            Expression::Value(operation, parts) => print_value(*operation, parts, out),
            Expression::Column(column) => {
                write!(out, "{}.{}", quote(&column.relation), quote(&column.name))
            }
            Expression::Sequence(parts) => {
                for part in parts {
                    part.fmt(out)?;
                }
                Ok(())
            }
        }
    }
}

fn print_value(operation: ValueOp, parts: &[Sql], out: &mut fmt::Formatter<'_>) -> fmt::Result {
    match operation {
        ValueOp::Null => out.write_str("NULL"),
        ValueOp::Scalar(_) | ValueOp::MovablePredicate | ValueOp::WindowResult => {
            fmt::Display::fmt(&parts[0], out)
        }
        // Relational normalization eliminates logical value operations.
        _ => Err(fmt::Error),
    }
}

pub(super) trait SqlPart {
    fn fragment(&self) -> Sql;
}

impl<T: SqlPart + ?Sized> SqlPart for &T {
    fn fragment(&self) -> Sql {
        (*self).fragment()
    }
}

impl SqlPart for Sql {
    fn fragment(&self) -> Sql {
        self.clone()
    }
}

impl SqlPart for str {
    fn fragment(&self) -> Sql {
        self.into()
    }
}

impl SqlPart for String {
    fn fragment(&self) -> Sql {
        self.into()
    }
}

impl SqlPart for usize {
    fn fragment(&self) -> Sql {
        self.to_string().into()
    }
}

macro_rules! sql {
    ($($part:expr),+ $(,)?) => {
        Sql::concat([$($crate::sql::relation::SqlPart::fragment(&$part)),+])
    };
}

#[path = "flat.rs"]
mod flat;

pub(super) trait JoinSql {
    fn join(&self, separator: &str) -> Sql;
}

impl JoinSql for [Sql] {
    fn join(&self, separator: &str) -> Sql {
        Sql::concat(self.iter().cloned().enumerate().flat_map(|(index, part)| {
            (index != 0)
                .then(|| separator.into())
                .into_iter()
                .chain([part])
        }))
    }
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct Guard {
    pub(super) outer: Option<Arc<Guard>>,
    pub(super) test: GuardTest,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum GuardTest {
    Branch { when: Sql, selected: bool },
    Conjunction(Vec<Sql>),
    Condition(Sql),
}

impl SqlPart for Guard {
    fn fragment(&self) -> Sql {
        let test = match &self.test {
            GuardTest::Branch { when, selected } => {
                let negation = if *selected { "" } else { "NOT " };
                sql!(negation, "COALESCE(", when, ", FALSE)")
            }
            GuardTest::Conjunction(parts) => parts.join(" AND "),
            GuardTest::Condition(condition) => condition.clone(),
        };
        if let Some(outer) = &self.outer {
            sql!(
                "CASE WHEN ",
                outer.as_ref(),
                " THEN ",
                test,
                " ELSE FALSE END"
            )
        } else {
            test
        }
    }
}

impl fmt::Display for Guard {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.fragment().fmt(out)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Query(Arc<Node>);

#[derive(Debug, PartialEq, Eq, Hash)]
enum Node {
    Select(Select),
    Union { inputs: Vec<Query>, all: bool },
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum RelationRef {
    Cte(String),
    Table(String),
    Flatten(Sql),
}

impl fmt::Display for RelationRef {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cte(name) => out.write_str(&quote(name)),
            Self::Table(name) => out.write_str(&qualified(name)),
            Self::Flatten(input) => write!(out, "TABLE(FLATTEN(INPUT => PARSE_JSON({input})))"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct From {
    pub(super) relation: RelationRef,
    pub(super) alias: Option<String>,
}

impl From {
    pub(super) fn aliased(relation: RelationRef, alias: &str) -> Self {
        Self {
            relation,
            alias: Some(alias.into()),
        }
    }

    pub(super) fn plain(relation: RelationRef) -> Self {
        Self {
            relation,
            alias: None,
        }
    }
}

impl fmt::Display for From {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.relation.fmt(out)?;
        if let Some(alias) = &self.alias {
            write!(out, " AS {}", quote(alias))?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct JoinOperand {
    pub(super) value: Sql,
    pub(super) guard: Option<Arc<Guard>>,
}

impl SqlPart for JoinOperand {
    fn fragment(&self) -> Sql {
        match &self.guard {
            Some(guard) => Sql::case([(guard.fragment(), self.value.clone())], Sql::null()),
            None => self.value.clone(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct JoinKey {
    pub(super) probe: Sql,
    pub(super) column: String,
    pub(super) null_safe: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum JoinClause {
    Cross(From),
    Equal {
        target: From,
        keys: Vec<JoinKey>,
    },
    Temporal {
        target: From,
        probe: Sql,
        fallback: crate::formula::AsofFallback,
    },
}

impl JoinClause {
    pub(super) fn alias(&self) -> Option<&str> {
        match self {
            Self::Cross(target) | Self::Equal { target, .. } | Self::Temporal { target, .. } => {
                target.alias.as_deref()
            }
        }
    }

    fn target(&self) -> &From {
        match self {
            Self::Cross(target) | Self::Equal { target, .. } | Self::Temporal { target, .. } => {
                target
            }
        }
    }

    fn visit_columns(&self, visit: &mut impl FnMut(&ColumnRef)) {
        match self {
            Self::Cross(_) => {}
            Self::Equal { target, keys } => {
                for key in keys {
                    key.probe.visit_columns(visit);
                    if let Some(alias) = &target.alias {
                        visit(&ColumnRef {
                            relation: alias.clone(),
                            name: key.column.clone(),
                        });
                    }
                }
            }
            Self::Temporal { probe, .. } => probe.visit_columns(visit),
        }
    }

    fn expressions_mut(&mut self, visit: &mut impl FnMut(&mut Sql)) {
        match self {
            Self::Cross(_) => {}
            Self::Equal { keys, .. } => {
                for key in keys {
                    visit(&mut key.probe);
                }
            }
            Self::Temporal { probe, .. } => visit(probe),
        }
    }

    pub(super) fn equality_keys(&mut self) -> &mut [JoinKey] {
        match self {
            Self::Equal { keys, .. } => keys,
            _ => &mut [],
        }
    }

    pub(super) fn equal(relation: RelationRef, alias: &str, probe: Sql, column: &str) -> Self {
        Self::keys(
            relation,
            alias,
            vec![JoinKey {
                probe,
                column: column.into(),
                null_safe: false,
            }],
        )
    }

    pub(super) fn keys(relation: RelationRef, alias: &str, keys: Vec<JoinKey>) -> Self {
        Self::Equal {
            target: From::aliased(relation, alias),
            keys,
        }
    }
}

impl fmt::Display for JoinClause {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cross(target) => write!(out, "CROSS JOIN {target}"),
            Self::Equal { target, keys } => {
                let alias = target
                    .alias
                    .as_ref()
                    .expect("equality join has a named target");
                write!(out, "LEFT JOIN {target} ON ")?;
                for (position, key) in keys.iter().enumerate() {
                    if position != 0 {
                        out.write_str(" AND ")?;
                    }
                    let operator = if key.null_safe {
                        "IS NOT DISTINCT FROM"
                    } else {
                        "="
                    };
                    write!(
                        out,
                        "{} {operator} {}.{}",
                        key.probe,
                        quote(alias),
                        quote(&key.column)
                    )?;
                }
                Ok(())
            }
            Self::Temporal { .. } => Err(fmt::Error),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Clause {
    Where(Vec<Sql>),
    Group(Vec<Sql>),
    Having(Vec<Sql>),
    Qualify(Vec<Sql>),
    Order(Vec<Sql>),
    Limit(u64),
}

impl Clause {
    pub(super) fn expressions(&self) -> &[Sql] {
        match self {
            Self::Where(parts)
            | Self::Group(parts)
            | Self::Having(parts)
            | Self::Qualify(parts)
            | Self::Order(parts) => parts,
            Self::Limit(_) => &[],
        }
    }
}

impl fmt::Display for Clause {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Where(parts) => write!(out, "WHERE {}", parts.join(" AND ")),
            Self::Group(parts) => write!(out, "GROUP BY {}", parts.join(", ")),
            Self::Having(parts) => write!(out, "HAVING {}", parts.join(" AND ")),
            Self::Qualify(parts) => write!(out, "QUALIFY {}", parts.join(" AND ")),
            Self::Order(parts) => write!(out, "ORDER BY {}", parts.join(", ")),
            Self::Limit(limit) => write!(out, "LIMIT {limit}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Select {
    pub(super) projection: Vec<Sql>,
    pub(super) from: Option<From>,
    pub(super) joins: Vec<JoinClause>,
    pub(super) clauses: Vec<Clause>,
    pub(super) distinct: bool,
    pub(super) inline: bool,
}

impl Select {
    pub(super) fn new(projection: Vec<Sql>) -> Self {
        Self {
            projection,
            from: None,
            joins: Vec::new(),
            clauses: Vec::new(),
            distinct: false,
            inline: false,
        }
    }

    pub(super) fn prune_lookups(&mut self) {
        let mut live = HashSet::new();
        let mut require = |column: &ColumnRef| {
            live.insert(column.relation.clone());
        };
        for projection in &self.projection {
            projection.visit_columns(&mut require);
        }
        for part in self.clauses.iter().flat_map(Clause::expressions) {
            part.visit_columns(&mut require);
        }

        // Lookup and membership targets have at most one match. A lookup
        // unused by either the result or a later live lookup cannot affect
        // the rows. Cross and temporal joins retain their row semantics.
        let mut joins = std::mem::take(&mut self.joins);
        while let Some(join) = joins.pop() {
            if matches!(join, JoinClause::Equal { .. })
                && join.alias().is_some_and(|alias| !live.contains(alias))
            {
                continue;
            }
            join.visit_columns(&mut |column| {
                live.insert(column.relation.clone());
            });
            self.joins.push(join);
        }
        self.joins.reverse();
    }

    pub(super) fn expressions_mut(&mut self, mut visit: impl FnMut(&mut Sql)) {
        for item in &mut self.projection {
            visit(item);
        }
        for clause in &mut self.clauses {
            match clause {
                Clause::Where(parts)
                | Clause::Group(parts)
                | Clause::Having(parts)
                | Clause::Qualify(parts)
                | Clause::Order(parts) => parts.iter_mut().for_each(&mut visit),
                Clause::Limit(_) => {}
            }
        }
        for join in &mut self.joins {
            join.expressions_mut(&mut visit);
        }
    }

    fn require_inputs(&self, requirements: &mut HashMap<String, Columns>) {
        let mut used = HashMap::<String, HashSet<String>>::new();
        let mut whole = HashSet::new();
        for value in &self.projection {
            if let Expression::AllColumns(alias) = value.0.as_ref() {
                whole.insert(alias.as_str());
            }
        }
        let mut require = |column: &ColumnRef| {
            used.entry(column.relation.clone())
                .or_default()
                .insert(column.name.clone());
        };
        for value in self
            .projection
            .iter()
            .chain(self.clauses.iter().flat_map(Clause::expressions))
        {
            value.visit_columns(&mut require);
        }
        for join in &self.joins {
            join.visit_columns(&mut require);
        }

        for input in self
            .from
            .iter()
            .chain(self.joins.iter().map(JoinClause::target))
        {
            let RelationRef::Cte(name) = &input.relation else {
                continue;
            };
            match input.alias.as_deref() {
                Some(alias) if !whole.contains(alias) => {
                    let names = used.remove(alias).unwrap_or_default();
                    if let Columns::Named(existing) = requirements
                        .entry(name.clone())
                        .or_insert_with(|| Columns::Named(HashSet::new()))
                    {
                        existing.extend(names);
                    }
                }
                _ => {
                    requirements.insert(name.clone(), Columns::All);
                }
            }
        }
    }

    pub(super) fn query(self) -> Query {
        Query(Arc::new(Node::Select(self)))
    }
}

#[derive(Default)]
enum Columns {
    #[default]
    All,
    Named(HashSet<String>),
}

impl Query {
    pub(super) fn map_ctes(&self, replace: &impl Fn(&str) -> Option<RelationRef>) -> Self {
        let rewrite = |from: &mut From| {
            if let RelationRef::Cte(name) = &from.relation {
                if let Some(relation) = replace(name) {
                    from.relation = relation;
                }
            }
        };
        match self.0.as_ref() {
            Node::Select(select) => {
                let mut select = select.clone();
                select.from.iter_mut().for_each(rewrite);
                for join in &mut select.joins {
                    match join {
                        JoinClause::Cross(from)
                        | JoinClause::Equal { target: from, .. }
                        | JoinClause::Temporal { target: from, .. } => rewrite(from),
                    }
                }
                select.query()
            }
            Node::Union { inputs, all } => Self::union(
                inputs.iter().map(|input| input.map_ctes(replace)).collect(),
                *all,
            ),
        }
    }

    fn validate_joins(&self) -> Result<()> {
        match self.0.as_ref() {
            Node::Select(select) => {
                let mut scope = select
                    .from
                    .iter()
                    .filter_map(|from| from.alias.as_deref())
                    .collect::<HashSet<_>>();
                for join in &select.joins {
                    if let JoinClause::Equal { keys, .. } = join {
                        let valid = !keys.is_empty()
                            && keys.iter().all(|key| {
                                key.probe
                                    .as_column()
                                    .is_some_and(|column| scope.contains(column.relation.as_str()))
                            });
                        if !valid {
                            return Err(crate::CoreError::Internal(
                                "lookup join key is not a column of its input relation".into(),
                            ));
                        }
                    }
                    scope.extend(join.alias());
                }
            }
            Node::Union { inputs, .. } => {
                for input in inputs {
                    input.validate_joins()?;
                }
            }
        }
        Ok(())
    }

    fn output_names(&self) -> Option<Vec<&str>> {
        match self.0.as_ref() {
            Node::Select(select)
                if !select.projection.iter().any(Sql::contains_group_aggregate) =>
            {
                select.projection.iter().map(Sql::output_name).collect()
            }
            Node::Select(_) => None,
            Node::Union { inputs, .. } => {
                let names = inputs.first()?.output_names()?;
                inputs
                    .iter()
                    .skip(1)
                    .all(|input| input.output_names().as_ref() == Some(&names))
                    .then_some(names)
            }
        }
    }

    fn retain_outputs(
        &self,
        needed: &Columns,
        requirements: &mut HashMap<String, Columns>,
    ) -> Self {
        match self.0.as_ref() {
            Node::Select(select) => {
                let mut select = select.clone();
                if let Columns::Named(needed) = needed {
                    if !select.distinct
                        && select
                            .projection
                            .iter()
                            .all(|value| value.output_name().is_some())
                    {
                        select.projection.retain(|value| {
                            needed.contains(value.output_name().unwrap())
                                || value.contains_group_aggregate()
                        });
                        if select.projection.is_empty() {
                            select.projection.push(Sql::from("1").aliased("__row"));
                        }
                    }
                }
                select.prune_lookups();
                select.require_inputs(requirements);
                select.query()
            }
            Node::Union { inputs, all } => {
                // UNION DISTINCT counts rows by their whole projection.
                let needed = if *all && self.output_names().is_some() {
                    needed
                } else {
                    &Columns::All
                };
                Self::union(
                    inputs
                        .iter()
                        .map(|input| input.retain_outputs(needed, requirements))
                        .collect(),
                    *all,
                )
            }
        }
    }

    pub(super) fn union(mut inputs: Vec<Self>, all: bool) -> Self {
        if inputs.len() == 1 {
            inputs.pop().unwrap()
        } else {
            Self(Arc::new(Node::Union { inputs, all }))
        }
    }
}

impl fmt::Display for Query {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0.as_ref() {
            Node::Select(select) => {
                out.write_str(if select.distinct {
                    "SELECT DISTINCT"
                } else {
                    "SELECT"
                })?;
                if select.inline {
                    write!(out, " {}", select.projection.join(", "))?;
                } else {
                    write!(out, "\n  {}", select.projection.join(",\n  "))?;
                }
                if let Some(from) = &select.from {
                    write!(out, "\nFROM {from}")?;
                }
                for join in &select.joins {
                    write!(out, "\n{join}")?;
                }
                for clause in &select.clauses {
                    let inline = select.inline
                        && select.from.is_none()
                        && matches!(clause, Clause::Where(_));
                    write!(out, "{}{clause}", if inline { " " } else { "\n" })?;
                }
            }
            Node::Union { inputs, all } => {
                for (position, input) in inputs.iter().enumerate() {
                    if position != 0 {
                        out.write_str(if *all { "\nUNION ALL\n" } else { "\nUNION\n" })?;
                    }
                    input.fmt(out)?;
                }
            }
        }
        Ok(())
    }
}

/// Both CTEs have already been laid out. A common FROM/join/filter/grain
/// can compute the union of their projections without changing the rows.
fn merge_projections(ctes: Vec<(String, Query)>, query: Query) -> (Vec<(String, Query)>, Query) {
    let mut aliases = HashMap::<String, RelationRef>::new();
    let mut skeletons = HashMap::<Query, Vec<usize>>::new();
    let mut result = Vec::<(String, Query)>::new();
    for (name, input) in ctes {
        let input = input.map_ctes(&|name| aliases.get(name).cloned());
        let Node::Select(select) = input.0.as_ref() else {
            result.push((name, input));
            continue;
        };
        if select.distinct
            || select
                .projection
                .iter()
                .any(|value| value.output_name().is_none())
        {
            result.push((name, input));
            continue;
        }
        let mut skeleton = select.clone();
        skeleton.projection.clear();
        if select.projection.iter().any(Sql::contains_group_aggregate) {
            skeleton.projection.push(Sql::from("aggregate"));
        }
        let candidates = skeletons.entry(skeleton.query()).or_default();
        let merge = candidates.iter().find_map(|index| {
            let Node::Select(old) = result[*index].1 .0.as_ref() else {
                unreachable!()
            };
            let existing = old
                .projection
                .iter()
                .map(|value| (value.output_name().unwrap(), value))
                .collect::<HashMap<_, _>>();
            if select.projection.iter().any(|value| {
                existing
                    .get(value.output_name().unwrap())
                    .is_some_and(|previous| *previous != value)
            }) {
                return None;
            }
            let mut merged = old.clone();
            merged.projection.extend(
                select
                    .projection
                    .iter()
                    .filter(|value| !existing.contains_key(value.output_name().unwrap()))
                    .cloned(),
            );
            Some((*index, merged.query()))
        });
        if let Some((index, merged)) = merge {
            aliases.insert(name, RelationRef::Cte(result[index].0.clone()));
            result[index].1 = merged;
        } else {
            candidates.push(result.len());
            result.push((name, input));
        }
    }
    (result, query.map_ctes(&|name| aliases.get(name).cloned()))
}

/// Move predicates to the inputs that determine them. A shared producer
/// retains its own population when it has more than one reader.
fn push_predicates(ctes: Vec<(String, Query)>, query: Query) -> (Vec<(String, Query)>, Query) {
    let mut uses = HashMap::<String, usize>::new();
    let mut demand = HashMap::<String, Vec<Vec<Sql>>>::new();

    fn count(query: &Query, uses: &mut HashMap<String, usize>) {
        match query.0.as_ref() {
            Node::Union { inputs, .. } => inputs.iter().for_each(|input| count(input, uses)),
            Node::Select(select) => {
                for from in select
                    .from
                    .iter()
                    .chain(select.joins.iter().map(JoinClause::target))
                {
                    if let RelationRef::Cte(name) = &from.relation {
                        *uses.entry(name.clone()).or_default() += 1;
                    }
                }
            }
        }
    }

    fn resolve(select: &Select, alias: &str, predicate: &Sql) -> Option<Sql> {
        if select.projection.iter().any(Sql::contains_window)
            || select
                .clauses
                .iter()
                .any(|clause| matches!(clause, Clause::Qualify(_) | Clause::Limit(_)))
        {
            return None;
        }
        let grain = select.clauses.iter().find_map(|clause| match clause {
            Clause::Group(keys) => Some(keys),
            _ => None,
        });
        let aggregated = select.projection.iter().any(Sql::contains_group_aggregate);
        let mut present = false;
        let mut valid = true;
        let mut predicate = predicate.clone();
        let mut replacements = HashMap::new();
        predicate.visit_columns(&mut |column| {
            if column.relation != alias {
                valid = false;
                return;
            }
            present = true;
            let value = select
                .projection
                .iter()
                .find_map(|value| match value.0.as_ref() {
                    Expression::Alias { name, value } if name == &column.name => Some(value),
                    Expression::Column(previous) if previous.name == column.name => Some(value),
                    _ => None,
                });
            let Some(value) = value else {
                valid = false;
                return;
            };
            // Restrict substitution to direct projections. Repeating a
            // computed value here could grow SQL or move a window or cast.
            if value.as_column().is_none()
                || (aggregated || grain.is_some())
                    && !grain.is_some_and(|keys| keys.contains(value))
            {
                valid = false;
                return;
            }
            replacements.insert(column.clone(), value.clone());
        });
        if present && valid {
            predicate.map_columns(&|column| replacements.get(column).cloned());
            Some(predicate)
        } else {
            None
        }
    }

    fn translate(query: &Query, alias: &str, predicate: &Sql) -> Option<Vec<Sql>> {
        match query.0.as_ref() {
            Node::Select(select) => Some(vec![resolve(select, alias, predicate)?]),
            Node::Union { inputs, .. } => {
                let mut branches = Vec::new();
                for input in inputs {
                    branches.extend(translate(input, alias, predicate)?);
                }
                Some(branches)
            }
        }
    }

    fn install(query: &Query, predicates: &mut impl Iterator<Item = Sql>) -> Query {
        match query.0.as_ref() {
            Node::Union { inputs, all } => Query::union(
                inputs
                    .iter()
                    .map(|input| install(input, predicates))
                    .collect(),
                *all,
            ),
            Node::Select(select) => {
                let mut select = select.clone();
                let predicate = predicates.next().unwrap();
                if let Some(Clause::Where(parts)) = select
                    .clauses
                    .iter_mut()
                    .find(|clause| matches!(clause, Clause::Where(_)))
                {
                    if !parts.contains(&predicate) {
                        parts.push(predicate);
                    }
                } else {
                    select.clauses.insert(0, Clause::Where(vec![predicate]));
                }
                select.query()
            }
        }
    }

    // Traverse from consumers to producers in dependency order.
    fn move_from(
        query: &Query,
        producers: &HashMap<String, Query>,
        uses: &HashMap<String, usize>,
        demand: &mut HashMap<String, Vec<Vec<Sql>>>,
    ) -> Query {
        match query.0.as_ref() {
            Node::Union { inputs, all } => Query::union(
                inputs
                    .iter()
                    .map(|input| move_from(input, producers, uses, demand))
                    .collect(),
                *all,
            ),
            Node::Select(select) => {
                let mut select = select.clone();
                for from in select
                    .from
                    .iter()
                    .chain(select.joins.iter().filter_map(|join| match join {
                        JoinClause::Cross(from) => Some(from),
                        _ => None,
                    }))
                {
                    let RelationRef::Cte(name) = &from.relation else {
                        continue;
                    };
                    let Some(alias) = &from.alias else {
                        continue;
                    };
                    if uses[name] != 1 {
                        continue;
                    }
                    let Some(input) = producers.get(name) else {
                        continue;
                    };
                    for clause in &mut select.clauses {
                        if let Clause::Where(parts) = clause {
                            parts.retain(|predicate| {
                                if !matches!(
                                    predicate.0.as_ref(),
                                    Expression::Value(ValueOp::MovablePredicate, _)
                                ) {
                                    return true;
                                }
                                if let Some(translated) = translate(input, alias, predicate) {
                                    demand.entry(name.clone()).or_default().push(translated);
                                    false
                                } else {
                                    true
                                }
                            });
                        }
                    }
                }
                select
                    .clauses
                    .retain(|clause| !matches!(clause, Clause::Where(parts) if parts.is_empty()));
                select.query()
            }
        }
    }

    count(&query, &mut uses);
    for (_, input) in &ctes {
        count(input, &mut uses);
    }
    let producers = ctes.iter().cloned().collect::<HashMap<_, _>>();
    let output = move_from(&query, &producers, &uses, &mut demand);
    let mut result = Vec::new();
    for (name, mut input) in ctes.into_iter().rev() {
        for predicates in demand.remove(&name).into_iter().flatten() {
            input = install(&input, &mut predicates.into_iter());
        }
        result.push((name, move_from(&input, &producers, &uses, &mut demand)));
    }
    result.reverse();
    (result, output)
}

fn render_query(query: &Query) -> Result<String> {
    use std::fmt::Write;
    let mut output = String::new();
    write!(&mut output, "{query}").map_err(|_| {
        crate::CoreError::Internal("a non-scalar operation reached the Snowflake printer".into())
    })?;
    Ok(output)
}

pub(super) fn print(ctes: &[(String, Query)], query: &Query) -> Result<String> {
    let (ctes, query) = flat::normalize(ctes, query)?;
    let (ctes, query) = merge_projections(ctes, query);
    let (ctes, query) = push_predicates(ctes, query);
    let mut requirements = HashMap::new();
    let query = query.retain_outputs(&Columns::All, &mut requirements);
    query.validate_joins()?;
    let mut normalized = Vec::new();
    for (name, input) in ctes.iter().rev() {
        if let Some(needed) = requirements.remove(name) {
            let input = input.retain_outputs(&needed, &mut requirements);
            input.validate_joins()?;
            normalized.push((name, input));
        }
    }
    if normalized.is_empty() {
        return render_query(&query);
    }
    let with = normalized
        .iter()
        .rev()
        .map(|(name, input)| {
            Ok(format!(
                "{} AS (\n{}\n)",
                quote(name),
                indent(&render_query(input)?)
            ))
        })
        .collect::<Result<Vec<_>>>()?
        .join(",\n\n");
    Ok(format!("WITH\n{with}\n\n{}", render_query(&query)?))
}
