//! Query nodes and the Snowflake printer. CTEs refer to named relation nodes.
use super::{numbered_name, PhysicalType, Result};
use crate::formula::{Operator, Window};
#[path = "relation/scalar_nodes.rs"]
mod scalar_nodes;
pub(super) use scalar_nodes::{Binary, Call, FormatMask, Literal, NativeOp, Unary};
#[path = "relation/lookup.rs"]
mod lookup;
#[path = "relation/printer.rs"]
mod printer;
#[path = "relation/share.rs"]
mod share;
pub(in crate::sql) use lookup::{hoist_lookups, Lookup, LookupKind};
#[cfg(test)]
pub(super) use printer::indent;
pub(in crate::sql) use share::{finish_select, share_row_expressions, temporal_lookup};

use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};

/// A scalar SQL expression retains its column references until the dialect
/// printer runs. Each node carries the physical result contract of its
/// operation so rewrites work on typed children.
#[derive(Clone, Debug)]
pub(super) struct Sql(pub(super) Arc<Expression>, u64, Properties);

#[derive(Clone, Copy, Debug)]
struct Properties {
    physical: PhysicalType,
    nullable: bool,
    may_raise: bool,
    row_dependent: bool,
    local_failure: bool,
    fallible_lookup: bool,
}

impl PartialEq for Sql {
    fn eq(&self, other: &Self) -> bool {
        self.dag_equal(other).0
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
            if self == other {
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
    FlattenValue,
    Literal(Literal),
    Parameter {
        name: String,
        physical: PhysicalType,
        nullable: bool,
    },
    Native(NativeOp, Vec<Sql>),
    Column(ColumnRef),
    Alias {
        name: String,
        value: Sql,
    },
    AllColumns(String),
    GroupAggregate(Sql),
    Shared(SharedKey, Sql),
    Value(ValueOp, Vec<Sql>),
    /// A column of the row a lookup finds (`relation/lookup.rs`); hoisted
    /// into a join before the select is finished.
    Found(Arc<Lookup>, ColumnRef),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Shape {
    Unit,
    Product { roles: Option<usize>, arity: usize },
    Identity(usize),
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
    WindowResult,
    Product(Shape),
    Identity(usize),
    ShapeMatches(Shape),
    Field {
        position: usize,
        carrier: PhysicalType,
    },
    /// Display reads the identity payload whether its base tag is explicit or implicit.
    IdentityPayload(PhysicalType),
    Variant,
    Case,
    Coalesce,
    /// The first operand is read only when the second holds. Removed when
    /// lookup demand has been collected, before scalar lowering.
    LookupDemand,
    IsNull(bool),
    Equal(bool),
    Boolean {
        and: bool,
    },
    Arithmetic(Operator),
    In,
    IsUnit,
    IsProduct,
    TypeName,
    Display(u8),
    /// Encode the typed carrier (operand 0) using its shared text (operand 1).
    /// Preserve SQL null as JSON null, and numeric/Boolean JSON kinds.
    JsonScalar,
    Decode {
        mask: u16,
        unit: bool,
    },
    DistinctCount,
    Count,
    Window {
        name: Option<Window>,
        arguments: usize,
        partition: usize,
        running: bool,
    },
    Order {
        nulls_last: bool,
    },
    Cast(super::scalar::Cast),
}

#[derive(Clone, Debug)]
pub(super) struct ColumnRef {
    pub(super) relation: String,
    pub(super) name: String,
    pub(super) physical: PhysicalType,
    pub(super) nullable: bool,
}

impl PartialEq for ColumnRef {
    fn eq(&self, other: &Self) -> bool {
        (&self.relation, &self.name) == (&other.relation, &other.name)
    }
}

impl Eq for ColumnRef {}

impl Hash for ColumnRef {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (&self.relation, &self.name).hash(state);
    }
}

impl PartialOrd for ColumnRef {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ColumnRef {
    fn cmp(&self, other: &Self) -> Ordering {
        (&self.relation, &self.name).cmp(&(&other.relation, &other.name))
    }
}

impl ColumnRef {
    pub(super) fn at(&self, relation: &str, name: &str) -> Sql {
        Sql::column(relation, name, self.physical, self.nullable)
    }
}

impl Expression {
    fn row_dependent(&self) -> bool {
        match self {
            Self::Column(_)
            | Self::Found(..)
            | Self::AllColumns(_)
            | Self::FlattenValue
            | Self::GroupAggregate(_)
            | Self::Native(NativeOp::Window { .. }, _)
            | Self::Value(ValueOp::Window { .. }, _) => true,
            Self::Alias { value, .. } | Self::Shared(_, value) => value.2.row_dependent,
            Self::Native(_, values) | Self::Value(_, values) => {
                values.iter().any(Sql::row_dependent)
            }
            Self::Literal(_) | Self::Parameter { .. } => false,
        }
    }

    fn may_raise(&self) -> bool {
        match self {
            Self::Native(op, children) => {
                let own = match op {
                    NativeOp::Cast(cast) => cast.formatted_may_raise(children.len()),
                    _ => op.may_raise(),
                };
                own || children.iter().any(Sql::may_raise)
            }
            Self::Value(op, children) => {
                matches!(op, ValueOp::Arithmetic(_))
                    || matches!(op, ValueOp::Cast(cast) if cast.may_raise())
                    || children.iter().any(Sql::may_raise)
            }
            Self::Alias { value, .. } | Self::Shared(_, value) | Self::GroupAggregate(value) => {
                value.may_raise()
            }
            Self::Found(lookup, _) => lookup.may_raise(),
            Self::Column(_)
            | Self::Literal(_)
            | Self::Parameter { .. }
            | Self::AllColumns(_)
            | Self::FlattenValue => false,
        }
    }

    fn local_failure(&self, row_dependent: bool) -> bool {
        let (own, children) = match self {
            Self::Native(NativeOp::Cast(cast), parts) => {
                (cast.formatted_may_raise(parts.len()), parts)
            }
            Self::Native(op, parts) => (op.may_raise(), parts),
            Self::Value(ValueOp::Cast(_), parts) if parts.len() == 2 => {
                return parts[0].local_failure();
            }
            Self::Value(ValueOp::Cast(cast), parts) => (cast.may_raise(), parts),
            Self::Value(ValueOp::Arithmetic(_), parts) => (true, parts),
            Self::Value(ValueOp::LookupDemand, parts) => return parts[0].local_failure(),
            Self::Value(_, parts) => (false, parts),
            Self::Alias { value, .. } | Self::Shared(_, value) | Self::GroupAggregate(value) => {
                return value.local_failure();
            }
            // Reading a joined column cannot fail. Evaluate its key at the
            // lookup's own site, even when this column is used by another key.
            _ => return false,
        };
        (own && row_dependent) || children.iter().any(Sql::local_failure)
    }

    fn fallible_lookup(&self) -> bool {
        match self {
            Self::Found(lookup, _) => lookup.has_fallible_probe(),
            Self::Alias { value, .. } | Self::Shared(_, value) | Self::GroupAggregate(value) => {
                value.has_fallible_lookup()
            }
            Self::Native(_, parts) | Self::Value(_, parts) => {
                parts.iter().any(Sql::has_fallible_lookup)
            }
            _ => false,
        }
    }

    fn properties(&self) -> (PhysicalType, bool) {
        use PhysicalType as P;
        match self {
            Self::Literal(value) => (value.physical(), false),
            Self::Column(column) | Self::Found(_, column) => (column.physical, column.nullable),
            Self::FlattenValue => (P::Variant, true),
            Self::AllColumns(_) => (P::Variant, false),
            Self::Parameter {
                physical, nullable, ..
            } => (*physical, *nullable),
            Self::Native(op, args) => (op.physical(args), op.nullable(args)),
            Self::Alias { value, .. } | Self::Shared(_, value) | Self::GroupAggregate(value) => {
                (value.physical(), value.nullable())
            }
            Self::Value(op, operands) => op.properties(operands),
        }
    }
}

impl ValueOp {
    fn properties(self, args: &[Sql]) -> (PhysicalType, bool) {
        use PhysicalType as P;
        let any_null = || args.iter().any(Sql::nullable);
        let physical = |value: &Sql| value.physical();
        match self {
            Self::Null => (P::Text, true),
            Self::TypedNull(p) => (p, true),
            Self::Scalar { carrier, nullable } => (carrier, nullable),
            Self::Product(_) => (P::Variant, false),
            Self::Identity(_) => (P::Variant, any_null()),
            Self::ShapeMatches(_) => (P::Bool, false),
            Self::Field { carrier, .. } | Self::IdentityPayload(carrier) => (carrier, true),
            Self::Variant | Self::Decode { .. } => (P::Variant, any_null()),
            Self::Case => {
                let (fallback, arms) = args.split_last().unwrap();
                let results = arms.iter().skip(1).step_by(2).chain([fallback]);
                let kind = results
                    .clone()
                    .filter(|arg| !arg.is_literal_null())
                    .map(physical)
                    .reduce(P::common)
                    .unwrap_or(P::Text);
                (kind, results.into_iter().any(Sql::nullable))
            }
            Self::Coalesce => (
                args.iter()
                    .filter(|arg| !arg.is_literal_null())
                    .map(physical)
                    .reduce(P::common)
                    .unwrap_or(P::Text),
                args.iter().all(Sql::nullable),
            ),
            Self::Equal(_) | Self::Boolean { .. } | Self::In | Self::IsUnit | Self::IsProduct => {
                (P::Bool, any_null())
            }
            Self::IsNull(_) => (P::Bool, false),
            Self::Arithmetic(op) => {
                let binary = NativeOp::Binary {
                    op: Binary::Operator(op),
                    wrapped: true,
                    may_raise: true,
                };
                (binary.physical(args), binary.nullable(args))
            }
            Self::TypeName | Self::Display(_) => (P::Text, any_null()),
            Self::JsonScalar => (P::Text, false),
            Self::Count | Self::DistinctCount => (P::Int, true),
            Self::Order { .. } | Self::WindowResult | Self::LookupDemand => {
                (args[0].physical(), args[0].nullable())
            }
            Self::Window {
                name,
                arguments,
                partition,
                running,
            } => {
                let window = NativeOp::Window {
                    name,
                    arguments,
                    partition,
                    running,
                };
                (window.physical(args), window.nullable(args))
            }
            Self::Cast(cast) => (cast.target(), cast.nullable(args)),
        }
    }
}

/// A shared value is declared by its builder. Constructed values carry their
/// definition as a key; no pass searches arbitrary SQL for common subtrees.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum SharedKey {
    Planned(usize),
    GuardedPlanned(usize, Sql),
    VersionedPlanned(usize, Sql),
    Component(Sql),
}

impl Sql {
    /// Equality walks pairs of DAG nodes, not their expanded trees. The
    /// traversal set is local; hashes reject differences but never prove equality.
    fn dag_equal(&self, other: &Self) -> (bool, usize) {
        if self.1 != other.1 {
            return (false, 0);
        }
        if Arc::ptr_eq(&self.0, &other.0) {
            return (true, 0);
        }
        Self::equal_pairs(vec![(self, other)])
    }

    fn equal_pairs<'a>(mut pending: Vec<(&'a Self, &'a Self)>) -> (bool, usize) {
        let mut seen = HashSet::new();
        while let Some((left, right)) = pending.pop() {
            if left.1 != right.1 {
                return (false, seen.len());
            }
            if Arc::ptr_eq(&left.0, &right.0)
                || !seen.insert((Arc::as_ptr(&left.0), Arc::as_ptr(&right.0)))
            {
                continue;
            }
            crate::interrupt::count_work(crate::interrupt::WorkKind::SqlPairs);
            let equal = match (left.0.as_ref(), right.0.as_ref()) {
                (Expression::Native(a, xs), Expression::Native(b, ys)) => {
                    pending.extend(xs.iter().zip(ys));
                    a == b && xs.len() == ys.len()
                }
                (Expression::Value(a, xs), Expression::Value(b, ys)) => {
                    pending.extend(xs.iter().zip(ys));
                    a == b && xs.len() == ys.len()
                }
                (
                    Expression::Alias { name: a, value: x },
                    Expression::Alias { name: b, value: y },
                ) => {
                    pending.push((x, y));
                    a == b
                }
                (Expression::Shared(a, x), Expression::Shared(b, y)) => {
                    pending.push((x, y));
                    // Constructed keys contain this very definition. Compare
                    // its body once through the DAG worklist, rather than
                    // recursively comparing it again as part of the key.
                    match (a, b) {
                        (SharedKey::Planned(a), SharedKey::Planned(b)) => a == b,
                        (SharedKey::GuardedPlanned(a, x), SharedKey::GuardedPlanned(b, y))
                        | (SharedKey::VersionedPlanned(a, x), SharedKey::VersionedPlanned(b, y)) => {
                            pending.push((x, y));
                            a == b
                        }
                        (SharedKey::Component(_), SharedKey::Component(_)) => true,
                        _ => false,
                    }
                }
                (Expression::GroupAggregate(x), Expression::GroupAggregate(y)) => {
                    pending.push((x, y));
                    true
                }
                (Expression::Found(a, x), Expression::Found(b, y)) => {
                    x == y && a.compare_probes(b, &mut pending)
                }
                _ => left.0 == right.0,
            };
            if !equal {
                return (false, seen.len());
            }
        }
        (true, seen.len())
    }

    fn new(expression: Expression) -> Self {
        let mut hash = DefaultHasher::new();
        expression.hash(&mut hash);
        let (physical, nullable) = expression.properties();
        let row_dependent = expression.row_dependent();
        let properties = Properties {
            physical,
            nullable,
            may_raise: expression.may_raise(),
            row_dependent,
            local_failure: expression.local_failure(row_dependent),
            fallible_lookup: expression.fallible_lookup(),
        };
        Self(Arc::new(expression), hash.finish(), properties)
    }

    pub(super) fn physical(&self) -> PhysicalType {
        self.2.physical
    }

    pub(super) fn may_raise(&self) -> bool {
        self.2.may_raise
    }

    pub(super) fn row_dependent(&self) -> bool {
        self.2.row_dependent
    }

    pub(super) fn local_failure(&self) -> bool {
        self.2.local_failure
    }

    pub(super) fn has_fallible_lookup(&self) -> bool {
        self.2.fallible_lookup
    }

    /// Failures of operations on this row or of probes that this value reads.
    /// A failing expression made only of literals is independent of the row.
    pub(super) fn row_may_raise(&self) -> bool {
        self.local_failure() || self.has_fallible_lookup()
    }

    pub(super) fn nullable(&self) -> bool {
        self.2.nullable
    }

    pub(super) fn native(operation: NativeOp, operands: impl IntoIterator<Item = Self>) -> Self {
        if let NativeOp::Predicates { and, wrapped } = operation {
            return Self::predicates(and, wrapped, operands);
        }
        Self::new(Expression::Native(
            operation,
            operands.into_iter().collect(),
        ))
    }

    pub(super) fn literal(literal: Literal) -> Self {
        Self::new(Expression::Literal(literal))
    }

    pub(super) fn int(value: impl Into<i128>) -> Self {
        Self::literal(Literal::Integer(value.into()))
    }

    pub(super) fn decimal(value: f64) -> Self {
        Self::literal(Literal::Decimal(value.to_bits()))
    }

    pub(super) fn bool(value: bool) -> Self {
        Self::literal(Literal::Boolean(value))
    }

    pub(super) fn text(value: impl Into<String>) -> Self {
        Self::literal(Literal::Text(value.into()))
    }

    pub(super) fn parameter(name: &str, physical: PhysicalType, nullable: bool) -> Self {
        Self::new(Expression::Parameter {
            name: name.to_owned(),
            physical,
            nullable,
        })
    }

    pub(super) fn constant(&self) -> Option<&Literal> {
        match self.0.as_ref() {
            Expression::Value(ValueOp::Scalar { .. }, operands) => operands[0].constant(),
            Expression::Literal(literal) => Some(literal),
            _ => None,
        }
    }

    pub(super) fn constant_bool(&self) -> Option<bool> {
        match self.constant()? {
            Literal::Boolean(value) => Some(*value),
            _ => None,
        }
    }

    pub(super) fn call(function: Call, args: impl IntoIterator<Item = Self>) -> Self {
        Self::native(NativeOp::Call(function), args)
    }

    pub(super) fn binary(
        op: Operator,
        left: impl Into<Self>,
        right: impl Into<Self>,
        wrapped: bool,
    ) -> Self {
        Self::native(
            NativeOp::Binary {
                op: Binary::Operator(op),
                wrapped,
                may_raise: matches!(
                    op,
                    Operator::Add
                        | Operator::Subtract
                        | Operator::Multiply
                        | Operator::Divide
                        | Operator::Modulo
                ),
            },
            [left.into(), right.into()],
        )
    }

    /// Internal formatting arithmetic is bounded by the coefficient length
    /// and exponent range of the SQL numeric carrier, so it cannot overflow.
    pub(super) fn bounded_binary(
        op: Operator,
        left: impl Into<Self>,
        right: impl Into<Self>,
    ) -> Self {
        Self::native(
            NativeOp::Binary {
                op: Binary::Operator(op),
                wrapped: false,
                may_raise: false,
            },
            [left.into(), right.into()],
        )
    }

    pub(super) fn compare(
        op: Binary,
        left: impl Into<Self>,
        right: impl Into<Self>,
        wrapped: bool,
    ) -> Self {
        Self::native(
            NativeOp::Binary {
                op,
                wrapped,
                may_raise: false,
            },
            [left.into(), right.into()],
        )
    }

    pub(super) fn unary(op: Unary, operand: impl Into<Self>, wrapped: bool) -> Self {
        Self::native(NativeOp::Unary { op, wrapped }, [operand.into()])
    }

    pub(super) fn predicates(
        and: bool,
        wrapped: bool,
        operands: impl IntoIterator<Item = Self>,
    ) -> Self {
        let operands = Self::predicate_terms(and, operands);
        match operands.as_slice() {
            [] => Self::bool(and),
            [operand] => operand.clone(),
            _ => Self::new(Expression::Native(NativeOp::Predicates { and, wrapped }, operands)),
        }
    }

    pub(super) fn predicate_terms(
        and: bool,
        operands: impl IntoIterator<Item = Self>,
    ) -> Vec<Self> {
        let mut active = Vec::new();
        let mut seen = HashSet::new();
        for value in operands {
            let children = match value.0.as_ref() {
                Expression::Native(NativeOp::Predicates { and: same, .. }, parts) if *same == and => parts.as_slice(),
                _ => std::slice::from_ref(&value),
            };
            for term in children {
                match term.constant_bool() {
                    Some(value) if value != and => return vec![Self::bool(value)],
                    Some(_) => {}
                    None if seen.insert(term.clone()) => active.push(term.clone()),
                    None => {}
                }
            }
        }
        active
    }

    pub(super) fn in_list(
        value: impl Into<Self>,
        candidates: impl IntoIterator<Item = Self>,
        wrapped: bool,
    ) -> Self {
        Self::native(
            NativeOp::In { wrapped },
            [value.into()].into_iter().chain(candidates),
        )
    }

    pub(super) fn native_case(
        base: Option<Self>,
        arms: impl IntoIterator<Item = (Self, Self)>,
        mut fallback: Option<Self>,
    ) -> Self {
        let mut kept = Vec::new();
        for (when, then) in arms {
            if base.is_none() {
                match when.constant_bool() {
                    Some(false) => continue,
                    Some(true) => {
                        fallback = Some(then);
                        break;
                    }
                    None if when.is_literal_null() => continue,
                    None => {}
                }
            }
            kept.push((when, then));
        }
        if kept.is_empty() {
            return fallback.unwrap_or_else(Self::null);
        }
        Self::native(
            NativeOp::Case {
                simple: base.is_some(),
                fallback: fallback.is_some(),
            },
            base.into_iter()
                .chain(kept.into_iter().flat_map(|(when, then)| [when, then]))
                .chain(fallback),
        )
    }

    pub(super) fn window(
        name: Option<Window>,
        args: Vec<Self>,
        partition: Vec<Self>,
        order: Vec<Self>,
        running: bool,
    ) -> Self {
        Self::value(
            ValueOp::Window {
                name,
                arguments: args.len(),
                partition: partition.len(),
                running,
            },
            args.into_iter().chain(partition).chain(order),
        )
    }

    pub(super) fn value(operation: ValueOp, operands: impl IntoIterator<Item = Self>) -> Self {
        let mut operands = operands.into_iter().collect::<Vec<_>>();
        if matches!(operation, ValueOp::JsonScalar | ValueOp::Display(_))
            && matches!(
                operands[0].physical(),
                PhysicalType::Decimal
                    | PhysicalType::Double
                    | PhysicalType::Bool
                    | PhysicalType::Variant
            )
        {
            operands[0] = operands[0].clone().component(None);
        }
        Self::new(Expression::Value(operation, operands))
    }

    pub(super) fn null() -> Self {
        Self::value(ValueOp::Null, [])
    }

    pub(super) fn product(values: impl IntoIterator<Item = Self>) -> Self {
        let values = values.into_iter().collect::<Vec<_>>();
        Self::value(
            ValueOp::Product(Shape::Product {
                roles: None,
                arity: values.len(),
            }),
            values,
        )
    }

    /// A missing input makes this scalar absent too. Tuple constructors
    /// deliberately do not satisfy this property: null components form a fact.
    pub(super) fn nulls_with(&self, input: &Self) -> bool {
        if self == input {
            return true;
        }
        match self.0.as_ref() {
            Expression::Shared(_, value) | Expression::Alias { value, .. } => {
                value.nulls_with(input)
            }
            Expression::Value(ValueOp::Scalar { .. } | ValueOp::Cast(_), parts)
            | Expression::Native(NativeOp::Cast(_), parts) => parts[0].nulls_with(input),
            _ => false,
        }
    }

    pub(super) fn case(branches: impl IntoIterator<Item = (Self, Self)>, fallback: Self) -> Self {
        fn carrier(value: &Sql) -> &Sql {
            match value.0.as_ref() {
                Expression::Shared(_, value) => carrier(value),
                Expression::Value(ValueOp::Scalar { .. }, parts) => carrier(&parts[0]),
                _ => value,
            }
        }
        let branches = branches.into_iter().collect::<Vec<_>>();
        if branches.iter().all(|(_, value)| value == &fallback) {
            return fallback;
        }
        // Restricting a scalar by its own presence leaves that scalar.
        // Composite identities still need their separate row witness.
        if fallback.is_literal_null() {
            if let [(when, then)] = branches.as_slice() {
                if let Expression::Value(ValueOp::IsNull(true), parts) = carrier(when).0.as_ref() {
                    if carrier(&parts[0]) == carrier(then) {
                        return then.clone();
                    }
                }
            }
        }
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

    /// A column carrying a logical fact or product through the existing plan.
    /// Physical lowering replaces it with its typed leaves.
    pub(super) fn logical_column(relation: &str, name: &str) -> Self {
        Self::column(relation, name, PhysicalType::Variant, true)
    }

    pub(super) fn column(
        relation: &str,
        name: &str,
        physical: PhysicalType,
        nullable: bool,
    ) -> Self {
        Self::new(Expression::Column(ColumnRef {
            relation: relation.into(),
            name: name.into(),
            physical,
            nullable,
        }))
    }

    pub(super) fn column_like(relation: &str, name: &str, source: &Self) -> Self {
        Self::column(relation, name, source.physical(), source.nullable())
    }

    pub(super) fn aliased(self, name: &str) -> Self {
        Self::new(Expression::Alias {
            name: name.into(),
            value: self,
        })
    }

    pub(super) fn shared(self, key: usize) -> Self {
        self.marked(SharedKey::Planned(key))
    }

    pub(super) fn marked(self, key: SharedKey) -> Self {
        let key = match key {
            SharedKey::Component(_) => SharedKey::Component(self.clone()),
            key => key,
        };
        Self::new(Expression::Shared(key, self))
    }

    pub(super) fn component(self, guard: Option<&Sql>) -> Self {
        if guard.is_none()
            && matches!(
                self.0.as_ref(),
                Expression::Shared(SharedKey::Component(_), _)
            )
        {
            return self;
        }
        if self.as_column().is_some() || self.constant().is_some() || self.is_literal_null() {
            return self;
        }
        if !self.row_dependent() {
            return self;
        }
        let value = match guard {
            Some(guard) => Self::case([(guard.clone(), self)], Self::null()),
            None => self,
        };
        value.clone().marked(SharedKey::Component(value))
    }

    /// Repeated computations that are needed for every result of this
    /// expression. A guarded arm alone does not establish that property.
    pub(super) fn required_shared(
        &self,
        memo: &mut HashMap<Sql, HashSet<SharedKey>>,
        assumed: Option<&Sql>,
    ) -> HashSet<SharedKey> {
        if let Some(required) = memo.get(self) {
            return required.clone();
        }
        let required = match self.0.as_ref() {
            Expression::Shared(key, value) => {
                let mut required = value.required_shared(memo, assumed);
                required.insert(key.clone());
                required
            }
            Expression::Alias { value, .. } | Expression::GroupAggregate(value) => {
                value.required_shared(memo, assumed)
            }
            Expression::Value(ValueOp::Scalar { .. }, parts) => parts[0].required_shared(memo, assumed),
            // A scalar cast reads its scalar input. Composite casts may select
            // only a shape, so they do not establish payload demand here.
            Expression::Value(ValueOp::Cast(_), parts)
                if parts[0].physical() != PhysicalType::Variant =>
            {
                parts[0].required_shared(memo, assumed)
            }
            // The caller already proved this selecting condition on the
            // rows of this evaluation site. A nested choice with the same
            // guard also needs its selected value there.
            Expression::Value(ValueOp::Case, parts)
                if parts.len() == 3 && Some(&parts[0]) == assumed && parts[2].is_literal_null() =>
            {
                parts[1].required_shared(memo, assumed)
            }
            Expression::Value(ValueOp::Case, parts) => {
                let mut common = parts.last().unwrap().required_shared(memo, assumed);
                for arm in parts.chunks_exact(2) {
                    let in_arm = arm[1].required_shared(memo, assumed);
                    common.retain(|key| in_arm.contains(key));
                }
                if parts.len() > 1 {
                    common.extend(parts[0].required_shared(memo, assumed));
                }
                common
            }
            Expression::Value(ValueOp::Arithmetic(_), parts) => {
                let fixed = |value: &Sql| {
                    matches!(
                        value.constant(),
                        Some(Literal::Integer(_) | Literal::Decimal(_))
                    )
                };
                let mut left = parts[0].required_shared(memo, assumed);
                let right = parts[1].required_shared(memo, assumed);
                if fixed(&parts[0]) || fixed(&parts[1]) {
                    left.extend(right);
                } else {
                    left.retain(|key| right.contains(key));
                }
                left
            }
            Expression::Native(NativeOp::Case { simple, fallback }, parts) => {
                let offset = usize::from(*simple);
                let mut common = if *fallback {
                    parts.last().unwrap().required_shared(memo, assumed)
                } else {
                    HashSet::new()
                };
                for arm in parts[offset..].chunks_exact(2) {
                    let keys = arm[1].required_shared(memo, assumed);
                    common.retain(|key| keys.contains(key));
                }
                common.extend(parts[0].required_shared(memo, assumed));
                common
            }
            // The first operand is always evaluated; later operands are guarded
            // by preceding nulls and do not establish unconditional demand.
            Expression::Native(NativeOp::Coalesce, parts)
            | Expression::Value(ValueOp::Coalesce, parts) => parts[0].required_shared(memo, assumed),
            Expression::Native(_, parts) => parts
                .iter()
                .flat_map(|part| part.required_shared(memo, assumed))
                .collect(),
            _ => HashSet::new(),
        };
        memo.insert(self.clone(), required.clone());
        required
    }

    pub(super) fn visit_shared(
        &self,
        seen: &mut HashSet<*const Expression>,
        visit: &mut impl FnMut(SharedKey, &Sql),
    ) {
        if !seen.insert(Arc::as_ptr(&self.0)) {
            if let Expression::Shared(key, value) = self.0.as_ref() {
                visit(key.clone(), value);
            }
            return;
        }
        match self.0.as_ref() {
            Expression::Alias { value, .. } | Expression::GroupAggregate(value) => {
                value.visit_shared(seen, visit);
            }
            Expression::Shared(key, value) => {
                value.visit_shared(seen, visit);
                visit(key.clone(), value);
            }
            Expression::Value(_, values) | Expression::Native(_, values) => {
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

    pub(super) fn replace_shared(&self, replace: &impl Fn(SharedKey) -> Option<Sql>) -> Self {
        fn visit(
            sql: &Sql,
            replace: &impl Fn(SharedKey) -> Option<Sql>,
            memo: &mut HashMap<*const Expression, Sql>,
        ) -> Sql {
            let node = Arc::as_ptr(&sql.0);
            if let Some(known) = memo.get(&node) {
                return known.clone();
            }
            let value = match sql.0.as_ref() {
                Expression::Shared(key, value) => replace(key.clone())
                    .unwrap_or_else(|| visit(value, replace, memo).marked(key.clone())),
                Expression::Alias { name, value } => visit(value, replace, memo).aliased(name),
                Expression::GroupAggregate(value) => visit(value, replace, memo).group_aggregate(),
                Expression::Native(op, values) => {
                    Sql::native(*op, values.iter().map(|value| visit(value, replace, memo)))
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

    pub(super) fn contains_window(&self) -> bool {
        self.contains(|expression| {
            matches!(expression, Expression::Value(ValueOp::WindowResult, _))
        })
    }

    pub(super) fn contains(&self, predicate: impl Fn(&Expression) -> bool) -> bool {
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
                Expression::Value(_, parts) | Expression::Native(_, parts) => pending.extend(parts),
                _ => {}
            }
        }
        false
    }

    pub(super) fn is_untyped_null(&self) -> bool {
        match self.0.as_ref() {
            Expression::Value(ValueOp::Scalar { .. }, operands) => operands[0].is_untyped_null(),
            Expression::Value(ValueOp::Null, _) => true,
            _ => false,
        }
    }

    pub(super) fn is_literal_null(&self) -> bool {
        self.is_untyped_null()
            || matches!(self.0.as_ref(), Expression::Value(ValueOp::TypedNull(_), _))
    }

    pub(super) fn is_nonnull_literal(&self) -> bool {
        self.constant().is_some()
    }

    fn static_term(&self) -> bool {
        self.is_nonnull_literal() || self.is_literal_null()
    }

    pub(super) fn flatten_value() -> Self {
        Self::new(Expression::FlattenValue)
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
                Expression::FlattenValue
                | Expression::AllColumns(_)
                | Expression::Literal(_)
                | Expression::Parameter { .. } => {}
                Expression::Column(column) => visit(column),
                // The keys of a lookup read columns of the select.
                Expression::Found(lookup, _) => {
                    lookup.visit_probes(&mut |probe| walk(probe, visit, seen))
                }
                Expression::Alias { value, .. }
                | Expression::GroupAggregate(value)
                | Expression::Shared(_, value) => walk(value, visit, seen),
                Expression::Value(_, parts) | Expression::Native(_, parts) => {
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
                Expression::FlattenValue
                | Expression::AllColumns(_)
                | Expression::Literal(_)
                | Expression::Parameter { .. } => None,
                Expression::Alias { name, value } => {
                    rewrite(value, map, memo).map(|value| value.aliased(name))
                }
                Expression::Shared(key, value) => {
                    rewrite(value, map, memo).map(|value| value.marked(key.clone()))
                }
                Expression::GroupAggregate(value) => {
                    rewrite(value, map, memo).map(Sql::group_aggregate)
                }
                Expression::Column(column) => map(column),
                Expression::Found(lookup, column) => {
                    let mut changed = false;
                    let lookup = lookup.map_probes(&mut |probe| match rewrite(probe, map, memo) {
                        Some(replacement) => {
                            changed = true;
                            replacement
                        }
                        None => probe.clone(),
                    });
                    changed.then(|| Sql::new(Expression::Found(lookup, column.clone())))
                }
                Expression::Value(_, parts) | Expression::Native(_, parts) => {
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
                            Expression::Native(op, _) => Sql::native(*op, parts),
                            _ => unreachable!(),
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

impl std::convert::From<&Sql> for Sql {
    fn from(value: &Sql) -> Self {
        value.clone()
    }
}

#[path = "flat.rs"]
mod flat;

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct Guard {
    pub(super) outer: Option<Arc<Guard>>,
    pub(super) test: GuardTest,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum GuardTest {
    Branch { when: Sql, selected: bool },
    Condition(Sql),
}

impl Guard {
    pub(super) fn condition(&self) -> Sql {
        let test = match &self.test {
            GuardTest::Branch { when, selected } => {
                // A null condition does not select the branch.
                let test = if when.nullable() {
                    Sql::value(
                        ValueOp::Coalesce,
                        [when.clone(), Sql::bool(false).typed(PhysicalType::Bool)],
                    )
                } else {
                    when.clone()
                };
                if *selected {
                    test
                } else {
                    Sql::unary(Unary::Not, test, false)
                }
            }
            GuardTest::Condition(condition) => condition.clone(),
        };
        if let Some(outer) = &self.outer {
            Sql::case(
                [(outer.condition(), test)],
                Sql::bool(false).typed(PhysicalType::Bool),
            )
            .component(None)
        } else {
            test
        }
    }
}

#[derive(Clone, Debug, PartialOrd, Ord)]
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

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Node {
    Select(Select),
    Union { inputs: Vec<Query>, all: bool },
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum RelationRef {
    Cte(String),
    Table(String),
    Flatten(Sql),
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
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

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct JoinKey {
    pub(super) probe: Sql,
    pub(super) column: String,
    pub(super) null_safe: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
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
                            physical: key.probe.physical(),
                            nullable: key.null_safe,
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

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Clause {
    Where(Vec<Sql>),
    Group(Vec<Sql>),
    GroupingSets { keys: Vec<Sql>, sizes: Vec<usize> },
    Order(Vec<Sql>),
    Limit(u64),
}

impl Clause {
    pub(super) fn expressions(&self) -> &[Sql] {
        match self {
            Self::Where(parts)
            | Self::Group(parts)
            | Self::Order(parts)
            | Self::GroupingSets { keys: parts, .. } => parts,
            Self::Limit(_) => &[],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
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
                | Clause::Order(parts)
                | Clause::GroupingSets { keys: parts, .. } => parts.iter_mut().for_each(&mut visit),
                Clause::Limit(_) => {}
            }
        }
        for join in &mut self.joins {
            join.expressions_mut(&mut visit);
        }
    }

    /// Predicates of this input population that are available before the next
    /// joins. Probe stages must observe the same population as their readers.
    pub(super) fn take_input_conditions(
        &mut self,
        in_scope: &impl Fn(&ColumnRef) -> bool,
    ) -> Vec<Sql> {
        let mut moved = Vec::new();
        for clause in &mut self.clauses {
            if let Clause::Where(predicates) = clause {
                predicates.retain(|predicate| {
                    let mut available = !predicate.contains_window();
                    predicate.visit_columns(&mut |column| available &= in_scope(column));
                    if available {
                        moved.push(predicate.clone());
                    }
                    !available
                });
            }
        }
        self.clauses
            .retain(|clause| !matches!(clause, Clause::Where(terms) if terms.is_empty()));
        moved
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
    /// Forward a named scan projection through a different alias. Later
    /// stages can change the input alias and carry these columns by name.
    pub(super) fn forward_projection(&self, alias: &str) -> Result<Vec<Sql>> {
        let Node::Select(select) = self.0.as_ref() else {
            return Err(crate::CoreError::Internal(
                "expected a single scan projection".into(),
            ));
        };
        select
            .projection
            .iter()
            .map(|value| {
                let name = value.output_name().ok_or_else(|| {
                    crate::CoreError::Internal("scan projection has an unnamed column".into())
                })?;
                Ok(Sql::column_like(alias, name, value))
            })
            .collect()
    }

    pub(super) fn rewrite_selects(&self, rewrite: &mut impl FnMut(Select) -> Self) -> Self {
        match self.try_rewrite_selects(&mut |select| Ok::<_, std::convert::Infallible>(rewrite(select))) {
            Ok(query) => query,
            Err(never) => match never {},
        }
    }

    pub(super) fn try_rewrite_selects<E>(
        &self,
        rewrite: &mut impl FnMut(Select) -> std::result::Result<Self, E>,
    ) -> std::result::Result<Self, E> {
        match self.0.as_ref() {
            Node::Select(select) => rewrite(select.clone()),
            Node::Union { inputs, all } => Ok(Self::union(
                inputs
                    .iter()
                    .map(|query| query.try_rewrite_selects(rewrite))
                    .collect::<std::result::Result<_, E>>()?,
                *all,
            )),
        }
    }

    fn new(node: Node) -> Self {
        let mut hash = DefaultHasher::new();
        node.hash(&mut hash);
        Self(Arc::new(node), hash.finish())
    }

    /// The query with every select rewritten by `map`.
    pub(super) fn map_selects(&self, map: &mut dyn FnMut(Select) -> Select) -> Self {
        self.rewrite_selects(&mut |select| map(select).query())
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
                        if keys.is_empty() || keys.iter().any(|key| {
                            !key.probe.as_column().is_some_and(|column| {
                                scope.contains(column.relation.as_str())
                            })
                        }) {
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
                            select.projection.push(Sql::int(1).aliased("__row"));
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
                column.at(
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
                            !(equal && (key.null_safe || constant.is_nonnull_literal()))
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
                        && (key.null_safe || !value.nullable())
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
                        .then(|| reference.at(&alias, &reference.name))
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

fn rename_input_columns(query: &Query, aliases: &HashMap<String, HashMap<String, String>>) -> Query {
    if aliases.is_empty() {
        return query.clone();
    }
    query.map_selects(&mut |mut select| {
        let inputs = select
            .from
            .iter()
            .chain(select.joins.iter().map(JoinClause::target))
            .filter_map(|from| {
                let RelationRef::Cte(name) = &from.relation else {
                    return None;
                };
                Some((
                    from.alias.as_deref().unwrap_or(name).to_owned(),
                    aliases.get(name)?,
                ))
            })
            .collect::<HashMap<_, _>>();
        if inputs.is_empty() {
            return select;
        }
        select.expressions_mut(|value| {
            value.map_columns(&|column| {
                inputs
                    .get(&column.relation)?
                    .get(&column.name)
                    .map(|name| column.at(&column.relation, name))
            })
        });
        for join in &mut select.joins {
            let names = join.alias().and_then(|alias| inputs.get(alias));
            if let Some(names) = names {
                for key in join.equality_keys() {
                    if let Some(name) = names.get(&key.column) {
                        key.column = name.clone();
                    }
                }
            }
        }
        select
    })
}

/// Both CTEs have already been laid out. A common FROM/join/filter/grain
/// can compute the union of their projections without changing the rows.
fn merge_projections(ctes: Vec<(String, Query)>, query: Query) -> (Vec<(String, Query)>, Query) {
    let mut aliases = HashMap::<String, RelationRef>::new();
    let mut columns = HashMap::new();
    let mut skeletons = HashMap::<Query, Vec<usize>>::new();
    let mut result = Vec::<(String, Query)>::new();
    for (name, input) in ctes {
        let input = rename_input_columns(&input, &columns)
            .map_ctes(&|name| aliases.get(name).cloned());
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
            skeleton.projection.push(Sql::text("aggregate"));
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
                // The same lookup population can carry different visible
                // columns at different levels. Reuse an existing superset
                // even when a carried value received a different name.
                let by_value = old.projection.iter().filter_map(|field| match field.0.as_ref() {
                    Expression::Alias { name, value } => Some(((value, value.physical()), name)),
                    _ => None,
                }).collect::<HashMap<_, _>>();
                let renamed = select.projection.iter().map(|field| match field.0.as_ref() {
                    Expression::Alias { name, value } => by_value
                        .get(&(value, value.physical()))
                        .map(|previous| (name.clone(), (*previous).clone())),
                    _ => None,
                }).collect::<Option<HashMap<_, _>>>()?;
                return Some((*index, old.clone().query(), renamed));
            }
            let mut merged = old.clone();
            merged.projection.extend(
                select
                    .projection
                    .iter()
                    .filter(|value| !existing.contains_key(value.output_name().unwrap()))
                    .cloned(),
            );
            Some((*index, merged.query(), HashMap::new()))
        });
        if let Some((index, merged, renamed)) = merge {
            if !renamed.is_empty() {
                columns.insert(name.clone(), renamed);
            }
            aliases.insert(name, RelationRef::Cte(result[index].0.clone()));
            result[index].1 = merged;
        } else {
            candidates.push(result.len());
            result.push((name, input));
        }
    }
    (result, rename_input_columns(&query, &columns).map_ctes(&|name| aliases.get(name).cloned()))
}

/// Equal physical columns of one relation have one name. Composite lowering
/// can expose the same reference/window component through several logical
/// tuple columns; consumers must see the same key before lookup sharing.
fn share_projection_columns(
    ctes: Vec<(String, Query)>,
    output: Query,
) -> (Vec<(String, Query)>, Query) {
    let mut aliases = HashMap::<String, HashMap<String, String>>::new();
    let mut result = Vec::new();
    for (name, query) in ctes {
        let query = rename_input_columns(&query, &aliases);
        let query = match query.0.as_ref() {
            Node::Select(select) if !select.distinct => {
                let mut select = select.clone();
                let mut seen = HashMap::<(Sql, PhysicalType), String>::new();
                let mut renamed = HashMap::new();
                select.projection.retain(|column| {
                    let Expression::Alias { name, value } = column.0.as_ref() else {
                        return true;
                    };
                    if let Some(previous) = seen.get(&(value.clone(), value.physical())) {
                        renamed.insert(name.clone(), previous.clone());
                        false
                    } else {
                        seen.insert((value.clone(), value.physical()), name.clone());
                        true
                    }
                });
                if !renamed.is_empty() {
                    aliases.insert(name.clone(), renamed);
                }
                select.query()
            }
            _ => query,
        };
        result.push((name, query));
    }
    (result, rename_input_columns(&output, &aliases))
}

/// `select` with the relations it reads renamed by position.
fn canonical_aliases(select: &Select) -> Select {
    let mut select = select.clone();
    let mut names = HashMap::<String, String>::new();
    if let Some(alias) = select.from.as_mut().and_then(|from| from.alias.as_mut()) {
        names.insert(alias.clone(), "__level_input_0".into());
        *alias = "__level_input_0".into();
    }
    for (index, join) in select.joins.iter_mut().enumerate() {
        let (JoinClause::Cross(target)
        | JoinClause::Equal { target, .. }
        | JoinClause::Temporal { target, .. }) = join;
        if let Some(alias) = target.alias.as_mut() {
            let name = format!("__level_input_{}", index + 1);
            names.insert(alias.clone(), name.clone());
            *alias = name;
        }
    }
    select.expressions_mut(|value| {
        value.map_columns(&|column| {
            names
                .get(&column.relation)
                .map(|name| column.at(name, &column.name))
        })
    });
    select
}

fn grouping_input(select: &Select, inputs: &HashMap<&str, &Select>) -> Select {
    let mut select = select.clone();
    while select.joins.is_empty() {
        let Some(From {
            relation: RelationRef::Cte(name),
            alias: Some(alias),
        }) = &select.from
        else {
            break;
        };
        let Some(input) = inputs.get(name.as_str()) else {
            break;
        };
        let Some(From {
            relation: RelationRef::Cte(_),
            alias: Some(input_alias),
        }) = &input.from
        else {
            break;
        };
        // Reopening a projection also exposes its existing lookup when
        // all of its output fields can be mapped to the same input.
        if input.joins.iter().any(|join| join.alias() == Some(alias)) {
            break;
        }
        let mut columns = HashMap::new();
        for field in &input.projection {
            let Some(name) = field.output_name() else {
                break;
            };
            let mut value = match field.0.as_ref() {
                Expression::Alias { value, .. } => value.clone(),
                _ => field.clone(),
            };
            value.map_columns(&|column| {
                (column.relation == *input_alias).then(|| column.at(alias, &column.name))
            });
            columns.insert(name, value);
        }
        if columns.len() != input.projection.len() {
            break;
        }
        let alias = alias.clone();
        select.from.as_mut().unwrap().relation = input.from.as_ref().unwrap().relation.clone();
        select.expressions_mut(|value| {
            *value = value.rewrite(&mut |node| {
                let column = node.as_column()?;
                (column.relation == alias)
                    .then(|| columns.get(column.name.as_str()).cloned())
                    .flatten()
            });
        });
        select.joins = input.joins.clone();
        for join in &mut select.joins {
            join.expressions_mut(&mut |value| {
                value.map_columns(&|column| {
                    (column.relation == *input_alias).then(|| column.at(&alias, &column.name))
                });
            });
        }
    }
    // A named projection can hide the value from scalar lowering when
    // it lowers IS [NOT] NULL. After reopening the projection, use the
    // same presence rule as on the level that uses the value directly.
    select.expressions_mut(|expression| {
        *expression = expression.rewrite_local(&mut |_, value| match value.0.as_ref() {
                Expression::Native(NativeOp::IsNull { negated, .. }, parts) => {
                    Some(flat::null_test(&parts[0], *negated))
                }
                _ => None,
            });
    });
    select.clauses.retain_mut(|clause| {
        let Clause::Where(terms) = clause else {
            return true;
        };
        // Reopening a total key can turn its presence check into TRUE.
        // Remove it before comparing the populations of different levels.
        *terms = Sql::predicate_terms(true, std::mem::take(terms));
        !terms.is_empty()
    });
    canonical_aliases(&select)
}

/// One population of observations before grouping. The relation and its
/// joins determine fact identity and multiplicity. Normalized predicates
/// determine which of those facts reach the grouping. The projection and
/// the level's grouping keys do not participate in this identity.
#[derive(PartialEq, Eq, Hash)]
struct GroupingPopulation {
    relation: From,
    joins: Vec<JoinClause>,
    restrictions: BTreeSet<Sql>,
}

impl GroupingPopulation {
    fn of(input: &Select) -> Option<Self> {
        let relation = input.from.clone()?;
        let restrictions = input.clauses.iter().flat_map(|clause| match clause {
            Clause::Where(terms) => terms.as_slice(),
            _ => &[],
        }).cloned().collect();
        Some(Self { relation, joins: input.joins.clone(), restrictions })
    }

    fn select(self) -> Select {
        let mut select = Select::new(Vec::new());
        select.from = Some(self.relation);
        select.joins = self.joins;
        if !self.restrictions.is_empty() {
            select.clauses.push(Clause::Where(self.restrictions.into_iter().collect()));
        }
        select
    }
}

/// Prepare values that must be shared between the population filter,
/// the keys and the projections of a grouping.
fn group_value_stage(
    shared: &mut Select,
    values: &[Sql],
    input_name: &str,
    input_alias: &str,
    field_prefix: &str,
    take_where: bool,
) -> Query {
    let mut columns = BTreeMap::<ColumnRef, String>::new();
    let mut projection = Vec::new();
    shared.expressions_mut(|value| {
        value.visit_columns(&mut |column| {
            let next = columns.len() + 1;
            columns.entry(column.clone()).or_insert_with(|| {
                let name = numbered_name("c", next);
                projection.push(column.at(&column.relation, &column.name).aliased(&name));
                name
            });
        })
    });
    let mut bindings = HashMap::new();
    for (index, key) in values.iter().enumerate() {
        let field = numbered_name(field_prefix, index + 1);
        projection.push(key.clone().aliased(&field));
        bindings.insert(key.clone(), Sql::column_like(input_alias, &field, key));
    }
    let mut input = Select::new(projection);
    input.from = shared.from.take();
    input.joins = std::mem::take(&mut shared.joins);
    if take_where {
        shared.clauses.retain(|clause| {
            if matches!(clause, Clause::Where(_)) {
                input.clauses.push(clause.clone());
                false
            } else {
                true
            }
        });
    }
    shared.expressions_mut(|value| {
        *value = value.rewrite_original(&mut |original, _| bindings.get(original).cloned());
        value.map_columns(&|column| columns.get(column).map(|name| column.at(input_alias, name)));
    });
    shared.from = Some(From::aliased(RelationRef::Cte(input_name.into()), input_alias));
    input.query()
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

    // Levels compare with their relations named by position, so that equal
    // inputs read under different aliases are one input.
    let inputs = ctes
        .iter()
        .filter_map(|(name, query)| {
            let Node::Select(select) = query.0.as_ref() else {
                return None;
            };
            (!select.distinct
                && select.clauses.is_empty()
                && select
                    .projection
                    .iter()
                    .all(|field| !field.contains_window() && !field.contains_group_aggregate()))
            .then_some((name.as_str(), select))
        })
        .collect::<HashMap<_, _>>();
    let canonical = ctes
        .iter()
        .map(|(_, query)| match query.0.as_ref() {
            Node::Select(select)
                if select
                    .clauses
                    .iter()
                    .any(|clause| matches!(clause, Clause::Group(_)))
                    || select.projection.iter().any(Sql::contains_group_aggregate) =>
            {
                Some(grouping_input(select, &inputs))
            }
            Node::Select(_) => None,
            Node::Union { .. } => None,
        })
        .collect::<Vec<_>>();
    let mut candidates = HashMap::<GroupingPopulation, Vec<Level>>::new();
    for (position, select) in canonical.iter().enumerate() {
        let Some(select) = select else {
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
        let aggregates = select.projection.iter().any(Sql::contains_group_aggregate);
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
            None if aggregates => Vec::new(),
            None => continue,
        };
        keys.sort();
        keys.dedup();
        let population = GroupingPopulation::of(select).expect("a grouping has an input");
        candidates
            .entry(population)
            .or_default()
            .push(Level { position, keys });
    }

    let mut before = HashMap::new();
    let mut replacements = HashMap::new();
    for (population, levels) in candidates {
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
        let level_keys = Sql::call(Call::Grouping, all.clone());
        let mut sets = levels
            .iter()
            .map(|level| level.keys.clone())
            .collect::<Vec<_>>();
        sets.sort();
        sets.dedup();
        let start = levels[0].position;
        let name = numbered_name("__typeql_grouping_sets_", start + 1);
        let mut shared = population.select();
        shared
            .projection
            .push(level_keys.clone().aliased("__level"));
        let sizes = sets.iter().map(Vec::len).collect();
        shared.clauses.push(Clause::GroupingSets {
            keys: sets.into_iter().flatten().collect(),
            sizes,
        });
        let mut column_indices = HashMap::<Sql, usize>::new();
        let mut columns = Vec::<(Sql, std::collections::BTreeSet<u64>)>::new();
        let level_count = distinct.len();
        for Level { position, keys } in levels {
            let mut mask = 0u64;
            for key in &all {
                mask = 2 * mask + u64::from(!keys.contains(key));
            }
            let level = canonical[position].as_ref().expect("a level is a select");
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
                    Sql::column_like("levels", &numbered_name("value_", index + 1), value)
                        .aliased(output)
                })
                .collect();
            let mut wrapper = Select::new(projected);
            wrapper.from = Some(From::aliased(RelationRef::Cte(name.clone()), "levels"));
            wrapper.clauses.push(Clause::Where(vec![Sql::binary(
                Operator::Equal,
                Sql::column("levels", "__level", PhysicalType::Int, false),
                Sql::int(mask),
                false,
            )]));
            replacements.insert(position, wrapper.query());
        }
        for (index, (value, masks)) in columns.into_iter().enumerate() {
            // Each consumer reads its own level. A key, aggregate or
            // constant is legal on the other levels as well and the
            // unused column needs no additional level test.
            let value = if masks.len() == level_count
                || matches!(value.0.as_ref(), Expression::GroupAggregate(_))
                || all.contains(&value)
                || (value.static_term() && !value.row_may_raise())
            {
                value
            } else {
                let when = Sql::in_list(&level_keys, masks.into_iter().map(Sql::int), false);
                Sql::native_case(None, [(when, value)], None)
            };
            shared
                .projection
                .push(value.aliased(&numbered_name("value_", index + 1)));
        }
        let mut placed = Vec::new();
        // An input defined by its key (or a field of the key) must test
        // the same guarded value that is used for grouping. Its predicate
        // belongs after that value has been projected.
        let mut presence = Vec::new();
        for clause in &shared.clauses {
            let Clause::Where(terms) = clause else {
                continue;
            };
            for term in terms {
                let Expression::Native(NativeOp::IsNull { negated: true, .. }, parts) =
                    term.0.as_ref()
                else {
                    continue;
                };
                let value = &parts[0];
                if value.as_column().is_some() || presence.contains(value) {
                    continue;
                }
                let mut used = false;
                for key in &all {
                    key.rewrite_local(&mut |node, _| {
                        used |= node == value;
                        None
                    });
                    if used {
                        break;
                    }
                }
                if used {
                    presence.push(value.clone());
                }
            }
        }
        if !presence.is_empty() {
            let input = numbered_name("__typeql_group_values_", start + 1);
            let stage = group_value_stage(
                &mut shared, &presence, &input, "group_values", "value", false,
            );
            placed.push((input, stage));
        }
        // GROUPING, GROUPING SETS and the level projection read the same
        // key columns. Lower each computed key just once.
        let computed = shared.clauses.iter().find_map(|clause| match clause {
            Clause::GroupingSets { keys, .. } => Some(
                keys.iter().filter(|key| key.as_column().is_none())
                    .cloned().collect::<std::collections::BTreeSet<_>>()
                    .into_iter().collect::<Vec<_>>(),
            ),
            _ => None,
        }).unwrap_or_default();
        if !computed.is_empty() {
            let input = numbered_name("__typeql_group_keys_", start + 1);
            let stage = group_value_stage(
                &mut shared, &computed, &input, "group_input", "key", true,
            );
            placed.push((input, stage));
        }
        placed.push((name, shared.query()));
        before.insert(start, placed);
    }

    let mut normalized = Vec::new();
    for (index, (name, query)) in ctes.into_iter().enumerate() {
        normalized.extend(before.remove(&index).unwrap_or_default());
        normalized.push((name, replacements.remove(&index).unwrap_or(query)));
    }
    (normalized, output)
}

pub(super) fn print(ctes: &[(String, Query)], query: &Query) -> Result<String> {
    let (ctes, query) = flat::normalize(ctes, query)?;
    let (ctes, query) = share_projection_columns(ctes, query);
    let (ctes, query) = merge_projections(ctes, query);
    let (ctes, query) = simplify_sources(ctes, query);
    let (ctes, query) = remove_constant_join_keys(ctes, query);
    let (ctes, query) = reuse_input_lookup(ctes, query);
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
    printer::print_query(&normalized, &query)
}

#[cfg(test)]
#[path = "relation/tests.rs"]
mod tests;

#[cfg(test)]
mod equality_tests {
    use super::*;
    #[test]
    fn printing_expanded_nodes_spends_the_plan_budget() {
        let query = Select::new(vec![dag(8).aliased("value")]).query();
        let error =
            crate::interrupt::with_test_plan_budget(16, || printer::print_query(&[], &query))
                .unwrap_err();
        assert!(crate::interrupt::exhausted(&error), "{error}");
    }

    fn dag(depth: usize) -> Sql {
        let mut value = Sql::column("input", "value", PhysicalType::Int, false);
        for _ in 0..depth {
            value = Sql::binary(Operator::Add, value.clone(), value, false);
        }
        value
    }
    #[test]
    fn declared_component_keys_compare_the_definition_once() {
        let build = || {
            let mut value = Sql::column("r", "v", PhysicalType::Text, false);
            for _ in 0..20 {
                value = Sql::binary(Operator::Concat, value.clone(), value, false).component(None);
            }
            value
        };
        let (equal, visited) = build().dag_equal(&build());
        assert!(equal);
        assert!(visited <= 61, "visited {visited} pairs");
    }
    #[test]
    fn shared_guards_and_lookup_probes_use_one_comparison() {
        use crate::interrupt::{WorkCounters, WorkKind};

        let build = |depth| {
            let mut value = Sql::column("r", "v", PhysicalType::Int, false);
            for key in 0..depth {
                let lookup = Lookup::keys(
                    RelationRef::Cte("items".into()),
                    ["id", "other"]
                        .map(|column| JoinKey {
                            probe: value.clone(),
                            column: column.into(),
                            null_safe: false,
                        })
                        .into(),
                    "item",
                );
                let guard = value.is_null(true);
                let found = Sql::found(&lookup, "value", PhysicalType::Int);
                value = found.marked(SharedKey::GuardedPlanned(key, guard));
            }
            value
        };
        for depth in [4, 8] {
            let (left, right) = (build(depth), build(depth));
            let counts = WorkCounters::default();
            let _scope = counts.enter();
            assert!(left == right);
            let visited = counts.count(WorkKind::SqlPairs);
            let maximum = 4 * depth as u64 + 1;
            assert!(visited <= maximum, "depth {depth}: {visited} SQL pairs, limit {maximum}");
        }
    }
    #[test]
    fn independently_built_equal_dags_visit_each_pair_once() {
        let left = dag(40);
        let right = dag(40);
        let (equal, visited) = left.dag_equal(&right);
        assert!(equal);
        assert!(visited <= 41, "visited {visited} pairs");
        assert!(left == right);
        assert!(left.cmp(&right) == Ordering::Equal);
        assert!(left != Sql::int(0));
    }
}
