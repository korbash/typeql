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
    TypedNull(PhysicalType),
    Scalar {
        carrier: PhysicalType,
        nullable: bool,
    },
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
    Boolean {
        and: bool,
    },
    ComponentEqual,
    Arithmetic(&'static str),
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
        mode: super::scalar::CastMode,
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
        self.typed_nullable(carrier, true)
    }

    pub(super) fn typed_nullable(self, carrier: PhysicalType, nullable: bool) -> Self {
        Sql::value(ValueOp::Scalar { carrier, nullable }, [self])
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

    /// Repeated computations that are needed for every result of this
    /// expression. A guarded arm alone does not establish that property.
    pub(super) fn required_shared(
        &self,
        memo: &mut HashMap<Sql, HashSet<usize>>,
    ) -> HashSet<usize> {
        if let Some(required) = memo.get(self) {
            return required.clone();
        }
        let required = match self.0.as_ref() {
            Expression::Shared(key, value) => {
                let mut required = value.required_shared(memo);
                required.insert(*key);
                required
            }
            Expression::Alias { value, .. } => value.required_shared(memo),
            Expression::Value(ValueOp::Scalar { .. }, parts) => parts[0].required_shared(memo),
            Expression::Value(ValueOp::Case, parts) => {
                let mut common = parts.last().unwrap().required_shared(memo);
                for arm in parts.chunks_exact(2) {
                    let in_arm = arm[1].required_shared(memo);
                    common.retain(|key| in_arm.contains(key));
                }
                if parts.len() > 1 {
                    common.extend(parts[0].required_shared(memo));
                }
                common
            }
            Expression::Value(ValueOp::Arithmetic(_), parts) => {
                let fixed = |value: &Sql| {
                    value
                        .literal_syntax()
                        .is_some_and(|text| text.parse::<f64>().is_ok())
                };
                let mut left = parts[0].required_shared(memo);
                let right = parts[1].required_shared(memo);
                if fixed(&parts[0]) || fixed(&parts[1]) {
                    left.extend(right);
                } else {
                    left.retain(|key| right.contains(key));
                }
                left
            }
            _ => HashSet::new(),
        };
        memo.insert(self.clone(), required.clone());
        required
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

    /// A single selected arm with a NULL fallback can be materialized under
    /// its existing condition. Alias and carrier annotations keep that scope.
    pub(super) fn guarded_arm(&self) -> Option<(&Sql, &Sql)> {
        match self.0.as_ref() {
            Expression::Alias { value, .. } | Expression::Shared(_, value) => value.guarded_arm(),
            Expression::Value(ValueOp::Scalar { .. }, parts) => parts[0].guarded_arm(),
            Expression::Value(ValueOp::Case, parts) => {
                let [guard, value, fallback] = parts.as_slice() else {
                    return None;
                };
                matches!(fallback.0.as_ref(), Expression::Value(ValueOp::Null, _))
                    .then_some((guard, value))
            }
            _ => None,
        }
    }

    pub(super) fn replace_shared(&self, replace: &impl Fn(usize) -> Option<Sql>) -> Self {
        fn visit(
            sql: &Sql,
            replace: &impl Fn(usize) -> Option<Sql>,
            memo: &mut HashMap<*const Expression, Sql>,
        ) -> Sql {
            let node = Arc::as_ptr(&sql.0);
            if let Some(known) = memo.get(&node) {
                return known.clone();
            }
            let value = match sql.0.as_ref() {
                Expression::Shared(key, value) => {
                    replace(*key).unwrap_or_else(|| visit(value, replace, memo).shared(*key))
                }
                Expression::Alias { name, value } => visit(value, replace, memo).aliased(name),
                Expression::GroupAggregate(value) => visit(value, replace, memo).group_aggregate(),
                Expression::Sequence(values) => {
                    Sql::concat(values.iter().map(|value| visit(value, replace, memo)))
                }
                Expression::Value(op, values) => {
                    Sql::value(*op, values.iter().map(|value| visit(value, replace, memo)))
                }
                _ => sql.clone(),
            };
            memo.insert(node, value.clone());
            value
        }
        visit(self, replace, &mut HashMap::new())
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
        self.contains(|expression| matches!(expression, Expression::GroupAggregate(_)))
    }

    fn contains_window(&self) -> bool {
        self.contains(|expression| {
            matches!(expression, Expression::Value(ValueOp::WindowResult, _))
        })
    }

    fn contains(&self, predicate: impl Fn(&Expression) -> bool) -> bool {
        let mut seen = HashSet::new();
        let mut pending = vec![self];
        while let Some(value) = pending.pop() {
            if !seen.insert(Arc::as_ptr(&value.0)) {
                continue;
            }
            if predicate(&value.0) {
                return true;
            }
            match value.0.as_ref() {
                Expression::Alias { value, .. }
                | Expression::GroupAggregate(value)
                | Expression::Shared(_, value) => pending.push(value),
                Expression::Sequence(parts) | Expression::Value(_, parts) => pending.extend(parts),
                _ => {}
            }
        }
        false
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

    pub(super) fn literal_syntax(&self) -> Option<&str> {
        match self.0.as_ref() {
            Expression::Value(ValueOp::Scalar { .. } | ValueOp::MovablePredicate, operands) => {
                operands[0].literal_syntax()
            }
            Expression::Value(ValueOp::Null, _) => Some("NULL"),
            Expression::Syntax(text)
                if matches!(text.as_str(), "TRUE" | "FALSE")
                    || (text.starts_with('\'') && text.ends_with('\''))
                    || text.parse::<f64>().is_ok() =>
            {
                Some(text)
            }
            _ => None,
        }
    }

    pub(super) fn is_literal_null(&self) -> bool {
        matches!(
            self.0.as_ref(),
            Expression::Value(ValueOp::Null | ValueOp::TypedNull(_), _)
        )
    }

    pub(super) fn is_nonnull_literal(&self) -> bool {
        self.literal_syntax()
            .is_some_and(|literal| literal != "NULL")
    }

    fn static_term(&self) -> bool {
        self.literal_syntax().is_some()
            || matches!(self.0.as_ref(), Expression::Value(ValueOp::TypedNull(_), _))
    }

    pub(super) fn as_column(&self) -> Option<&ColumnRef> {
        match self.0.as_ref() {
            Expression::Column(column) => Some(column),
            Expression::Value(ValueOp::Scalar { .. }, operands) => operands[0].as_column(),
            _ => None,
        }
    }

    pub(super) fn visit_columns(&self, visit: &mut impl FnMut(&ColumnRef)) {
        fn walk(
            value: &Sql,
            visit: &mut impl FnMut(&ColumnRef),
            seen: &mut HashSet<*const Expression>,
        ) {
            if !seen.insert(Arc::as_ptr(&value.0)) {
                return;
            }
            match value.0.as_ref() {
                Expression::Syntax(_) | Expression::AllColumns(_) => {}
                Expression::Column(column) => visit(column),
                Expression::Alias { value, .. }
                | Expression::GroupAggregate(value)
                | Expression::Shared(_, value) => walk(value, visit, seen),
                Expression::Sequence(parts) | Expression::Value(_, parts) => {
                    for part in parts {
                        walk(part, visit, seen);
                    }
                }
            }
        }
        walk(self, visit, &mut HashSet::new());
    }

    pub(super) fn map_columns(&mut self, map: &impl Fn(&ColumnRef) -> Option<Self>) {
        fn rewrite(
            value: &Sql,
            map: &impl Fn(&ColumnRef) -> Option<Sql>,
            memo: &mut HashMap<*const Expression, Option<Sql>>,
        ) -> Option<Sql> {
            let address = Arc::as_ptr(&value.0);
            if let Some(replacement) = memo.get(&address) {
                return replacement.clone();
            }
            let replacement = match value.0.as_ref() {
                Expression::Syntax(_) | Expression::AllColumns(_) => None,
                Expression::Alias { name, value } => {
                    rewrite(value, map, memo).map(|value| value.aliased(name))
                }
                Expression::Shared(key, value) => {
                    rewrite(value, map, memo).map(|value| value.shared(*key))
                }
                Expression::GroupAggregate(value) => {
                    rewrite(value, map, memo).map(Sql::group_aggregate)
                }
                Expression::Column(column) => map(column),
                Expression::Sequence(parts) | Expression::Value(_, parts) => {
                    let mut replacements = parts
                        .iter()
                        .map(|part| rewrite(part, map, memo))
                        .collect::<Vec<_>>();
                    if replacements.iter().any(Option::is_some) {
                        let parts = parts
                            .iter()
                            .zip(replacements.drain(..))
                            .map(|(part, replacement)| replacement.unwrap_or_else(|| part.clone()));
                        Some(match value.0.as_ref() {
                            Expression::Value(op, _) => Sql::value(*op, parts),
                            _ => Sql::concat(parts),
                        })
                    } else {
                        None
                    }
                }
            };
            memo.insert(address, replacement.clone());
            replacement
        }
        if let Some(replacement) = rewrite(self, map, &mut HashMap::new()) {
            *self = replacement;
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
        ValueOp::TypedNull(target) => super::scalar::print_null(target, out),
        ValueOp::Scalar { .. } | ValueOp::MovablePredicate | ValueOp::WindowResult => {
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
                let test = Sql::value(
                    ValueOp::Coalesce,
                    [when.clone(), Sql::from("FALSE").typed(PhysicalType::Bool)],
                );
                if *selected {
                    test
                } else {
                    sql!("NOT ", test)
                }
            }
            GuardTest::Conjunction(parts) => parts.join(" AND "),
            GuardTest::Condition(condition) => condition.clone(),
        };
        if let Some(outer) = &self.outer {
            Sql::case(
                [(outer.fragment(), test)],
                Sql::from("FALSE").typed(PhysicalType::Bool),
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

#[derive(Clone, Debug)]
pub(super) struct Query(Arc<Node>, u64);

impl PartialEq for Query {
    fn eq(&self, other: &Self) -> bool {
        self.1 == other.1 && (Arc::ptr_eq(&self.0, &other.0) || self.0 == other.0)
    }
}

impl Eq for Query {}

impl Hash for Query {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.1.hash(state);
    }
}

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
        inner: bool,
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
            Self::Equal { target, keys, .. } => {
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
            inner: false,
        }
    }
}

impl fmt::Display for JoinClause {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cross(target) => write!(out, "CROSS JOIN {target}"),
            Self::Equal {
                target,
                keys,
                inner,
            } => {
                let alias = target
                    .alias
                    .as_ref()
                    .expect("equality join has a named target");
                let kind = if *inner { "INNER" } else { "LEFT" };
                write!(out, "{kind} JOIN {target} ON ")?;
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
            if matches!(join, JoinClause::Equal { inner: false, .. })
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
        Query::new(Node::Select(self))
    }
}

#[derive(Default)]
enum Columns {
    #[default]
    All,
    Named(HashSet<String>),
}

impl Query {
    fn new(node: Node) -> Self {
        let mut hash = DefaultHasher::new();
        node.hash(&mut hash);
        Self(Arc::new(node), hash.finish())
    }

    /// A filtered reader may scan the table directly while other readers of
    /// the same table keep their own population. This requires raw columns
    /// throughout, since a decoded column may need an intermediate stage.
    pub(super) fn filter_table_read(
        &self,
        table: String,
        scope: &str,
        mut predicates: Vec<Sql>,
    ) -> Option<Self> {
        let Node::Select(select) = self.0.as_ref() else {
            return None;
        };
        if !select.joins.is_empty()
            || select
                .clauses
                .iter()
                .any(|clause| !matches!(clause, Clause::Where(_)))
        {
            return None;
        }
        let mut select = select.clone();
        let from = select.from.as_mut()?;
        let alias = from.alias.as_deref()?;
        let columns = select
            .projection
            .iter()
            .map(|column| match column.0.as_ref() {
                Expression::Alias { name, value } => Some((name.as_str(), value.as_column()?)),
                _ => None,
            })
            .collect::<Option<HashMap<_, _>>>()?;
        for predicate in &mut predicates {
            let mut direct = true;
            predicate.visit_columns(&mut |column| {
                direct &= column.relation == scope
                    && columns
                        .get(column.name.as_str())
                        .is_some_and(|raw| raw.relation == alias);
            });
            if !direct {
                return None;
            }
            predicate.map_columns(&|column| {
                let raw = columns.get(column.name.as_str())?;
                Some(Sql::column(alias, &raw.name))
            });
        }
        from.relation = RelationRef::Table(table);
        if let Some(Clause::Where(existing)) = select.clauses.first_mut() {
            existing.extend(predicates);
        } else {
            select.clauses.push(Clause::Where(predicates));
        }
        Some(select.query())
    }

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
                        let used_aggregates = select
                            .projection
                            .iter()
                            .filter_map(|projection| match projection.0.as_ref() {
                                Expression::Alias { name, value }
                                    if needed.contains(name)
                                        && matches!(
                                            value.0.as_ref(),
                                            Expression::GroupAggregate(_)
                                        ) =>
                                {
                                    Some(value.clone())
                                }
                                _ => None,
                            })
                            .collect::<HashSet<_>>();
                        select.projection.retain(|value| {
                            if needed.contains(value.output_name().unwrap()) {
                                return true;
                            }
                            if let Expression::Alias { value, .. } = value.0.as_ref() {
                                if used_aggregates.contains(value) {
                                    return false;
                                }
                            }
                            value.contains_group_aggregate()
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
            Self::new(Node::Union { inputs, all })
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

struct ForwardingProjection {
    source: String,
    columns: HashMap<String, String>,
}

/// Remove projection-only CTEs, share equal lookups and let consumers reuse
/// a single output for each repeated aggregate.
fn simplify_sources(ctes: Vec<(String, Query)>, output: Query) -> (Vec<(String, Query)>, Query) {
    fn rewrite(query: Query, forward: &HashMap<String, ForwardingProjection>) -> Query {
        let mut select = match query.0.as_ref() {
            Node::Union { inputs, all } => {
                return Query::union(
                    inputs
                        .iter()
                        .cloned()
                        .map(|q| rewrite(q, forward))
                        .collect(),
                    *all,
                );
            }
            Node::Select(select) => select.clone(),
        };
        let mut columns = HashMap::<String, &HashMap<String, String>>::new();
        let mut aliases = HashMap::<String, String>::new();
        let mut lookups = HashMap::<(RelationRef, Vec<JoinKey>, bool), String>::new();
        let replace = |from: &mut From, columns: &mut HashMap<String, _>| {
            if let (RelationRef::Cte(name), Some(alias)) = (&from.relation, &from.alias) {
                if let Some(mapping) = forward.get(name) {
                    columns.insert(alias.clone(), &mapping.columns);
                    from.relation = RelationRef::Cte(mapping.source.clone());
                }
            }
        };
        let map_column = |column: &ColumnRef,
                          columns: &HashMap<String, &HashMap<String, String>>,
                          aliases: &HashMap<String, String>| {
            let name = columns
                .get(&column.relation)
                .and_then(|map| map.get(&column.name));
            let alias = aliases.get(&column.relation);
            (name.is_some() || alias.is_some()).then(|| {
                Sql::column(
                    alias.unwrap_or(&column.relation),
                    name.unwrap_or(&column.name),
                )
            })
        };
        // A wildcard also observes the CTE's output names and order.
        if (forward.is_empty() && select.joins.len() < 2)
            || select
                .projection
                .iter()
                .any(|expr| matches!(expr.0.as_ref(), Expression::AllColumns(_)))
        {
            return query;
        }
        if let Some(from) = &mut select.from {
            replace(from, &mut columns);
        }
        select.joins.retain_mut(|join| {
            let JoinClause::Equal {
                target,
                keys,
                inner,
            } = join
            else {
                let target = match join {
                    JoinClause::Cross(target) | JoinClause::Temporal { target, .. } => target,
                    JoinClause::Equal { .. } => unreachable!(),
                };
                replace(target, &mut columns);
                return true;
            };
            replace(target, &mut columns);
            let alias = target.alias.as_ref().unwrap();
            for key in &mut *keys {
                let map = |column: &ColumnRef| map_column(column, &columns, &aliases);
                key.probe.map_columns(&map);
                if let Some(name) = columns.get(alias).and_then(|map| map.get(&key.column)) {
                    key.column.clone_from(name);
                }
            }
            let identity = (target.relation.clone(), keys.clone(), *inner);
            if let Some(previous) = lookups.get(&identity) {
                aliases.insert(alias.clone(), previous.clone());
                false
            } else {
                lookups.insert(identity, alias.clone());
                true
            }
        });
        // Process expressions after all join aliases have been resolved.
        // A join probe has already been mapped in input order.
        let joins = std::mem::take(&mut select.joins);
        let projection_names = select
            .projection
            .iter()
            .map(|expr| expr.as_column().map(|column| column.name.clone()))
            .collect::<Vec<_>>();
        select.expressions_mut(|expr| {
            expr.map_columns(&|column| map_column(column, &columns, &aliases))
        });
        for (expr, name) in select.projection.iter_mut().zip(projection_names) {
            if let Some(name) = name {
                if expr.output_name().is_some_and(|mapped| mapped != name) {
                    *expr = expr.clone().aliased(&name);
                }
            }
        }
        select.joins = joins;
        select.query()
    }

    fn forwarding(query: &Query) -> Option<ForwardingProjection> {
        let Node::Select(select) = query.0.as_ref() else {
            return None;
        };
        let From {
            relation: RelationRef::Cte(source),
            alias: Some(alias),
        } = select.from.as_ref()?
        else {
            return None;
        };
        if select.distinct || !select.joins.is_empty() || !select.clauses.is_empty() {
            return None;
        }
        let columns = select
            .projection
            .iter()
            .map(|projection| {
                let name = projection.output_name()?;
                let value = match projection.0.as_ref() {
                    Expression::Alias { value, .. } => value,
                    _ => projection,
                };
                let reference = value.as_column()?;
                (reference.relation == *alias).then(|| (name.to_owned(), reference.name.clone()))
            })
            .collect::<Option<HashMap<_, _>>>()?;
        Some(ForwardingProjection {
            source: source.clone(),
            columns,
        })
    }

    fn repeated_aggregates(name: &str, query: &Query) -> Option<ForwardingProjection> {
        let Node::Select(select) = query.0.as_ref() else {
            return None;
        };
        let mut seen = HashMap::<&Sql, &str>::new();
        let mut columns = HashMap::new();
        for projection in &select.projection {
            let Expression::Alias { name, value } = projection.0.as_ref() else {
                continue;
            };
            if matches!(value.0.as_ref(), Expression::GroupAggregate(_)) {
                let canonical = *seen.entry(value).or_insert(name);
                if canonical != name {
                    columns.insert(name.clone(), canonical.to_owned());
                }
            }
        }
        (!columns.is_empty()).then(|| ForwardingProjection {
            source: name.into(),
            columns,
        })
    }

    let mut forward = HashMap::new();
    let mut result = Vec::new();
    for (name, query) in ctes {
        let query = rewrite(query, &forward);
        if let Some(projection) = forwarding(&query).or_else(|| repeated_aggregates(&name, &query))
        {
            forward.insert(name.clone(), projection);
        }
        // A wildcard or an unaliased consumer may still need this CTE.
        result.push((name, query));
    }
    (result, rewrite(output, &forward))
}

/// A fixed component of both lookup keys cannot distinguish rows.
fn remove_constant_join_keys(
    ctes: Vec<(String, Query)>,
    output: Query,
) -> (Vec<(String, Query)>, Query) {
    type Constants = HashMap<String, Sql>;

    fn constants(query: &Query) -> Constants {
        match query.0.as_ref() {
            Node::Select(select) => select
                .projection
                .iter()
                .filter_map(|projection| {
                    let Expression::Alias { name, value } = projection.0.as_ref() else {
                        return None;
                    };
                    value.static_term().then(|| (name.clone(), value.clone()))
                })
                .collect(),
            Node::Union { inputs, .. } => {
                let Some((first, remaining)) = inputs.split_first() else {
                    return Constants::new();
                };
                let mut common = constants(first);
                for input in remaining {
                    let terms = constants(input);
                    common.retain(|name, value| terms.get(name) == Some(value));
                }
                common
            }
        }
    }

    fn rewrite(query: Query, catalog: &HashMap<String, Constants>) -> Query {
        let mut select = match query.0.as_ref() {
            Node::Union { inputs, all } => {
                return Query::union(
                    inputs
                        .iter()
                        .cloned()
                        .map(|input| rewrite(input, catalog))
                        .collect(),
                    *all,
                );
            }
            Node::Select(select) => select.clone(),
        };
        fn known<'a>(
            from: &From,
            catalog: &'a HashMap<String, Constants>,
        ) -> Option<&'a Constants> {
            match &from.relation {
                RelationRef::Cte(name) => catalog.get(name),
                _ => None,
            }
        }
        let mut scope = HashMap::new();
        if let Some(from) = &select.from {
            if let (Some(alias), Some(values)) = (&from.alias, known(from, catalog)) {
                scope.insert(alias.clone(), values);
            }
        }
        for join in &mut select.joins {
            if let JoinClause::Equal {
                target,
                keys,
                inner,
            } = join
            {
                if let Some(values) = known(target, catalog) {
                    let mut necessary = keys
                        .iter()
                        .filter(|key| {
                            let Some(probe) = key.probe.as_column() else {
                                return true;
                            };
                            let Some(constant) = scope
                                .get(&probe.relation)
                                .and_then(|values| values.get(&probe.name))
                            else {
                                return true;
                            };
                            let equal = values.get(&key.column) == Some(constant);
                            !(equal
                                && (key.null_safe
                                    || constant
                                        .literal_syntax()
                                        .is_some_and(|value| value != "NULL")))
                        })
                        .cloned()
                        .collect::<Vec<_>>();
                    if !necessary.is_empty() {
                        std::mem::swap(keys, &mut necessary);
                    }
                    // A failed optional lookup produces NULL for every column.
                    if *inner {
                        if let Some(alias) = &target.alias {
                            scope.insert(alias.clone(), values);
                        }
                    }
                }
            } else if let JoinClause::Cross(target) = join {
                if let (Some(alias), Some(values)) = (&target.alias, known(target, catalog)) {
                    scope.insert(alias.clone(), values);
                }
            }
        }
        // Projection of a fixed input stays fixed, even through a grouping
        // stage. Keep group keys and join probes as column references.
        for projection in &mut select.projection {
            if let Expression::Alias { name, value } = projection.0.as_ref() {
                if let Some(reference) = value.as_column() {
                    if let Some(value) = scope
                        .get(&reference.relation)
                        .and_then(|values| values.get(&reference.name))
                    {
                        *projection = value.clone().aliased(name);
                    }
                }
            }
        }
        select.query()
    }

    let mut catalog = HashMap::new();
    let ctes = ctes
        .into_iter()
        .map(|(name, input)| {
            let input = rewrite(input, &catalog);
            catalog.insert(name.clone(), constants(&input));
            (name, input)
        })
        .collect();
    (ctes, rewrite(output, &catalog))
}

/// A grouped image and measures can read one grouped relation. If a
/// lookup on that relation uses the current row's own key, its match exists.
fn reuse_input_lookup(ctes: Vec<(String, Query)>, output: Query) -> (Vec<(String, Query)>, Query) {
    fn rewrite(query: Query, inputs: &HashMap<String, Query>) -> Query {
        let mut select = match query.0.as_ref() {
            Node::Union { inputs: parts, all } => {
                return Query::union(
                    parts
                        .iter()
                        .cloned()
                        .map(|part| rewrite(part, inputs))
                        .collect(),
                    *all,
                );
            }
            Node::Select(select) => select.clone(),
        };
        let Some(From {
            relation: RelationRef::Cte(name),
            alias: Some(alias),
        }) = &select.from
        else {
            return query;
        };
        let Some(input) = inputs.get(name) else {
            return query;
        };
        let Node::Select(grouped) = input.0.as_ref() else {
            return query;
        };
        if !grouped
            .clauses
            .iter()
            .any(|clause| matches!(clause, Clause::Group(_)))
        {
            return query;
        }
        let projection = grouped
            .projection
            .iter()
            .filter_map(|entry| {
                let Expression::Alias { name, value } = entry.0.as_ref() else {
                    return None;
                };
                Some((name.as_str(), value))
            })
            .collect::<HashMap<_, _>>();
        let mut aliases = HashSet::new();
        select.joins.retain(|join| match join {
            JoinClause::Equal {
                target:
                    From {
                        relation: RelationRef::Cte(target),
                        alias: Some(join_alias),
                    },
                keys,
                inner: false,
            } if target == name
                && keys.iter().all(|key| {
                    let Some(probe) = key.probe.as_column() else {
                        return false;
                    };
                    let Some(value) = projection.get(key.column.as_str()) else {
                        return false;
                    };
                    probe.relation == *alias
                        && projection.get(probe.name.as_str()) == Some(value)
                        && (key.null_safe
                            || value
                                .literal_syntax()
                                .is_some_and(|literal| literal != "NULL"))
                }) =>
            {
                aliases.insert(join_alias.clone());
                false
            }
            _ => true,
        });
        let alias = alias.clone();
        if !aliases.is_empty() {
            select.expressions_mut(|expression| {
                expression.map_columns(&|reference| {
                    aliases
                        .contains(&reference.relation)
                        .then(|| Sql::column(&alias, &reference.name))
                })
            });
        }
        select.query()
    }

    let mut inputs = HashMap::new();
    let ctes = ctes
        .into_iter()
        .map(|(name, input)| {
            let input = rewrite(input, &inputs);
            inputs.insert(name.clone(), input.clone());
            (name, input)
        })
        .collect();
    (ctes, rewrite(output, &inputs))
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
        if select.projection.iter().any(Sql::contains_group_aggregate)
            && !select
                .clauses
                .iter()
                .any(|clause| matches!(clause, Clause::Group(keys) if !keys.is_empty()))
        {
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

/// Group levels over equal inputs together. A level mask preserves the
/// difference between NULL in the data and an omitted grouping expression.
fn combine_grouping_sets(
    ctes: Vec<(String, Query)>,
    output: Query,
) -> (Vec<(String, Query)>, Query) {
    struct Level {
        position: usize,
        keys: Vec<Sql>,
    }

    let mut candidates = HashMap::<(Query, Vec<Sql>), Vec<Level>>::new();
    for (position, (_, query)) in ctes.iter().enumerate() {
        let Node::Select(select) = query.0.as_ref() else {
            continue;
        };
        if select.distinct
            || select.from.is_none()
            || select
                .projection
                .iter()
                .any(|item| item.output_name().is_none() || item.contains_window())
        {
            continue;
        }
        if select
            .clauses
            .iter()
            .any(|clause| !matches!(clause, Clause::Where(_) | Clause::Group(_)))
        {
            continue;
        }
        let mut aggregates = select
            .projection
            .iter()
            .filter_map(|item| match item.0.as_ref() {
                Expression::Alias { value, .. } if value.contains_group_aggregate() => {
                    Some(value.clone())
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        aggregates.sort();
        aggregates.dedup();
        let keys = select.clauses.iter().find_map(|clause| match clause {
            Clause::Group(keys) => Some(keys),
            _ => None,
        });
        // Keep a grouping over constants separate, since it produces no row
        // for empty input, unlike the implicit global group.
        let mut keys = match keys {
            Some(keys) if keys.iter().all(Sql::static_term) => continue,
            Some(keys) => keys
                .iter()
                .filter(|key| !key.static_term())
                .cloned()
                .collect::<Vec<_>>(),
            None if !aggregates.is_empty() => Vec::new(),
            None => continue,
        };
        keys.sort();
        keys.dedup();
        let mut skeleton = select.clone();
        skeleton.projection.clear();
        skeleton
            .clauses
            .retain(|clause| !matches!(clause, Clause::Group(_)));
        candidates
            .entry((skeleton.query(), aggregates))
            .or_default()
            .push(Level { position, keys });
    }

    let mut before = HashMap::new();
    let mut replacements = HashMap::new();
    for ((shape, _), levels) in candidates {
        let distinct = levels
            .iter()
            .map(|level| &level.keys)
            .collect::<HashSet<_>>();
        if !(2..=128).contains(&distinct.len()) {
            continue;
        }
        let all = levels
            .iter()
            .flat_map(|level| level.keys.iter().cloned())
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        if all.len() > 63 {
            continue;
        }
        let level_keys = sql!("GROUPING(", all.join(", "), ")");
        let mut sets = levels
            .iter()
            .map(|level| sql!("(", level.keys.join(", "), ")"))
            .collect::<Vec<_>>();
        sets.sort();
        sets.dedup();
        let start = levels[0].position;
        let name = format!("__typeql_grouping_sets_{}", start + 1);
        let Node::Select(select) = shape.0.as_ref() else {
            unreachable!()
        };
        let mut shared = select.clone();
        shared
            .projection
            .push(level_keys.clone().aliased("__level"));
        shared.clauses.push(Clause::Group(vec![sql!(
            "GROUPING SETS (",
            sets.join(", "),
            ")"
        )]));
        let mut column_indices = HashMap::<Sql, usize>::new();
        let mut columns = Vec::<(Sql, std::collections::BTreeSet<u64>)>::new();
        let level_count = distinct.len();
        for Level { position, keys } in levels {
            let mut mask = 0u64;
            for key in &all {
                mask = 2 * mask + u64::from(!keys.contains(key));
            }
            let Node::Select(level) = ctes[position].1 .0.as_ref() else {
                unreachable!()
            };
            let projected = level
                .projection
                .iter()
                .map(|part| {
                    let (value, output) = match part.0.as_ref() {
                        Expression::Alias { value, name } => (value, name.as_str()),
                        _ => (part, part.output_name().unwrap()),
                    };
                    let index = *column_indices.entry(value.clone()).or_insert_with(|| {
                        let index = columns.len();
                        columns.push((value.clone(), std::collections::BTreeSet::new()));
                        index
                    });
                    columns[index].1.insert(mask);
                    Sql::column("levels", &format!("value_{}", index + 1)).aliased(output)
                })
                .collect();
            let mut wrapper = Select::new(projected);
            wrapper.from = Some(From::aliased(RelationRef::Cte(name.clone()), "levels"));
            wrapper.clauses.push(Clause::Where(vec![sql!(
                Sql::column("levels", "__level"),
                " = ",
                mask.to_string()
            )]));
            replacements.insert(position, wrapper.query());
        }
        for (index, (value, masks)) in columns.into_iter().enumerate() {
            let value = if masks.len() == level_count {
                value
            } else {
                let masks = masks
                    .into_iter()
                    .map(|value| Sql::from(value.to_string()))
                    .collect::<Vec<_>>();
                sql!(
                    "CASE WHEN ",
                    level_keys,
                    " IN (",
                    masks.join(", "),
                    ") THEN ",
                    value,
                    " END"
                )
            };
            shared
                .projection
                .push(value.aliased(&format!("value_{}", index + 1)));
        }
        before.insert(start, (name, shared.query()));
    }

    let mut normalized = Vec::new();
    for (index, (name, query)) in ctes.into_iter().enumerate() {
        normalized.extend(before.remove(&index));
        normalized.push((name, replacements.remove(&index).unwrap_or(query)));
    }
    (normalized, output)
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

    // A shared producer can absorb only predicates implied by every read.
    // A null-extending join or an unfiltered reader contributes an empty set.
    fn shareable(
        query: &Query,
        producers: &HashMap<String, Query>,
        uses: &HashMap<String, usize>,
        shared: &mut HashMap<String, HashSet<Vec<Sql>>>,
    ) {
        match query.0.as_ref() {
            Node::Union { inputs, .. } => {
                for input in inputs {
                    shareable(input, producers, uses, shared);
                }
            }
            Node::Select(select) => {
                let readers =
                    select
                        .from
                        .iter()
                        .map(|from| (from, true))
                        .chain(select.joins.iter().map(|join| {
                            (
                                join.target(),
                                matches!(
                                    join,
                                    JoinClause::Cross(_) | JoinClause::Equal { inner: true, .. }
                                ),
                            )
                        }));
                for (from, eligible) in readers {
                    let RelationRef::Cte(name) = &from.relation else {
                        continue;
                    };
                    let Some(producer) = producers.get(name).filter(|_| uses[name] > 1) else {
                        continue;
                    };
                    let mut predicates = HashSet::new();
                    if let Some(alias) = from.alias.as_ref().filter(|_| eligible) {
                        for clause in &select.clauses {
                            if let Clause::Where(parts) = clause {
                                for predicate in parts.iter().filter(|predicate| {
                                    matches!(
                                        predicate.0.as_ref(),
                                        Expression::Value(ValueOp::MovablePredicate, _)
                                    )
                                }) {
                                    predicates.extend(translate(producer, alias, predicate));
                                }
                            }
                        }
                    }
                    shared
                        .entry(name.clone())
                        .and_modify(|common| {
                            common.retain(|predicate| predicates.contains(predicate));
                        })
                        .or_insert(predicates);
                }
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
        shared: &HashMap<String, HashSet<Vec<Sql>>>,
        demand: &mut HashMap<String, Vec<Vec<Sql>>>,
    ) -> Query {
        match query.0.as_ref() {
            Node::Union { inputs, all } => Query::union(
                inputs
                    .iter()
                    .map(|input| move_from(input, producers, uses, shared, demand))
                    .collect(),
                *all,
            ),
            Node::Select(select) => {
                let mut select = select.clone();
                for from in select
                    .from
                    .iter()
                    .chain(select.joins.iter().filter_map(|join| match join {
                        JoinClause::Cross(from)
                        | JoinClause::Equal {
                            target: from,
                            inner: true,
                            ..
                        } => Some(from),
                        _ => None,
                    }))
                {
                    let RelationRef::Cte(name) = &from.relation else {
                        continue;
                    };
                    let Some(alias) = &from.alias else {
                        continue;
                    };
                    if uses[name] != 1 && shared.get(name).is_none_or(HashSet::is_empty) {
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
                                    if uses[name] == 1 || shared[name].contains(&translated) {
                                        demand.entry(name.clone()).or_default().push(translated);
                                        return false;
                                    }
                                }
                                true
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
    let mut shared = HashMap::new();
    shareable(&query, &producers, &uses, &mut shared);
    for (_, input) in &ctes {
        shareable(input, &producers, &uses, &mut shared);
    }
    let output = move_from(&query, &producers, &uses, &shared, &mut demand);
    let mut result = Vec::new();
    for (name, mut input) in ctes.into_iter().rev() {
        for predicates in demand.remove(&name).into_iter().flatten() {
            input = install(&input, &mut predicates.into_iter());
        }
        result.push((
            name,
            move_from(&input, &producers, &uses, &shared, &mut demand),
        ));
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

#[cfg(test)]
#[test]
fn a_shared_read_receives_only_predicates_required_by_both_readers() {
    let mut read = Select::new(vec![Sql::column("b", "id")]);
    read.from = Some(From::aliased(RelationRef::Table("table".into()), "b"));
    let reader = |alias: &str, filtered: bool| {
        let id = Sql::column(alias, "id");
        let mut select = Select::new(vec![id.clone()]);
        select.from = Some(From::aliased(RelationRef::Cte("read".into()), alias));
        if filtered {
            select.clauses.push(Clause::Where(vec![Sql::value(
                ValueOp::MovablePredicate,
                [sql!(id, " > 5")],
            )]));
        }
        select.query()
    };
    for (both, expected) in [(true, (true, false)), (false, (false, true))] {
        let output = Query::union(vec![reader("first", true), reader("second", both)], true);
        let (ctes, output) = push_predicates(vec![("read".into(), read.clone().query())], output);
        assert_eq!(
            (
                ctes[0].1.to_string().contains("WHERE"),
                output.to_string().contains("WHERE")
            ),
            expected
        );
    }
}

#[test]
fn identical_lookups_share_one_alias_and_keep_both_values() {
    let mut select = Select::new(vec![
        Sql::column("first", "label"),
        Sql::column("second", "count"),
    ]);
    select.from = Some(From::aliased(RelationRef::Cte("source".into()), "s"));
    for alias in ["first", "second"] {
        select.joins.push(JoinClause::equal(
            RelationRef::Cte("target".into()),
            alias,
            Sql::column("s", "key"),
            "id",
        ));
    }
    let (_, sql) = simplify_sources(Vec::new(), select.query());
    let sql = sql.to_string();
    assert_eq!(sql.matches("LEFT JOIN").count(), 1, "{sql}");
    assert!(sql.contains(r#""first"."label""#), "{sql}");
    assert!(sql.contains(r#""first"."count""#), "{sql}");
}

#[test]
fn projection_and_filter_share_equal_aggregate_output() {
    let sum = sql!("SUM(", Sql::column("row", "quantity"), ")").group_aggregate();
    let mut totals = Select::new(vec![sum.clone().aliased("value"), sum.aliased("filter")]);
    totals.from = Some(From::aliased(RelationRef::Table("sales".into()), "row"));
    let mut select = Select::new(vec![Sql::column("m", "value").aliased("sum")]);
    select.from = Some(From::aliased(RelationRef::Cte("totals".into()), "m"));
    select.clauses.push(Clause::Where(vec![sql!(
        Sql::column("m", "filter"),
        " > 0"
    )]));
    let (ctes, output) = simplify_sources(vec![("totals".into(), totals.query())], select.query());
    let mut requests = HashMap::new();
    let output = output
        .retain_outputs(&Columns::All, &mut requests)
        .to_string();
    let needed = requests.remove("totals").unwrap();
    let totals = ctes[0].1.retain_outputs(&needed, &mut requests);
    assert!(output.contains(r#"WHERE "m"."value" > 0"#), "{output}");
    assert_eq!(totals.to_string().matches("SUM(").count(), 1, "{totals}");
}

pub(super) fn print(ctes: &[(String, Query)], query: &Query) -> Result<String> {
    let (ctes, query) = flat::normalize(ctes, query)?;
    let (ctes, query) = merge_projections(ctes, query);
    let (ctes, query) = simplify_sources(ctes, query);
    let (ctes, query) = remove_constant_join_keys(ctes, query);
    let (ctes, query) = reuse_input_lookup(ctes, query);
    let (ctes, query) = push_predicates(ctes, query);
    let (ctes, query) = combine_grouping_sets(ctes, query);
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
