//! Query nodes and dialect lowering. CTEs refer to named relation nodes.
use super::{numbered_name, PhysicalType, Result};
use crate::formula::{Operator, Window};
#[path = "relation/scalar_nodes.rs"]
mod scalar_nodes;
#[path = "relation/bodies.rs"]
mod bodies;
#[path = "relation/facts.rs"]
mod facts;
mod pairs;
pub(crate) mod cost;
#[path = "relation/names.rs"]
mod names;
#[path = "relation/presence.rs"]
mod presence;
pub(super) use scalar_nodes::{Binary, Call, FormatMask, Literal, NativeOp, Unary};
#[path = "relation/lookup.rs"]
mod lookup;
#[path = "relation/printer.rs"]
mod printer;
#[path = "relation/share.rs"]
mod share;
#[path = "relation/simplify.rs"]
mod simplify;
pub(in crate::sql) use lookup::{hoist_lookups, Lookup, LookupKind};
use names::{readable, remember_hint};
#[cfg(test)]
pub(super) use printer::indent;
pub(in crate::sql) use share::{finish_select, temporal_lookup};

use std::{
    cell::RefCell,
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};

/// A scalar SQL expression retains its column references until the dialect
/// printer runs. Each node carries the physical result contract of its
/// operation so rewrites work on typed children.
#[derive(Clone, Debug)]
pub(super) struct Sql(pub(super) Arc<Expression>, pub(super) SqlId, Properties);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct SqlId {
    // Keep the established deterministic expression order during interning.
    fingerprint: u64,
    ordinal: usize,
}

#[derive(Default)]
struct Interned {
    expressions: HashMap<u64, Vec<Sql>>,
    queries: HashMap<Arc<Node>, usize>,
    next_expression: usize,
}

thread_local! {
    static INTERNED: RefCell<Option<Interned>> = const { RefCell::new(None) };
}

/// All builders and rewrites participating in one compile share the same
/// node identities. On exit, including unwinding, the table is discarded.
pub(super) fn with_interning<T>(compile: impl FnOnce() -> T) -> T {
    struct Restore(Option<Interned>);

    impl Drop for Restore {
        fn drop(&mut self) {
            INTERNED.with_borrow_mut(|current| *current = self.0.take());
        }
    }

    let _restore = Restore(INTERNED.replace(Some(Interned::default())));
    compile()
}

fn intern<T>(f: impl FnOnce(&mut Interned) -> T) -> T {
    INTERNED.with_borrow_mut(|current| {
        // Unit tests can construct standalone SQL without a model compile.
        #[cfg(test)]
        let current = Some(current.get_or_insert_with(Interned::default));
        #[cfg(not(test))]
        let current = current.as_mut();
        f(current.expect("SQL nodes belong to a compilation"))
    })
}

#[derive(Clone, Debug)]
struct Properties {
    physical: PhysicalType,
    nullable: bool,
    row_dependent: bool,
    failure: FailureProfile,
    literal: Option<Arc<Literal>>,
}

#[derive(Clone, Copy, Debug, Default)]
struct FailureProfile {
    any: bool,
    local: bool,
    lookup: bool,
}

impl PartialEq for Sql {
    fn eq(&self, other: &Self) -> bool {
        self.1 == other.1
    }
}

impl Eq for Sql {}

impl Hash for Sql {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.1.fingerprint.hash(state);
    }
}

impl Ord for Sql {
    fn cmp(&self, other: &Self) -> Ordering {
        self.1.cmp(&other.1)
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
    /// Selects the slot plan interned for the logical type at this read.
    TypedLayout(usize),
    Product(Shape),
    Identity(usize),
    ShapeMatches(Shape),
    Field {
        position: usize,
        carrier: PhysicalType,
    },
    /// Read the stored key. A domain-specific reader uses its own carrier;
    /// display can widen keys that share a common scalar representation.
    Role { role: usize, carrier: PhysicalType },
    IdentityPayload { carrier: PhysicalType, exact: bool },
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
    Display { mask: u8, promote_date: bool },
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
    pub(super) literal: Option<Arc<Literal>>,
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
        Sql::column_in_range(relation, name, self.physical, self.nullable, self.literal.clone())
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
            Self::Alias { value, .. } => value.2.row_dependent,
            Self::Native(_, values) | Self::Value(_, values) => {
                values.iter().any(Sql::row_dependent)
            }
            Self::Literal(_) | Self::Parameter { .. } => false,
        }
    }

    /// Classify each operation once. Its callers can ask whether anything
    /// can fail, or whether the failure belongs to these rows or a lookup.
    fn failure(&self, row_dependent: bool) -> FailureProfile {
        let (own, children, local) = match self {
            Self::Native(op, parts) => (op.may_raise(parts), parts.as_slice(), parts.len()),
            Self::Value(op, parts) => {
                let guard = matches!(op, ValueOp::Cast(_) | ValueOp::LookupDemand) && parts.len() == 2;
                (op.may_raise(parts), parts.as_slice(), if guard { 1 } else { parts.len() })
            }
            Self::Alias { value, .. } | Self::GroupAggregate(value) => return value.2.failure,
            Self::Found(lookup, _) => return FailureProfile {
                any: lookup.may_raise(), local: false, lookup: lookup.has_fallible_probe(),
            },
            _ => return FailureProfile::default(),
        };
        let guarded = local != children.len();
        let mut profile = FailureProfile { any: own, local: own && row_dependent && !guarded, lookup: false };
        for (index, child) in children.iter().enumerate() {
            profile.any |= child.2.failure.any;
            profile.lookup |= child.2.failure.lookup;
            profile.local |= index < local && child.2.failure.local;
        }
        profile
    }

    /// Direct literal or a constant carried from a typed column.
    fn known_literal(&self, carrier: PhysicalType) -> Option<Arc<Literal>> {
        let literal = match self {
            Self::Literal(literal) => Some(Arc::new(literal.clone())),
            Self::Column(column) => column.literal.clone(),
            Self::Alias { value, .. } | Self::GroupAggregate(value) => value.2.literal.clone(),
            Self::Value(ValueOp::Scalar { .. }, operands)
            | Self::Native(NativeOp::Parenthesized, operands) => operands[0].2.literal.clone(),
            _ => None,
        };
        literal.filter(|literal| literal.physical() == carrier)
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
            Self::Alias { value, .. } | Self::GroupAggregate(value) => {
                (value.physical(), value.nullable())
            }
            Self::Value(op, operands) => op.properties(operands),
        }
    }
}

impl ValueOp {
    fn may_raise(self, args: &[Sql]) -> bool {
        match self {
            Self::Arithmetic(op) => Binary::Operator(op).may_raise(args),
            Self::Cast(cast) => cast.may_raise(),
            _ => false,
        }
    }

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
            Self::Field { carrier, .. } | Self::Role { carrier, .. } | Self::IdentityPayload { carrier, .. } => (carrier, true),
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
                };
                (binary.physical(args), binary.nullable(args))
            }
            Self::TypeName | Self::Display { .. } => (P::Text, any_null()),
            Self::JsonScalar => (P::Text, false),
            Self::Count | Self::DistinctCount => (P::Int, true),
            Self::Order { .. } | Self::WindowResult | Self::LookupDemand | Self::TypedLayout(_) => {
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

impl Sql {
    fn new(expression: Expression) -> Self {
        crate::interrupt::count_work(crate::interrupt::WorkKind::SqlInternRequests);
        let mut hash = DefaultHasher::new();
        expression.hash(&mut hash);
        if let Expression::Column(ColumnRef { literal: Some(literal), .. }) = &expression {
            literal.hash(&mut hash);
        }
        let fingerprint = hash.finish();
        let (physical, nullable) = expression.properties();
        intern(|table| {
            let entries = table.expressions.entry(fingerprint).or_default();
            if let Some(known) = entries.iter().find(|known| {
                known.physical() == physical
                    && known.nullable() == nullable
                    && match (&expression, known.0.as_ref()) {
                        (Expression::Column(left), Expression::Column(right)) => left.literal == right.literal,
                        _ => true,
                    }
                    && *known.0 == expression
            }) {
                return known.clone();
            }
            crate::interrupt::count_work(crate::interrupt::WorkKind::SqlNodes);
            let row_dependent = expression.row_dependent();
            let properties = Properties {
                physical,
                nullable,
                row_dependent,
                failure: expression.failure(row_dependent),
                literal: expression.known_literal(physical),
            };
            let id = SqlId {
                fingerprint,
                ordinal: table.next_expression,
            };
            table.next_expression += 1;
            let sql = Self(Arc::new(expression), id, properties);
            entries.push(sql.clone());
            sql
        })
    }

    pub(super) fn physical(&self) -> PhysicalType {
        self.2.physical
    }

    pub(super) fn known_literal(&self) -> Option<&Arc<Literal>> {
        self.2.literal.as_ref()
    }

    pub(super) fn may_raise(&self) -> bool {
        self.2.failure.any
    }

    pub(super) fn row_dependent(&self) -> bool {
        self.2.row_dependent
    }

    pub(super) fn local_failure(&self) -> bool {
        self.2.failure.local
    }

    pub(super) fn has_fallible_lookup(&self) -> bool {
        self.2.failure.lookup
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
        let operands = operands.into_iter().collect::<Vec<_>>();
        match operation {
            NativeOp::IsNull { negated, .. } if operands[0].is_literal_null() => {
                return Self::bool(!negated);
            }
            NativeOp::Unary { op: Unary::Not, .. } => {
                if let Some(value) = operands[0].constant_bool() {
                    return Self::bool(!value);
                }
            }
            NativeOp::Case { simple, fallback } => {
                let start = usize::from(simple);
                let end = operands.len() - usize::from(fallback);
                return Self::native_case(
                    simple.then(|| operands[0].clone()),
                    operands[start..end].chunks_exact(2)
                        .map(|pair| (pair[0].clone(), pair[1].clone())),
                    fallback.then(|| operands[end].clone()),
                );
            }
            _ => {}
        }
        Self::new(Expression::Native(operation, operands))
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

    pub(super) fn nonzero_literal(&self) -> bool {
        match self.constant() {
            Some(Literal::Integer(value)) => *value != 0,
            Some(Literal::Decimal(bits)) => f64::from_bits(*bits) != 0.0,
            _ => false,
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
        Self::compare(Binary::Operator(op), left, right, wrapped)
    }

    pub(super) fn compare(
        op: Binary,
        left: impl Into<Self>,
        right: impl Into<Self>,
        wrapped: bool,
    ) -> Self {
        Self::native(NativeOp::Binary { op, wrapped }, [left.into(), right.into()])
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

    /// A failed permission forbids the operation regardless of the other
    /// test. Otherwise preserve CASE order and treat NULL as unselected.
    pub(super) fn permission_and(test: Self, next: Self) -> Self {
        if next.constant_bool() == Some(false) {
            return next;
        }
        Self::native_case(None, [(test, next)], Some(Self::bool(false)))
    }

    pub(super) fn permission_or(test: Self, next: Self) -> Self {
        if next.constant_bool() == Some(true) {
            return next;
        }
        Self::native_case(None, [(test, Self::bool(true))], Some(next))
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
        if base.is_none() {
            if let [(when, then)] = kept.as_slice() {
                if let (Some(yes), Some(no)) =
                    (then.constant_bool(), fallback.as_ref().and_then(Self::constant_bool))
                {
                    if yes != no && when.physical() == PhysicalType::Bool {
                        let selected = if when.nullable() {
                            Self::native(NativeOp::Coalesce, [when.clone(), Self::bool(false)])
                        } else {
                            when.clone()
                        };
                        return if yes { selected } else { Self::unary(Unary::Not, selected, true) };
                    }
                }
            }
        }
        if base.as_ref().is_none_or(|value| !value.may_raise())
            && kept.iter().all(|(when, then)| {
                !when.may_raise() && fallback.as_ref().map_or_else(
                    || then.is_untyped_null(),
                    |value| then == value,
                )
            })
        {
            return fallback.unwrap_or_else(Self::null);
        }
        let operation = NativeOp::Case { simple: base.is_some(), fallback: fallback.is_some() };
        let operands = base.into_iter()
            .chain(kept.into_iter().flat_map(|(when, then)| [when, then]))
            .chain(fallback)
            .collect();
        Self::new(Expression::Native(operation, operands))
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
        Self::new(Expression::Value(operation, operands.into_iter().collect()))
    }

    pub(super) fn null() -> Self {
        Self::value(ValueOp::Null, [])
    }

    #[cfg(test)]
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
            Expression::Alias { value, .. } => {
                value.nulls_with(input)
            }
            Expression::Value(ValueOp::Scalar { .. } | ValueOp::Cast(_), parts)
            | Expression::Native(NativeOp::Cast(_), parts) => parts[0].nulls_with(input),
            _ => false,
        }
    }

    pub(super) fn case(branches: impl IntoIterator<Item = (Self, Self)>, fallback: Self) -> Self {
        let branches = branches.into_iter().collect::<Vec<_>>();
        if branches.iter().all(|(_, value)| value == &fallback) {
            return fallback;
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
        Self::column_in_range(relation, name, physical, nullable, None)
    }

    pub(super) fn column_in_range(
        relation: &str,
        name: &str,
        physical: PhysicalType,
        nullable: bool,
        literal: Option<Arc<Literal>>,
    ) -> Self {
        Self::new(Expression::Column(ColumnRef {
            relation: relation.into(),
            name: name.into(),
            physical,
            nullable,
            literal,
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

    pub(super) fn all_columns(relation: &str) -> Self {
        Self::new(Expression::AllColumns(relation.into()))
    }

    pub(super) fn group_aggregate(self) -> Self {
        Self::new(Expression::GroupAggregate(self))
    }

    /// The value of an aliased item.
    fn unaliased(&self) -> &Self {
        match self.0.as_ref() {
            Expression::Alias { value, .. } => value,
            _ => self,
        }
    }

    fn output_name(&self) -> Option<&str> {
        match self.0.as_ref() {
            Expression::Alias { name, .. } => Some(name),
            Expression::Column(column) => Some(&column.name),
            _ => None,
        }
    }

    pub(super) fn contains_group_aggregate(&self) -> bool {
        self.contains(|expression| matches!(expression, Expression::GroupAggregate(_)))
    }

    pub(super) fn contains_window(&self) -> bool {
        self.contains(|expression| {
            matches!(expression, Expression::Value(ValueOp::WindowResult, _))
        })
    }

    pub(super) fn contains(&self, predicate: impl Fn(&Expression) -> bool) -> bool {
        self.any_node(|node| predicate(&node.0))
    }

    fn any_node(&self, predicate: impl Fn(&Self) -> bool) -> bool {
        let mut seen = HashSet::new();
        let mut pending = vec![self];
        while let Some(value) = pending.pop() {
            if !seen.insert(value.1) {
                continue;
            }
            if predicate(value) {
                return true;
            }
            match value.0.as_ref() {
                Expression::Alias { value, .. }
                | Expression::GroupAggregate(value) => pending.push(value),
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

    /// Visit each node once, innermost first. A local walk stops at a
    /// lookup boundary, while a walk of its dependencies includes probes.
    fn visit_nodes(
        &self,
        probes: bool,
        seen: &mut HashSet<SqlId>,
        visit: &mut dyn FnMut(&Sql),
    ) {
        if !seen.insert(self.1) {
            return;
        }
        let mut child = |input: &Sql| input.visit_nodes(probes, seen, visit);
        match self.0.as_ref() {
            Expression::Found(lookup, _) if probes => lookup.visit_probes(&mut child),
            Expression::Alias { value, .. } | Expression::GroupAggregate(value) => child(value),
            Expression::Value(_, parts) | Expression::Native(_, parts) => parts.iter().for_each(child),
            _ => {}
        }
        visit(self);
    }

    pub(super) fn visit_columns_outside_lookups(&self, visit: &mut impl FnMut(&ColumnRef)) {
        Self::columns_in_scope(false, visit)(self);
    }

    pub(super) fn visit_columns(&self, visit: &mut impl FnMut(&ColumnRef)) {
        Self::column_visitor(visit)(self);
    }

    /// Traverse a forest when the consumer needs the union of columns.
    /// A caller that counts occurrences must not share this visitor.
    fn column_visitor(visit: impl FnMut(&ColumnRef)) -> impl FnMut(&Sql) {
        Self::columns_in_scope(true, visit)
    }

    fn columns_in_scope(probes: bool, mut visit: impl FnMut(&ColumnRef)) -> impl FnMut(&Sql) {
        let mut seen = HashSet::new();
        move |value| {
            value.visit_nodes(probes, &mut seen, &mut |node| {
                if let Expression::Column(column) = node.0.as_ref() {
                    visit(column);
                }
            });
        }
    }

    /// One substitution for the whole set of roots passed to the returned
    /// visitor. Only original columns are replaced, never new results.
    pub(super) fn column_mapper(
        map: impl Fn(&ColumnRef) -> Option<Self>,
    ) -> impl FnMut(&mut Sql) {
        Self::rewriter(move |original, _| match original.0.as_ref() {
            Expression::Column(column) => map(column),
            _ => None,
        })
    }
}

impl std::convert::From<&Sql> for Sql {
    fn from(value: &Sql) -> Self {
        value.clone()
    }
}

#[path = "flat.rs"]
pub(super) mod flat;
pub(super) use flat::{Roles, TypeLayout};

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) struct Guard(pub(super) GuardTest);

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum GuardTest {
    Condition(Sql),
}

impl Guard {
    pub(super) fn condition(&self) -> Sql {
        let GuardTest::Condition(condition) = &self.0;
        condition.clone()
    }
}

#[derive(Clone, Debug)]
pub(super) struct Query(Arc<Node>, usize);

impl PartialEq for Query {
    fn eq(&self, other: &Self) -> bool {
        self.1 == other.1
    }
}

impl Eq for Query {}

impl Hash for Query {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.1.hash(state);
    }
}

impl Ord for Query {
    fn cmp(&self, other: &Self) -> Ordering {
        self.1.cmp(&other.1)
    }
}

impl PartialOrd for Query {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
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
    /// The batch registry is read through the pinned history owner. Its
    /// immutable records are shared by both endpoints of an interval.
    Batches(String),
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
    /// The rows of one role of a product: every row of the select so far
    /// is paired with every row of the role.
    Role(From),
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
    /// A pair whose conditions read both sides: the conjuncts of `WHERE`
    /// that read the target and an earlier relation (`pairs.rs`).
    On {
        target: From,
        condition: Vec<Sql>,
    },
}

impl JoinClause {
    pub(super) fn alias(&self) -> Option<&str> {
        match self {
            Self::Cross(target)
            | Self::Role(target)
            | Self::Equal { target, .. }
            | Self::Temporal { target, .. }
            | Self::On { target, .. } => {
                target.alias.as_deref()
            }
        }
    }

    fn target(&self) -> &From {
        match self {
            Self::Cross(target)
            | Self::Role(target)
            | Self::Equal { target, .. }
            | Self::Temporal { target, .. }
            | Self::On { target, .. } => {
                target
            }
        }
    }

    fn visit_columns(&self, visit: &mut impl FnMut(&ColumnRef)) {
        match self {
            Self::Cross(_) | Self::Role(_) => {}
            Self::Equal { target, keys, .. } => {
                for key in keys {
                    key.probe.visit_columns(visit);
                    if let Some(alias) = &target.alias {
                        visit(&ColumnRef {
                            relation: alias.clone(),
                            name: key.column.clone(),
                            physical: key.probe.physical(),
                            nullable: key.null_safe,
                            literal: None,
                        });
                    }
                }
            }
            Self::Temporal { probe, .. } => probe.visit_columns(visit),
            Self::On { condition, .. } => condition.iter().for_each(|part| part.visit_columns(visit)),
        }
    }

    fn expressions_mut(&mut self, visit: &mut impl FnMut(&mut Sql)) {
        match self {
            Self::Cross(_) | Self::Role(_) => {}
            Self::Equal { keys, .. } => {
                for key in keys {
                    visit(&mut key.probe);
                }
            }
            Self::Temporal { probe, .. } => visit(probe),
            Self::On { condition, .. } => condition.iter_mut().for_each(visit),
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
    /// The common row input of independently planned consumers.
    pub(super) shared_rows: bool,
    /// The WHERE still qualifies physical rows, even through a shared scan CTE.
    pub(super) scan_filter: bool,
    /// Proof for estimating these rows. Never part of SQL identity.
    pub(super) cost_origin: cost::Origin,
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
            shared_rows: false,
            scan_filter: false,
            cost_origin: cost::Origin::default(),
        }
    }

    pub(super) fn prune_lookups(&mut self) {
        let mut live = HashSet::new();
        self.projection.iter()
            .chain(self.clauses.iter().flat_map(Clause::expressions))
            .for_each(Sql::column_visitor(|column| {
                live.insert(column.relation.clone());
            }));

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

    /// The needed outputs and the items they or the clauses read by a bare
    /// name (a lateral alias). Such a reference points to an earlier item.
    fn lateral_reads(&self, needed: &HashSet<String>) -> HashSet<String> {
        let mut read = needed.clone();
        let note = |value: &Sql, read: &mut HashSet<String>| {
            value.visit_columns(&mut |column| {
                if column.relation.is_empty() {
                    read.insert(column.name.clone());
                }
            });
        };
        for value in self.clauses.iter().flat_map(Clause::expressions) {
            note(value, &mut read);
        }
        for value in self.projection.iter().rev() {
            if value.output_name().is_some_and(|name| read.contains(name)) {
                note(value, &mut read);
            }
        }
        read
    }

    fn map_columns(&mut self, map: impl Fn(&ColumnRef) -> Option<Sql>) {
        self.expressions_mut(Sql::column_mapper(map));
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

    fn input_columns(&self) -> InputColumns<'_> {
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
        for source in self.from.iter().chain(self.joins.iter().map(JoinClause::target)) {
            if let RelationRef::Flatten(value) = &source.relation {
                value.visit_columns(&mut require);
            }
        }
        (used, whole)
    }

    fn require_inputs(&self, requirements: &mut HashMap<String, Columns>) {
        let (mut used, whole) = self.input_columns();
        for input in self
            .from
            .iter()
            .chain(self.joins.iter().map(JoinClause::target))
        {
            let RelationRef::Cte(name) = &input.relation else {
                continue;
            };
            let alias = input.alias.as_deref().unwrap_or(name);
            if whole.contains(alias) {
                requirements.insert(name.clone(), Columns::All);
            } else if let Columns::Named(existing) = requirements
                .entry(name.clone())
                .or_insert_with(|| Columns::Named(HashSet::new()))
            {
                existing.extend(used.remove(alias).unwrap_or_default());
            }
        }
    }

    pub(super) fn query(self) -> Query {
        Query::new(Node::Select(self))
    }

    pub(super) fn expressions(&self) -> impl Iterator<Item = &Sql> {
        let joins = self.joins.iter().flat_map(|join| {
            let (keys, terms): (&[JoinKey], &[Sql]) = match join {
                JoinClause::Equal { keys, .. } => (keys, &[]),
                JoinClause::Temporal { probe, .. } => (&[], std::slice::from_ref(probe)),
                JoinClause::On { condition, .. } => (&[], condition),
                JoinClause::Cross(_) | JoinClause::Role(_) => (&[], &[]),
            };
            keys.iter().map(|key| &key.probe).chain(terms)
        });
        self.projection.iter().chain(self.clauses.iter().flat_map(Clause::expressions)).chain(joins)
    }
}

type InputColumns<'a> = (HashMap<String, HashSet<String>>, HashSet<&'a str>);

#[derive(Default)]
enum Columns {
    #[default]
    All,
    Named(HashSet<String>),
}

impl Query {
    pub(super) fn visit_selects(&self, visit: &mut impl FnMut(&Select)) {
        match self.0.as_ref() {
            Node::Select(select) => visit(select),
            Node::Union { inputs, .. } => {
                for input in inputs {
                    input.visit_selects(visit);
                }
            }
        }
    }

    /// Every source named by a row operator or an expression, including
    /// probes of unplaced lookups and lateral flatten operands.
    fn visit_sources(&self, visit: &mut impl FnMut(&RelationRef)) {
        fn source(input: &RelationRef, visit: &mut impl FnMut(&RelationRef)) {
            match input {
                RelationRef::Flatten(expression) => {
                    expression.visit_lookups(&mut |lookup| source(&lookup.relation, visit));
                }
                _ => visit(input),
            }
        }
        self.visit_selects(&mut |select| {
            for from in select.from.iter().chain(select.joins.iter().map(JoinClause::target)) {
                source(&from.relation, visit);
            }
            for value in select.expressions() {
                value.visit_lookups(&mut |lookup| source(&lookup.relation, visit));
            }
        });
    }

    pub(super) fn visit_inputs(&self, visit: &mut impl FnMut(&str)) {
        self.visit_sources(&mut |relation| {
            if let RelationRef::Cte(name) = relation {
                visit(name);
            }
        });
    }

    pub(super) fn visit_tables(&self, visit: &mut impl FnMut(&str)) {
        self.visit_sources(&mut |relation| {
            if let RelationRef::Table(name) | RelationRef::Batches(name) = relation {
                visit(name);
            }
        });
    }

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
        crate::interrupt::count_work(crate::interrupt::WorkKind::SqlInternRequests);
        intern(|table| {
            if let Some((known, &id)) = table.queries.get_key_value(&node) {
                return Self(known.clone(), id);
            }
            let node = Arc::new(node);
            let id = table.queries.len();
            table.queries.insert(node.clone(), id);
            Self(node, id)
        })
    }

    /// The query with every select rewritten by `map`.
    pub(super) fn map_selects(&self, map: &mut dyn FnMut(Select) -> Select) -> Self {
        self.rewrite_selects(&mut |select| map(select).query())
    }

    pub(super) fn map_ctes(&self, replace: &impl Fn(&str) -> Option<RelationRef>) -> Self {
        self.map_sources(&|source| match source {
            RelationRef::Cte(name) => replace(name),
            _ => None,
        })
    }

    /// Pin scans of a finished relation to a snapshot. Lookup placement
    /// precedes pinning so lookup targets are ordinary join inputs here.
    pub(super) fn map_tables(&self, replace: &impl Fn(&str) -> Option<RelationRef>) -> Self {
        self.map_sources(&|source| match source {
            RelationRef::Table(name) => replace(name),
            _ => None,
        })
    }

    fn map_sources(&self, replace: &impl Fn(&RelationRef) -> Option<RelationRef>) -> Self {
        let rewrite = |from: &mut From| {
            if let Some(relation) = replace(&from.relation) {
                from.relation = relation;
            }
        };
        match self.0.as_ref() {
            Node::Select(select) => {
                let mut select = select.clone();
                select.from.iter_mut().for_each(rewrite);
                for join in &mut select.joins {
                    match join {
                        JoinClause::Cross(from)
                        | JoinClause::Role(from)
                        | JoinClause::Equal { target: from, .. }
                        | JoinClause::Temporal { target: from, .. }
                        | JoinClause::On { target: from, .. } => rewrite(from),
                    }
                }
                select.query()
            }
            Node::Union { inputs, all } => Self::union(
                inputs.iter().map(|input| input.map_sources(replace)).collect(),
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
                        // A probe is a column of an input before the join,
                        // or a literal compared in the join itself.
                        if keys.is_empty() || keys.iter().any(|key| {
                            key.probe.constant().is_none() && !key.probe.as_column().is_some_and(|column| {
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
            Node::Select(select) => select.projection.iter().map(Sql::output_name).collect(),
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

    fn output_projection(&self) -> Option<&[Sql]> {
        match self.0.as_ref() {
            Node::Select(select) => Some(&select.projection),
            Node::Union { inputs, .. } => inputs.first()?.output_projection(),
        }
    }

    fn unread_columns(&self, needed: &Columns) -> u64 {
        let Columns::Named(needed) = needed else { return 0 };
        let needed = match self.0.as_ref() {
            Node::Select(select) => &select.lateral_reads(needed),
            Node::Union { .. } => needed,
        };
        self.output_projection().into_iter().flatten().filter(|value| {
            value.output_name().is_none_or(|name| name != "__row" && !needed.contains(name))
        }).count() as u64
    }

    /// The keys of DISTINCT determine row identity inside the relation.
    /// Only expose the named outputs that the enclosing query reads.
    fn project_distinct(self, needed: &Columns, stages: &mut DistinctInputs) -> Self {
        let (Columns::Named(needed), Some(fields)) = (needed, self.output_projection()) else {
            return self;
        };
        let Some(keys) = fields.iter().map(|value| {
            let name = value.output_name()?;
            Some(Sql::column_like("distinct_rows", name, value))
        }).collect::<Option<Vec<_>>>() else {
            return self;
        };
        let mut projection = keys.iter()
            .filter(|value| needed.contains(value.output_name().unwrap()))
            .cloned()
            .collect::<Vec<_>>();
        if projection.len() == keys.len() {
            return self;
        }
        if projection.is_empty() {
            projection.push(Sql::int(1).aliased("__row"));
        }
        let input = match self.0.as_ref() {
            Node::Select(select) => {
                let mut select = select.clone();
                debug_assert!(select.clauses.iter().all(|clause| {
                    !matches!(clause, Clause::Order(_) | Clause::Limit(_))
                }));
                select.distinct = false;
                select.query()
            }
            Node::Union { inputs, .. } => Self::union(inputs.clone(), true),
        };
        let mut select = Select::new(projection);
        select.from = Some(From::aliased(stages.place(input, &keys), "distinct_rows"));
        select.clauses.push(Clause::Group(keys));
        select.query()
    }

    fn retain_outputs(
        &self,
        needed: &Columns,
        requirements: &mut HashMap<String, Columns>,
        stages: &mut DistinctInputs,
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
                        let has_group = select.clauses.iter().any(|clause| {
                            matches!(clause, Clause::Group(_) | Clause::GroupingSets { .. })
                        });
                        let single_group = !has_group
                            && select.projection.iter().any(Sql::contains_group_aggregate);
                        let read = select.lateral_reads(needed);
                        select.projection.retain(|value| read.contains(value.output_name().unwrap()));
                        if single_group && !select.projection.iter().any(Sql::contains_group_aggregate) {
                            // Ungrouped aggregation has one row even for an empty input.
                            // Keep that cardinality when all of the actual measures are dead.
                            let count = Sql::call(Call::Count, [Sql::int(1)]).group_aggregate();
                            if let Some(first) = select.projection.first_mut() {
                                let (name, value) = match first.0.as_ref() {
                                    Expression::Alias { name, value } => (name.as_str(), value.clone()),
                                    _ => (first.output_name().unwrap(), first.clone()),
                                };
                                let exists = Sql::compare(
                                    Binary::Operator(Operator::GreaterEqual),
                                    count, Sql::int(0), true,
                                );
                                *first = Sql::native_case(None, [(exists, value)], None).aliased(name);
                            } else {
                                select.projection.push(count.aliased("__row"));
                            }
                        }
                        if select.projection.is_empty() {
                            select.projection.push(Sql::int(1).aliased("__row"));
                        }
                    }
                }
                select.prune_lookups();
                select.require_inputs(requirements);
                let distinct = select.distinct;
                let query = select.query();
                if distinct { query.project_distinct(needed, stages) } else { query }
            }
            Node::Union { inputs, all } => {
                let branch_outputs = if *all && self.output_names().is_some() {
                    needed
                } else {
                    &Columns::All
                };
                let query = Self::union(
                    inputs.iter()
                        .map(|input| input.retain_outputs(branch_outputs, requirements, stages))
                        .collect(),
                    *all,
                );
                if *all { query } else { query.project_distinct(needed, stages) }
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

#[derive(Default)]
struct DistinctInputs {
    pending: Vec<(String, Query)>,
    sequence: usize,
}

impl DistinctInputs {
    fn place(&mut self, input: Query, keys: &[Sql]) -> RelationRef {
        let needed = Columns::Named(keys.iter()
            .map(|key| key.output_name().unwrap().to_owned())
            .collect());
        crate::interrupt::count_work_units(
            crate::interrupt::WorkKind::UnreadCteColumns,
            input.unread_columns(&needed),
        );
        self.sequence += 1;
        let name = numbered_name("__typeql_distinct_input_", self.sequence);
        self.pending.push((name.clone(), input));
        RelationRef::Cte(name)
    }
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
        select.map_columns(|column| {
            inputs
                .get(&column.relation)?
                .get(&column.name)
                .map(|name| column.at(&column.relation, name))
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
/// The aliases of a select are its own names for the relations it reads:
/// two selects that differ only in them (the rows of one role read by two
/// consumers, or by both roles of a self-product) are one select.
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
        if select.shared_rows || select.distinct
            || select
                .projection
                .iter()
                .any(|value| value.output_name().is_none())
        {
            result.push((name, input));
            continue;
        }
        // Alias positions depend only on FROM and the joins. The projection
        // contributes only the distinction between ordinary and global rows.
        let mut skeleton = select.clone();
        skeleton.projection = Vec::new();
        let mut skeleton = canonical_aliases(skeleton);
        if select.projection.iter().any(Sql::contains_group_aggregate)
            && !select
                .clauses
                .iter()
                .any(|clause| matches!(clause, Clause::Group(keys) if !keys.is_empty()))
        {
            skeleton.projection.push(Sql::text("aggregate"));
        }
        let skeleton = skeleton.query();
        // A select without input relations is a literal row, read as its own
        // table: it is not given columns under new names.
        let fresh = select.from.is_some();
        let candidates = skeletons.entry(skeleton).or_default();
        let merge = candidates.iter().find_map(|&index| {
            let Node::Select(old) = result[index].1 .0.as_ref() else {
                unreachable!()
            };
            // The projection on the relations as the earlier select names them.
            let names = input_aliases(old);
            let ours = renamed_aliases(select.clone(), |position| names.get(&position).cloned());
            projection_union(old, &ours.projection, fresh).map(|union| (index, union))
        });
        match merge {
            Some((index, (merged, renamed))) => {
                if !renamed.is_empty() {
                    columns.insert(name.clone(), renamed);
                }
                aliases.insert(name, RelationRef::Cte(result[index].0.clone()));
                result[index].1 = merged.query();
            }
            None => {
                candidates.push(result.len());
                result.push((name, input));
            }
        }
    }
    (result, rename_input_columns(&query, &columns).map_ctes(&|name| aliases.get(name).cloned()))
}

/// `old` with the fields of `fields` it lacks. A field whose value `old`
/// already has under another name (the same lookup population can carry
/// different visible columns at different levels), or whose name `old` uses
/// for another value, is read under the name returned for it. Without
/// `fresh` names a field whose name `old` uses for another value merges
/// only when `old` has every value.
fn projection_union(
    old: &Select,
    fields: &[Sql],
    fresh: bool,
) -> Option<(Select, HashMap<String, String>)> {
    let value = |field: &Sql| match field.0.as_ref() {
        Expression::Alias { value, .. } => value.clone(),
        _ => field.clone(),
    };
    let mut merged = old.clone();
    let mut names = HashSet::new();
    let mut by_value = HashMap::new();
    for field in &old.projection {
        let name = field.output_name().unwrap().to_owned();
        let value = value(field);
        by_value.entry((value.physical(), value)).or_insert_with(|| name.clone());
        names.insert(name);
    }
    if !fresh {
        let named = old.projection.iter()
            .map(|field| (field.output_name().unwrap(), value(field)))
            .collect::<HashMap<_, _>>();
        let conflict = fields.iter().any(|field| {
            named.get(field.output_name().unwrap()).is_some_and(|known| *known != value(field))
        });
        let covered = fields.iter().all(|field| {
            let value = value(field);
            by_value.contains_key(&(value.physical(), value))
        });
        if conflict && !covered {
            return None;
        }
    }
    // The values `old` lacks become new columns, named by the rule of
    // carried columns: `old`'s names are taken.
    let mut added = Vec::<(&Sql, Sql)>::new();
    for field in fields {
        let value = value(field);
        if !by_value.contains_key(&(value.physical(), value.clone()))
            && !added.iter().any(|(_, known)| *known == value)
        {
            added.push((field, value));
        }
    }
    let fresh = free_names(
        added.iter().enumerate().map(|(index, (field, _))| (index, field.output_name().unwrap().to_owned())),
        &names,
    );
    for (index, (field, value)) in added.into_iter().enumerate() {
        let name = fresh[&index].clone();
        merged.projection.push(match field.output_name() == Some(name.as_str()) {
            true => field.clone(),
            false => value.clone().aliased(&name),
        });
        by_value.insert((value.physical(), value), name);
    }
    let mut renamed = HashMap::new();
    for field in fields {
        let name = field.output_name().unwrap().to_owned();
        let value = value(field);
        let kept = by_value[&(value.physical(), value)].clone();
        if kept != name {
            renamed.insert(name, kept);
        }
    }
    Some((merged, renamed))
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
fn canonical_aliases(select: Select) -> Select {
    renamed_aliases(select, |position| Some(format!("__level_input_{position}")))
}

/// `select` with the alias of the relation at each position (FROM is 0, the
/// n-th join is n) renamed to `name(position)`, and every column it reads
/// renamed with it.
fn renamed_aliases(mut select: Select, name: impl Fn(usize) -> Option<String>) -> Select {
    let mut names = HashMap::<String, String>::new();
    let targets = select.from.iter_mut().map(|from| (0, from)).chain(
        select.joins.iter_mut().enumerate().map(|(index, join)| {
            let (JoinClause::Cross(target)
            | JoinClause::Role(target)
            | JoinClause::Equal { target, .. }
            | JoinClause::Temporal { target, .. }
            | JoinClause::On { target, .. }) = join;
            (index + 1, target)
        }),
    );
    for (position, target) in targets {
        if let (Some(alias), Some(name)) = (target.alias.as_mut(), name(position)) {
            names.insert(alias.clone(), name.clone());
            *alias = name;
        }
    }
    select.map_columns(|column| {
        names
            .get(&column.relation)
            .filter(|name| **name != column.relation)
            .map(|name| column.at(name, &column.name))
    });
    select
}

/// The aliases of the relations `select` reads, by position.
fn input_aliases(select: &Select) -> HashMap<usize, String> {
    let from = select.from.iter().map(|from| (0, from));
    let joins = select.joins.iter().enumerate().map(|(index, join)| (index + 1, join.target()));
    from.chain(joins)
        .filter_map(|(position, from)| Some((position, from.alias.clone()?)))
        .collect()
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
        // A filter belongs to its own rows. We can reuse its projected
        // columns as keys without moving the filter past a projection.
        if !input.clauses.is_empty() {
            break;
        }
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
        let alias = alias.clone();
        let mut rename = Sql::column_mapper(|column| {
            (column.relation == *input_alias).then(|| column.at(&alias, &column.name))
        });
        let mut columns = HashMap::new();
        for field in &input.projection {
            let Some(name) = field.output_name() else {
                break;
            };
            let mut value = match field.0.as_ref() {
                Expression::Alias { value, .. } => value.clone(),
                _ => field.clone(),
            };
            rename(&mut value);
            columns.insert(name, value);
        }
        if columns.len() != input.projection.len() {
            break;
        }
        select.from.as_mut().unwrap().relation = input.from.as_ref().unwrap().relation.clone();
        select.expressions_mut(Sql::rewriter(|_, node| {
            let column = node.as_column()?;
            (column.relation == alias)
                .then(|| columns.get(column.name.as_str()).cloned())
                .flatten()
        }));
        select.joins = input.joins.clone();
        for join in &mut select.joins {
            join.expressions_mut(&mut rename);
        }
    }
    // A named projection can hide the value from scalar lowering when
    // it lowers IS [NOT] NULL. After reopening the projection, use the
    // same presence rule as on the level that uses the value directly.
    select.expressions_mut(Sql::local_rewriter(|_, value| match value.0.as_ref() {
        Expression::Native(NativeOp::IsNull { negated, .. }, parts) => {
            Some(flat::null_test(&parts[0], *negated))
        }
        _ => None,
    }));
    select.clauses.retain_mut(|clause| {
        let Clause::Where(terms) = clause else {
            return true;
        };
        // Reopening a total key can turn its presence check into TRUE.
        // Remove it before comparing the populations of different levels.
        *terms = Sql::predicate_terms(true, std::mem::take(terms));
        !terms.is_empty()
    });
    canonical_aliases(select)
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

    /// A positive Boolean column in the conjunction of WHERE terms is
    /// TRUE on every surviving row. Grouping by it, unlike grouping by (),
    /// still yields no detail group on an empty population.
    fn presence_key(&self, inputs: &HashMap<&str, &Select>) -> Option<Sql> {
        let direct = |term: &Sql, from: &From| {
            term.as_column().is_some_and(|column| {
                column.physical == PhysicalType::Bool
                    && from.alias.as_deref() == Some(column.relation.as_str())
            })
        };
        if let Some(key) = self.restrictions.iter().find(|term| direct(term, &self.relation)) {
            return Some(key.clone());
        }
        // A physical scan can filter before either level reads it. Only
        // the FROM input is guaranteed to be present through a left join.
        let From { relation: RelationRef::Cte(name), alias: Some(alias) } = &self.relation else {
            return None;
        };
        let input = inputs.get(name.as_str())?;
        let from = input.from.as_ref()?;
        let terms = input.clauses.iter().flat_map(Clause::expressions);
        for term in terms.filter(|term| direct(term, from)) {
            if let Some(field) = input.projection.iter().find(|field| field.unaliased() == term) {
                return Some(Sql::column_like(alias, field.output_name()?, term));
            }
        }
        None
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
    shared.expressions_mut(Sql::rewriter(|original, _| bindings.get(original).cloned()));
    shared.map_columns(|column| columns.get(column).map(|name| column.at(input_alias, name)));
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
                && select.clauses.iter().all(|clause| matches!(clause, Clause::Where(_)))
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
            Clause::Group(keys) => Some(keys.as_slice()),
            _ => None,
        });
        let population = GroupingPopulation::of(select).expect("a grouping has an input");
        // A tuple with only literal components uses GROUP BY TRUE. Reuse
        // an equivalent column for GROUPING when the population proves one.
        // Otherwise keep a constant level separate from the grand total.
        let mut keys = match keys {
            Some([key]) if key.constant_bool() == Some(true) => {
                let Some(column) = population.presence_key(&inputs) else { continue };
                vec![column]
            }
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
        let mut key_inputs = None;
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
                let inputs = key_inputs.get_or_insert_with(|| {
                    let mut nodes = HashSet::new();
                    for key in &all {
                        key.visit_nodes(false, &mut nodes, &mut |_| {});
                    }
                    nodes
                });
                if inputs.contains(&value.1) {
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

/// Names of the columns a new stage carries from its input rows: each keeps
/// its own name where that name is free in the stage, in a fixed order (of
/// two inputs' columns with one name, the first in that order keeps it); the
/// rest take the first free `c{n}`. `reserved` are the stage's other names.
pub(in crate::sql) fn carried_names(
    columns: impl IntoIterator<Item = ColumnRef>,
    reserved: &HashSet<String>,
) -> BTreeMap<ColumnRef, String> {
    free_names(columns.into_iter().map(|column| {
        let name = column.name.clone();
        (column, name)
    }), reserved)
}

/// The one naming rule of columns a relation gains beside `reserved` names
/// (a stage's carried columns, a merged select's added values): each keeps
/// its wanted name where it is free, in the order of the keys; the rest take
/// the first free `c{n}`.
fn free_names<K: Ord + Clone>(
    wanted: impl IntoIterator<Item = (K, String)>,
    reserved: &HashSet<String>,
) -> BTreeMap<K, String> {
    let wanted = wanted.into_iter().collect::<BTreeMap<_, _>>();
    let mut taken = reserved.clone();
    let mut names = BTreeMap::new();
    let mut rest = Vec::new();
    for (column, name) in wanted {
        if taken.insert(name.clone()) {
            names.insert(column, name);
        } else {
            rest.push(column);
        }
    }
    let mut next = 0;
    for column in rest {
        let name = loop {
            next += 1;
            let name = numbered_name("c", next);
            if !taken.contains(&name) {
                break name;
            }
        };
        taken.insert(name.clone());
        names.insert(column, name);
    }
    names
}

/// A CTE that only copies columns of another CTE under their own names is
/// read through by its single reader, under the same alias. A copy with
/// several readers is their common input and keeps one read of its source.
/// What an output column of a copy holds.
#[derive(Clone)]
enum Copied {
    Column(String),
    Literal(Sql),
}

fn read_through_copies(ctes: Vec<(String, Query)>, output: Query) -> (Vec<(String, Query)>, Query) {
    let mut readers = HashMap::<String, usize>::new();
    // CTEs read by name rather than by column: all columns, or a temporal
    // lookup's fixed columns. Their copies are read through only unrenamed.
    let mut by_name = HashSet::<String>::new();
    // CTEs some reader joins by key or may miss (a left or as-of join): a
    // constant column of a copy is that literal only on rows that are there
    // and is no join key, so such a copy keeps its literal columns.
    let mut joined = HashSet::<String>::new();
    for query in ctes.iter().map(|(_, query)| query).chain([&output]) {
        query.rewrite_selects(&mut |select| {
            for join in &select.joins {
                if let JoinClause::Equal { target: From { relation: RelationRef::Cte(name), .. }, .. }
                | JoinClause::Temporal { target: From { relation: RelationRef::Cte(name), .. }, .. } = join {
                    joined.insert(name.clone());
                }
            }
            let inputs = select
                .from
                .iter()
                .map(|from| (from, false))
                .chain(select.joins.iter().map(|join| (join.target(), matches!(join, JoinClause::Temporal { .. }))));
            for (input, temporal) in inputs {
                if let RelationRef::Cte(name) = &input.relation {
                    *readers.entry(name.clone()).or_default() += 1;
                    let alias = input.alias.as_deref().unwrap_or(name);
                    let starred = select.projection.iter().any(|item| {
                        item.contains(|expression| matches!(expression, Expression::AllColumns(relation) if relation == alias))
                    });
                    if temporal || starred {
                        by_name.insert(name.clone());
                    }
                }
            }
            select.query()
        });
    }
    /// A select that only reads columns of one CTE, possibly renamed or
    /// repeated, or adds literal columns: its input and, for each output,
    /// the input column it copies or its literal.
    fn copied(query: &Query) -> Option<(RelationRef, HashMap<String, Copied>)> {
        let Node::Select(select) = query.0.as_ref() else {
            return None;
        };
        let from = select.from.as_ref()?;
        // A copy of a CTE adds no sharing, even as the common row input of
        // several consumers: the CTE it copies is already one read.
        if !select.joins.is_empty() || !select.clauses.is_empty() || select.distinct || select.inline {
            return None;
        }
        let RelationRef::Cte(name) = &from.relation else {
            return None;
        };
        let alias = from.alias.as_deref().unwrap_or(name);
        let mut columns = HashMap::new();
        for item in &select.projection {
            let value = match item.0.as_ref() {
                Expression::Alias { value, .. } => value,
                _ => item,
            };
            let copied = match value.0.as_ref() {
                Expression::Column(column) if column.relation == alias => Copied::Column(column.name.clone()),
                _ if value.constant().is_some() => Copied::Literal(value.clone()),
                _ => return None,
            };
            columns.insert(item.output_name()?.to_owned(), copied);
        }
        Some((from.relation.clone(), columns))
    }
    let mut sources = HashMap::<String, (RelationRef, HashMap<String, Copied>)>::new();
    let read_through = |query: &Query, sources: &HashMap<String, (RelationRef, HashMap<String, Copied>)>| {
        query.map_selects(&mut |mut select| {
            // The readers of a copy read its input under the copy's alias,
            // with each column renamed back to the input column it copies.
            let mut renamed = HashMap::<String, HashMap<String, Copied>>::new();
            let mut rewrite = |from: &mut From, keys: Option<&mut [JoinKey]>| {
                let RelationRef::Cte(name) = &from.relation else { return };
                let Some((source, columns)) = sources.get(name) else { return };
                let alias = from.alias.get_or_insert_with(|| name.clone()).clone();
                from.relation = source.clone();
                for key in keys.into_iter().flatten() {
                    if let Some(Copied::Column(original)) = columns.get(&key.column) {
                        key.column = original.clone();
                    }
                }
                renamed.insert(alias, columns.clone());
            };
            if let Some(from) = select.from.as_mut() {
                rewrite(from, None);
            }
            for join in &mut select.joins {
                match join {
                    JoinClause::Cross(from) | JoinClause::Role(from) | JoinClause::On { target: from, .. } => rewrite(from, None),
                    JoinClause::Equal { target, keys, .. } => rewrite(target, Some(keys)),
                    JoinClause::Temporal { target, .. } => rewrite(target, None),
                }
            }
            if !renamed.is_empty() {
                select.map_columns(|column| match renamed.get(&column.relation)?.get(&column.name)? {
                    Copied::Column(original) => (original != &column.name).then(|| column.at(&column.relation, original)),
                    Copied::Literal(literal) => Some(literal.clone()),
                });
            }
            select
        })
    };
    let mut result = Vec::with_capacity(ctes.len());
    for (name, query) in ctes {
        let query = read_through(&query, &sources);
        let renames = |columns: &HashMap<String, Copied>| columns.iter()
            .any(|(output, input)| !matches!(input, Copied::Column(input) if input == output));
        let joined_literal = |columns: &HashMap<String, Copied>| joined.contains(&name)
            && columns.values().any(|input| matches!(input, Copied::Literal(_)));
        if let Some(source) = copied(&query).filter(|(_, columns)| {
            readers.contains_key(&name) && !(by_name.contains(&name) && renames(columns)) && !joined_literal(columns)
        }) {
            sources.insert(name.clone(), source);
        }
        result.push((name, query));
    }
    let output = read_through(&output, &sources);
    // A copy read through no longer has readers.
    let mut used = HashSet::new();
    output.visit_inputs(&mut |input| {
        used.insert(input.to_owned());
    });
    for (name, query) in result.iter().rev() {
        if used.contains(name) {
            query.visit_inputs(&mut |input| {
                used.insert(input.to_owned());
            });
        }
    }
    result.retain(|(name, _)| used.contains(name));
    (result, output)
}

#[cfg(test)]
pub(super) fn print(ctes: &[(String, Query)], query: &Query) -> Result<String> {
    print_for(ctes, query, Dialect::Snowflake)
}

/// A dialect is a property of the final SQL plan, never of the logical
/// expression, physical table contract or metric resolution.
pub use typeql_protocol::refresh::SchemaProfile as Dialect;

pub(super) fn print_for(
    ctes: &[(String, Query)],
    query: &Query,
    dialect: Dialect,
) -> Result<String> {
    normalize_for(ctes, query, &flat::Roles::default(), &[], dialect)?.print()
}

/// One closed, normalized DAG. Its private node IDs belong only to this
/// plan. They never enter another interner or participate in a cache key.
/// Finalization discards the traversal maps and retains only their summary.
pub(super) struct Plan {
    reversed_ctes: Vec<(String, Query)>,
    output: Query,
    summary: printer::Summary,
}

impl Plan {
    pub(super) fn dialect(&self) -> Dialect {
        self.summary.dialect
    }

    pub(super) fn print(&self) -> Result<String> {
        printer::print_validated(&self.reversed_ctes, &self.output, &self.summary, None)
    }

    pub(super) fn print_with_reads(&self) -> Result<(String, Vec<super::RelationRead>)> {
        let mut reads = Vec::new();
        let sql = printer::print_validated(
            &self.reversed_ctes,
            &self.output,
            &self.summary,
            (self.dialect() == Dialect::Snowflake).then_some(&mut reads),
        )?;
        Ok((sql, reads))
    }

    pub(super) fn weight(&self) -> usize {
        let ctes = self.reversed_ctes.capacity() * std::mem::size_of::<(String, Query)>()
            + self.reversed_ctes.iter().map(|(name, _)| name.capacity()).sum::<usize>();
        self.summary.weight.saturating_add(ctes)
    }
}

mod weight;

pub(super) fn normalize(
    ctes: &[(String, Query)],
    query: &Query,
    roles: &flat::Roles,
    layouts: &[Arc<flat::TypeLayout>],
) -> Result<Plan> {
    normalize_for(ctes, query, roles, layouts, Dialect::Snowflake)
}

pub(super) fn normalize_for(
    ctes: &[(String, Query)],
    query: &Query,
    roles: &flat::Roles,
    layouts: &[Arc<flat::TypeLayout>],
    dialect: Dialect,
) -> Result<Plan> {
    names::clear_hints();
    let flatten = crate::interrupt::Phase::Flatten.enter();
    let (ctes, query) = flat::normalize(ctes, query, roles, layouts)?;
    drop(flatten);
    let _phase = crate::interrupt::Phase::Relational.enter();
    let (ctes, query) = share_projection_columns(ctes, query);
    let (ctes, query) = merge_projections(ctes, query);
    // Keep the original aggregate branches on databases without GROUPING SETS.
    let (ctes, query) = match dialect {
        Dialect::Snowflake => combine_grouping_sets(ctes, query),
        Dialect::Sqlite => (ctes, query),
    };
    // After merged projections have brought literal columns to their readers.
    let (ctes, query) = facts::simplify_with_facts(ctes, query)?;
    // Selects the facts made equal in rows read one computation of them.
    let (ctes, query) = bodies::share_row_bodies(ctes, query);
    // A key or value the simplifier reduced to a column can leave a copy.
    let (ctes, query) = read_through_copies(ctes, query);
    let (ctes, query) = share::share_for(ctes, query, dialect)?;
    // After simplification: a condition of both sides of a pair is its `ON`.
    let (ctes, query) = pairs::pair_conditions(ctes, query);
    let mut requirements = HashMap::new();
    let mut stages = DistinctInputs::default();
    let query = query.retain_outputs(&Columns::All, &mut requirements, &mut stages);
    query.validate_joins()?;
    let mut normalized = stages.pending.drain(..).rev().collect::<Vec<_>>();
    for (name, input) in ctes.iter().rev() {
        if let Some(needed) = requirements.remove(name) {
            let input = input.retain_outputs(&needed, &mut requirements, &mut stages);
            crate::interrupt::count_work_units(
                crate::interrupt::WorkKind::UnreadCteColumns,
                input.unread_columns(&needed),
            );
            normalized.push((name.clone(), input));
            normalized.extend(stages.pending.drain(..).rev());
        }
    }
    // Pruning can leave a CTE that copies the surviving columns of another.
    normalized.reverse();
    let (mut normalized, query) = read_through_copies(normalized, query);
    normalized.reverse();
    for (_, input) in &normalized {
        input.validate_joins()?;
    }
    let (normalized, query) = names::assign_names(normalized, query);
    let (normalized, query) = names::star_projections(normalized, query);
    let summary = printer::preflight(&normalized, &query, dialect)?;
    Ok(Plan { reversed_ctes: normalized, output: query, summary })
}

#[cfg(test)]
#[path = "relation/tests.rs"]
mod tests;

#[cfg(test)]
mod equality_tests {
    use super::*;
    #[test]
    fn printing_rejects_an_oversized_expansion_before_rendering() {
        let query = Select::new(vec![dag(40).aliased("value")]).query();
        let error = printer::print_query(&[], &query).unwrap_err();
        assert_eq!(error, crate::CoreError::Limit(crate::interrupt::sql_output_limit_message()));
    }

    fn dag(depth: usize) -> Sql {
        let mut value = Sql::column("input", "value", PhysicalType::Int, false);
        for _ in 0..depth {
            value = Sql::binary(Operator::Add, value.clone(), value, false);
        }
        value
    }
    #[test]
    fn one_substitution_visits_the_shared_dag_once_across_outputs() {
        use crate::interrupt::{WorkCounters, WorkKind};

        for width in [8, 64] {
            let depth = 32;
            let shared = dag(depth);
            let original = Select::new((0..width)
                .map(|column| shared.clone().aliased(&format!("v{column}")))
                .collect());
            let rename = |column: &ColumnRef| Some(column.at("next", &column.name));
            let mut independent = original.clone();
            let baseline = WorkCounters::default();
            {
                let _guard = baseline.enter();
                independent.expressions_mut(|value| Sql::column_mapper(rename)(value));
            }

            let mut together = original.clone();
            let counters = WorkCounters::default();
            {
                let _guard = counters.enter();
                together.map_columns(rename);
            }
            assert_eq!(together, independent);
            // Each individual mapping rebuilds the column, the shared chain
            // and its own alias. One scope shares all but the aliases.
            assert_eq!(baseline.count(WorkKind::SqlInternRequests), (width * (depth + 2)) as u64);
            assert_eq!(counters.count(WorkKind::SqlInternRequests), (1 + depth + width) as u64);

            let mut unchanged = original.clone();
            let counters = WorkCounters::default();
            let visits = std::cell::Cell::new(0);
            let _guard = counters.enter();
            unchanged.expressions_mut(Sql::rewriter(|_, _| {
                visits.set(visits.get() + 1);
                None
            }));
            assert_eq!(visits.get(), 1 + depth + width);
            assert_eq!(counters.count(WorkKind::SqlInternRequests), 0);
            assert_eq!(unchanged, original);
        }
    }

    #[test]
    fn substitutions_are_local_and_keep_lookup_markers_and_demand() {
        let probe = Sql::column("a", "key", PhysicalType::Int, true);
        let lookup = Lookup::equal(RelationRef::Cte("rows".into()), probe.clone(), "id", false, "ref")
            .with_present("match".into());
        let target = Sql::found(&lookup, "name", PhysicalType::Text);
        let demand = Sql::value(ValueOp::LookupDemand, [target, probe.is_null(true)]);
        for input in ["left", "right"] {
            let mut value = demand.clone();
            Sql::column_mapper(|column| Some(column.at(input, &column.name)))(&mut value);
            let Expression::Value(ValueOp::LookupDemand, parts) = value.0.as_ref() else { panic!() };
            let Expression::Found(lookup, column) = parts[0].0.as_ref() else { panic!() };
            assert_eq!(column.name, "name");
            assert_eq!(lookup.present.as_deref(), Some("match"));
            lookup.visit_probes(&mut |probe| {
                assert_eq!(probe.as_column().unwrap().relation, input);
                assert!(probe.nullable());
            });
            assert_eq!(parts[1], Sql::column(input, "key", PhysicalType::Int, true).is_null(true));
        }
    }

    #[test]
    fn independently_built_equal_dags_share_their_node() {
        let left = dag(40);
        let right = dag(40);
        assert!(Arc::ptr_eq(&left.0, &right.0));
        assert_eq!(left, right);
        assert_eq!(left.cmp(&right), Ordering::Equal);
        assert_ne!(left, Sql::int(0));
    }

    #[test]
    fn equal_queries_share_their_node() {
        let build = || Select::new(vec![dag(5).aliased("value")]).query();
        let left = build();
        let right = build();
        assert!(Arc::ptr_eq(&left.0, &right.0));
        assert_eq!(left, right);
    }
}
