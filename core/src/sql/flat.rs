//! Lower logical records and sums to ordinary SQL columns.
use super::{
    Binary, Call, Clause, ColumnRef, Expression, From, JoinClause, JoinKey, Literal, NativeOp,
    Node, Query, RelationRef, Select, Sql, Unary, ValueOp,
};
use crate::{
    formula::{Operator, Window},
    sql::{
        literal, numbered_name,
        scalar::{self, apply_cast, typed_null as null_of, widen_payload, Cast},
        PhysicalType, Result,
    },
    CoreError,
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, HashMap},
};

type Schema = Vec<(String, Layout)>;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Layout {
    Null,
    Scalar(ScalarLayout),
    Flat(BTreeSet<Slot>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ScalarLayout {
    physical: PhysicalType,
    nullable: bool,
    // The old planner requests alignment at its existing annotations.
    // Scalar metadata is always available, even at the other sites.
    align_as: Option<PhysicalType>,
}

/// A non-null tag identifies the alternative present at a path. Its SQL NULL
/// denotes absence, including at the root. A product with all-null fields
/// still has a root tag and is therefore a distinct fact from Null.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Slot {
    path: Vec<usize>,
    kind: Part,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    Tag,
    Leaf(PhysicalType),
}

impl Slot {
    fn tag() -> Self {
        Self {
            path: Vec::new(),
            kind: Part::Tag,
        }
    }

    fn leaf(physical: PhysicalType) -> Self {
        Self {
            path: Vec::new(),
            kind: Part::Leaf(physical),
        }
    }

    fn physical(&self) -> PhysicalType {
        match self.kind {
            Part::Tag => PhysicalType::Text,
            Part::Leaf(physical) => physical,
        }
    }

    fn column(&self, name: &str) -> String {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        hash.update(name.as_bytes());
        for part in &self.path {
            hash.update(part.to_be_bytes());
        }
        hash.update(match self.kind {
            Part::Tag => "__tag",
            Part::Leaf(physical) => physical.projection(),
        });
        let hash = hash.finalize();
        let prefix = match name {
            crate::model::FACT_IDENTITY | crate::model::READ_IDENTITY => name,
            _ => "__typeql_part",
        };
        format!(
            "{prefix}_{:032x}",
            u128::from_be_bytes(hash[..16].try_into().unwrap())
        )
    }
}

#[derive(Clone)]
enum Value {
    Null,
    Scalar(Sql, Option<PhysicalType>),
    Flat(BTreeMap<Slot, Sql>),
}

fn invalid(message: impl Into<String>) -> CoreError {
    CoreError::Internal(message.into())
}

fn stored_payload(
    input: &Sql,
    tag: &Sql,
    physical: PhysicalType,
    mixed_integers: bool,
) -> Result<(Sql, Sql)> {
    use PhysicalType::*;
    let label = Sql::text(physical.variant_tag());
    let inside = |tags: &[&str]| Sql::in_list(tag, tags.iter().map(|tag| Sql::text(*tag)), false);
    let condition = match physical {
        Int => inside(&["INTEGER", "DECIMAL"]),
        Decimal if !mixed_integers => inside(&["DECFLOAT", "DECIMAL", "INTEGER"]),
        Timestamp => inside(&["TIMESTAMP_TZ", "TIMESTAMP_NTZ", "TIMESTAMP_LTZ"]),
        _ => Sql::binary(Operator::Equal, tag, label, false),
    };
    Ok((condition, scalar::tagged_payload(input, physical)))
}

fn scalar_case(branches: impl IntoIterator<Item = (Sql, Sql)>, mut fallback: Sql) -> Sql {
    let mut arms = Vec::new();
    for (when, then) in branches {
        match (when.constant_bool(), when.is_untyped_null()) {
            (Some(false), _) | (_, true) => {}
            (Some(true), _) => {
                fallback = then;
                break;
            }
            _ => arms.push((when, then)),
        }
    }
    if arms.is_empty() {
        return fallback;
    }
    let fallback = (fallback != Sql::null()).then_some(fallback);
    Sql::native_case(None, arms, fallback)
}

fn common_slots(left: BTreeSet<Slot>, right: BTreeSet<Slot>) -> BTreeSet<Slot> {
    let mut slots = left.union(&right).cloned().collect::<BTreeSet<_>>();
    for slot in slots.clone() {
        let wider = match slot.kind {
            Part::Leaf(PhysicalType::Int) => PhysicalType::Decimal,
            Part::Leaf(PhysicalType::Date) => PhysicalType::Timestamp,
            _ => continue,
        };
        let wider = Slot {
            path: slot.path.clone(),
            kind: Part::Leaf(wider),
        };
        if slots.contains(&wider) {
            slots.remove(&slot);
        }
    }
    slots
}

fn align_leaves(
    mut values: BTreeMap<Slot, Sql>,
    target: &BTreeSet<Slot>,
) -> Result<BTreeMap<Slot, Sql>> {
    for slot in target {
        let (from, to) = match slot.kind {
            Part::Leaf(PhysicalType::Decimal) => (PhysicalType::Int, PhysicalType::Decimal),
            Part::Leaf(PhysicalType::Timestamp) => (PhysicalType::Date, PhysicalType::Timestamp),
            _ => continue,
        };
        let narrower = Slot {
            path: slot.path.clone(),
            kind: Part::Leaf(from),
        };
        if target.contains(&narrower) {
            continue;
        }
        if let Some(value) = values.remove(&narrower) {
            let cast = widen_payload(&value, from, to)?;
            let value = if let Some(other) = values.remove(slot) {
                coalesce(vec![other, cast])
            } else {
                cast
            };
            values.insert(slot.clone(), value);
            let tag = Slot {
                path: slot.path.clone(),
                kind: Part::Tag,
            };
            if let Some(previous) = values.get_mut(&tag) {
                *previous = scalar_case(
                    [(
                        Sql::binary(
                            Operator::Equal,
                            &*previous,
                            Sql::text(from.variant_tag()),
                            false,
                        ),
                        Sql::text(to.variant_tag()),
                    )],
                    previous.clone(),
                );
            }
        }
    }
    Ok(values)
}

impl Layout {
    fn scalar_carrier(&self) -> PhysicalType {
        match self {
            Self::Null => PhysicalType::Text,
            Self::Scalar(layout) => layout.physical,
            Self::Flat(_) => PhysicalType::Variant,
        }
    }

    fn slots(&self) -> Result<BTreeSet<Slot>> {
        match self {
            Self::Null => Ok(BTreeSet::from([Slot::tag()])),
            Self::Scalar(layout) => Ok(BTreeSet::from([
                Slot::tag(),
                Slot::leaf(layout.align_as.unwrap_or(PhysicalType::Variant)),
            ])),
            Self::Flat(slots) => Ok(slots.clone()),
        }
    }

    fn common(&self, other: &Self) -> Result<Self> {
        match (self, other) {
            (Self::Null, Self::Scalar(layout)) | (Self::Scalar(layout), Self::Null) => {
                Ok(Self::Scalar(ScalarLayout {
                    nullable: true,
                    ..*layout
                }))
            }
            (Self::Null, layout) | (layout, Self::Null) => Ok(layout.clone()),
            (Self::Scalar(left), Self::Scalar(right)) => {
                let align_as = match (left.align_as, right.align_as) {
                    (None, known) | (known, None) => known,
                    (Some(a), Some(b)) => {
                        let common = a.common(b);
                        if common == PhysicalType::Variant && a != b {
                            return Ok(Self::Flat(common_slots(self.slots()?, other.slots()?)));
                        }
                        Some(common)
                    }
                };
                Ok(Self::Scalar(ScalarLayout {
                    physical: align_as.unwrap_or_else(|| left.physical.common(right.physical)),
                    nullable: left.nullable || right.nullable,
                    align_as,
                }))
            }
            _ => Ok(Self::Flat(common_slots(self.slots()?, other.slots()?))),
        }
    }

    fn read(&self, relation: &str, column: &str, may_be_absent: bool) -> Value {
        match self {
            Self::Null => Value::Null,
            Self::Scalar(layout) => Value::Scalar(
                Sql::column(
                    relation,
                    column,
                    layout.physical,
                    layout.nullable || may_be_absent,
                ),
                layout.align_as,
            ),
            Self::Flat(slots) => Value::Flat(
                slots
                    .iter()
                    .map(|slot| {
                        (
                            slot.clone(),
                            Sql::column(relation, &slot.column(column), slot.physical(), true),
                        )
                    })
                    .collect(),
            ),
        }
    }
}

impl Value {
    fn map_columns(&mut self, map: &impl Fn(&ColumnRef) -> Option<Sql>) {
        match self {
            Self::Null => {}
            Self::Scalar(value, _) => value.map_columns(map),
            Self::Flat(slots) => slots.values_mut().for_each(|value| value.map_columns(map)),
        }
    }

    fn layout(&self) -> Layout {
        match self {
            Self::Null => Layout::Null,
            Self::Scalar(value, align_as) => Layout::Scalar(ScalarLayout {
                physical: align_as.unwrap_or_else(|| value.physical()),
                nullable: value.nullable(),
                align_as: *align_as,
            }),
            Self::Flat(slots) => Layout::Flat(slots.keys().cloned().collect()),
        }
    }

    fn scalar(self) -> Result<Sql> {
        match self {
            Self::Null => Ok(Sql::null()),
            Self::Scalar(value, _) => Ok(value),
            Self::Flat(slots) => {
                if slots.keys().all(|slot| slot.path.is_empty()) {
                    let mut leaves = slots
                        .into_iter()
                        .filter_map(|(slot, value)| match slot.kind {
                            Part::Tag => None,
                            Part::Leaf(physical) => Some((value, physical)),
                        })
                        .collect::<Vec<_>>();
                    if let Some((_, first)) = leaves.first() {
                        let physical = leaves
                            .iter()
                            .fold(*first, |acc, (_, kind)| acc.common(*kind));
                        if leaves.len() == 1 {
                            return Ok(leaves.pop().unwrap().0);
                        }
                        if physical != PhysicalType::Variant {
                            return Ok(coalesce(
                                leaves
                                    .into_iter()
                                    .map(|(value, source)| {
                                        if source == physical {
                                            Ok(value)
                                        } else {
                                            widen_payload(&value, source, physical)
                                        }
                                    })
                                    .collect::<Result<Vec<_>>>()?,
                            ));
                        }
                    }
                }
                Err(invalid("compound value used as a SQL scalar"))
            }
        }
    }

    fn present(&self) -> Sql {
        match self {
            Self::Null => Sql::null(),
            Self::Scalar(value, _) => value.clone(),
            Self::Flat(slots) => slots.get(&Slot::tag()).cloned().unwrap_or_else(Sql::null),
        }
    }

    fn flat(self) -> Result<BTreeMap<Slot, Sql>> {
        match self {
            Self::Flat(slots) => Ok(slots),
            Self::Null => Ok(BTreeMap::from([(Slot::tag(), Sql::null())])),
            Self::Scalar(value, physical) => {
                let physical = physical.unwrap_or(PhysicalType::Variant);
                let tag = scalar_case(
                    [(
                        null_test(&value, true),
                        literal(&physical.variant_tag().into())?,
                    )],
                    Sql::null(),
                );
                Ok(BTreeMap::from([
                    (Slot::tag(), tag),
                    (Slot::leaf(physical), value),
                ]))
            }
        }
    }

    fn cast(self, cast: Cast, guard: Option<&Sql>) -> Result<Self> {
        if matches!(self, Self::Null) {
            return Ok(Self::Null);
        }
        let target = cast.target();
        let protect = |value: Sql| match guard {
            Some(test) => scalar_case([(test.clone(), value)], Sql::null()),
            None => value,
        };
        match self {
            Self::Scalar(value, physical) => {
                let source = physical.unwrap_or(cast.source());
                let value = if source == target {
                    value
                } else {
                    apply_cast(&value, source, cast)?
                };
                Ok(Self::Scalar(protect(value), Some(target)))
            }
            Self::Flat(slots) => {
                // A refinement selects the compatible payload. Explicit conversions
                // have their own scalar operations; they do not inspect tuple tags.
                let mut values = Vec::new();
                for (slot, value) in &slots {
                    let Part::Leaf(physical) = slot.kind else {
                        continue;
                    };
                    if !slot.path.is_empty()
                        || !(physical == target
                            || physical.common(target) != PhysicalType::Variant
                            || cast.refines_integer()
                                && (physical, target) == (PhysicalType::Decimal, PhysicalType::Int))
                    {
                        continue;
                    }
                    values.push(if physical == target {
                        value.clone()
                    } else {
                        apply_cast(value, physical, cast)?
                    });
                }
                Ok(Self::Scalar(protect(coalesce(values)), Some(target)))
            }
            Self::Null => unreachable!(),
        }
    }

    fn terms(self) -> Vec<Sql> {
        match self {
            Self::Null => vec![Sql::null()],
            Self::Scalar(value, _) => vec![value],
            Self::Flat(slots) => slots.into_values().collect(),
        }
    }

    fn align(self, layout: &Layout) -> Result<Vec<(Option<Slot>, Sql)>> {
        match layout {
            Layout::Null => Ok(vec![(None, Sql::null())]),
            Layout::Scalar(layout) => {
                let value = match (self, &layout.align_as) {
                    (Self::Null, Some(physical)) => null_of(*physical),
                    (Self::Scalar(value, Some(from)), Some(to)) if from != *to => {
                        widen_payload(&value, from, *to)?
                    }
                    (value, _) => value.scalar()?,
                };
                Ok(vec![(None, value)])
            }
            Layout::Flat(slots) => {
                let mut values = align_leaves(self.flat()?, slots)?;
                Ok(slots
                    .iter()
                    .map(|slot| {
                        let value = values
                            .remove(slot)
                            .unwrap_or_else(|| null_of(slot.physical()));
                        (Some(slot.clone()), value)
                    })
                    .collect())
            }
        }
    }

    fn merge(values: Vec<Self>, make: impl Fn(Vec<Sql>) -> Sql) -> Result<Self> {
        let mut layout = Layout::Null;
        for value in &values {
            layout = layout.common(&value.layout())?;
        }
        if let Layout::Flat(slots) = &layout {
            let values = values
                .into_iter()
                .map(|value| align_leaves(value.flat()?, slots))
                .collect::<Result<Vec<_>>>()?;
            Ok(Self::Flat(
                slots
                    .iter()
                    .map(|slot| {
                        let args = values
                            .iter()
                            .map(|value| value.get(slot).cloned().unwrap_or_else(Sql::null))
                            .collect();
                        (slot.clone(), make(args))
                    })
                    .collect(),
            ))
        } else {
            let values = values
                .into_iter()
                .map(|value| Ok(value.align(&layout)?.pop().unwrap().1))
                .collect::<Result<Vec<_>>>()?;
            Ok(Self::Scalar(
                make(values),
                match layout {
                    Layout::Scalar(layout) => layout.align_as,
                    _ => None,
                },
            ))
        }
    }
}

fn coalesce(mut values: Vec<Sql>) -> Sql {
    values.retain(|value| !value.is_untyped_null());
    if let Some(index) = values.iter().position(Sql::is_nonnull_literal) {
        values.truncate(index + 1);
    }
    match values.len() {
        0 => Sql::null(),
        1 => values.pop().unwrap(),
        _ => Sql::native(NativeOp::Coalesce, values),
    }
}

fn null_test(value: &Sql, negated: bool) -> Sql {
    if value.constant().is_some() || value.is_untyped_null() {
        return Sql::bool((!value.is_untyped_null()) == negated);
    }
    Sql::native(
        NativeOp::IsNull {
            negated,
            wrapped: true,
        },
        [value.clone()],
    )
}

fn physical_type(value: Value) -> Result<Sql> {
    match value {
        Value::Null => Ok(Sql::null()),
        Value::Scalar(value, Some(physical)) if physical != PhysicalType::Variant => {
            Ok(scalar_case(
                [(
                    null_test(&value, true),
                    literal(&physical.variant_tag().into())?,
                )],
                Sql::null(),
            ))
        }
        Value::Scalar(value, _) => Ok(variant_type(&value)),
        Value::Flat(slots) => Ok(slots.get(&Slot::tag()).cloned().unwrap_or_else(Sql::null)),
    }
}

fn is_array_empty(value: &Sql) -> Sql {
    let carrier = scalar::render_variant(value);
    Sql::binary(
        Operator::Equal,
        Sql::call(Call::ArraySize, [carrier]),
        Sql::int(0),
        true,
    )
}

fn variant_type(value: &Sql) -> Sql {
    Sql::call(Call::Typeof, [scalar::render_variant(value)])
}

fn compare(left: Value, right: Value, negate: bool) -> Result<Sql> {
    let operator = if negate {
        Operator::NotEqual
    } else {
        Operator::Equal
    };
    if !matches!(left, Value::Flat(_)) && !matches!(right, Value::Flat(_)) {
        if let (Value::Scalar(left, Some(a)), Value::Scalar(right, Some(b))) = (&left, &right) {
            use PhysicalType::*;
            let numeric = |kind| matches!(kind, Int | Decimal | Double);
            if a.common(*b) == Variant
                && *a != Variant
                && *b != Variant
                && !(numeric(*a) && numeric(*b))
            {
                let absent = Sql::predicates(
                    false,
                    true,
                    [null_test(left, false), null_test(right, false)],
                );
                return Ok(scalar_case([(absent, Sql::null())], Sql::bool(negate)));
            }
        }
        let boolean = matches!(
            (&left, &right),
            (
                Value::Scalar(_, Some(PhysicalType::Bool)),
                Value::Scalar(_, Some(PhysicalType::Bool))
            )
        );
        let (left, right) = (left.scalar()?, right.scalar()?);
        if boolean {
            for (value, constant) in [(&left, &right), (&right, &left)] {
                if let Some(truth) = constant.constant_bool() {
                    return Ok(if truth != negate {
                        value.clone()
                    } else {
                        Sql::unary(Unary::Not, value, true)
                    });
                }
            }
        }
        if left.is_untyped_null() || right.is_untyped_null() {
            if (left.constant().is_some() || left.is_untyped_null())
                && (right.constant().is_some() || right.is_untyped_null())
            {
                return Ok(Sql::null());
            }
        }
        match (left.constant(), right.constant()) {
            (Some(a @ Literal::Text(_)), Some(b @ Literal::Text(_)))
            | (Some(a @ Literal::Boolean(_)), Some(b @ Literal::Boolean(_))) => {
                return Ok(Sql::bool((a == b) != negate))
            }
            _ => {}
        }
        return Ok(Sql::binary(operator, left, right, true));
    }
    let equal = match union_scalar_equality(&left, &right)? {
        Some(equal) => Some(equal),
        None => union_scalar_equality(&right, &left)?,
    };
    if let Some(equal) = equal {
        return Ok(if negate {
            Sql::unary(Unary::Not, equal, true)
        } else {
            equal
        });
    }
    let present = Sql::predicates(
        true,
        true,
        [
            null_test(&left.present(), true),
            null_test(&right.present(), true),
        ],
    );
    let slots = common_slots(left.layout().slots()?, right.layout().slots()?);
    let left = align_leaves(left.flat()?, &slots)?;
    let right = align_leaves(right.flat()?, &slots)?;
    let parts = slots
        .into_iter()
        .map(|slot| {
            let left = left.get(&slot).cloned().unwrap_or_else(Sql::null);
            let right = right.get(&slot).cloned().unwrap_or_else(Sql::null);
            Sql::compare(Binary::NullSafe, left, right, true)
        })
        .collect::<Vec<_>>();
    let equal = Sql::predicates(true, true, parts);
    let result = if negate {
        Sql::unary(Unary::Not, equal, false)
    } else {
        equal
    };
    Ok(scalar_case([(present, result)], Sql::null()))
}

fn union_scalar_equality(union: &Value, scalar: &Value) -> Result<Option<Sql>> {
    let Value::Flat(slots) = union else {
        return Ok(None);
    };
    let Value::Scalar(probe, Some(probe_type)) = scalar else {
        return Ok(None);
    };
    if *probe_type == PhysicalType::Variant || slots.keys().any(|slot| !slot.path.is_empty()) {
        return Ok(None);
    }
    let Some(tag) = slots.get(&Slot::tag()) else {
        return Ok(None);
    };
    let mut matches = Vec::new();
    for (slot, value) in slots {
        let Part::Leaf(carrier) = slot.kind else {
            continue;
        };
        let common = carrier.common(*probe_type);
        if common == PhysicalType::Variant {
            continue;
        }
        let value = if carrier == common {
            value.clone()
        } else {
            widen_payload(value, carrier, common)?
        };
        let probe = if *probe_type == common {
            probe.clone()
        } else {
            widen_payload(probe, *probe_type, common)?
        };
        matches.push(Sql::predicates(
            true,
            true,
            [
                Sql::binary(
                    Operator::Equal,
                    tag,
                    Sql::text(carrier.variant_tag()),
                    false,
                ),
                Sql::binary(Operator::Equal, value, probe, false),
            ],
        ));
    }
    let equal = if matches.is_empty() {
        Sql::bool(false)
    } else {
        Sql::predicates(false, true, matches)
    };
    Ok(Some(scalar_case(
        [(
            Sql::predicates(
                false,
                true,
                [null_test(tag, false), null_test(probe, false)],
            ),
            Sql::null(),
        )],
        equal,
    )))
}

fn distinct(value: Value) -> Sql {
    let present = value.present();
    let args = match value {
        Value::Flat(slots) => {
            let mut arguments = vec![present];
            for (slot, value) in slots {
                // Snowflake COUNT DISTINCT over several columns skips rows
                // containing NULL in any argument. Preserve present tuples
                // with null leaves by counting the null flag and a typed fill.
                let fill: Sql = match slot.physical() {
                    PhysicalType::Bool => Sql::bool(false),
                    PhysicalType::Int | PhysicalType::Double | PhysicalType::Decimal => Sql::int(0),
                    PhysicalType::Text => Sql::text(""),
                    PhysicalType::Date => {
                        super::super::scalar::temporal_fill(PhysicalType::Date, "1970-01-01")
                    }
                    PhysicalType::Timestamp => {
                        scalar::timestamp_literal("1970-01-01T00:00:00+00:00")
                    }
                    PhysicalType::Time => {
                        super::super::scalar::temporal_fill(PhysicalType::Time, "00:00:00")
                    }
                    PhysicalType::Variant => scalar::render_variant(&Sql::bool(false)),
                };
                arguments.push(null_test(&value, false));
                arguments.push(Sql::native(NativeOp::Coalesce, [value, fill]));
            }
            arguments
        }
        value => value.terms(),
    };
    Sql::call(
        Call::NullIf,
        [Sql::native(NativeOp::DistinctCount, args), Sql::int(0)],
    )
}

struct Scope<'a> {
    relations: HashMap<&'a str, (&'a Schema, bool)>,
    expressions: RefCell<HashMap<Sql, Value>>,
}

fn expression(value: &Sql, scope: &Scope<'_>) -> Result<Value> {
    if let Some(cached) = scope.expressions.borrow().get(value).cloned() {
        return Ok(cached);
    }
    let lowered = lower_expression(value, scope)?;
    scope
        .expressions
        .borrow_mut()
        .insert(value.clone(), lowered.clone());
    Ok(lowered)
}

fn lower_expression(value: &Sql, scope: &Scope<'_>) -> Result<Value> {
    match value.0.as_ref() {
        Expression::Literal(_)
        | Expression::Parameter { .. }
        | Expression::AllColumns(_)
        | Expression::FlattenValue => Ok(Value::Scalar(value.clone(), None)),
        Expression::Column(column) => Ok(scope
            .relations
            .get(column.relation.as_str())
            .and_then(|(schema, may_be_absent)| {
                let (_, layout) = schema.iter().find(|(name, _)| name == &column.name)?;
                Some((layout, *may_be_absent))
            })
            .map_or_else(
                || Value::Scalar(value.clone(), None),
                |(layout, may_be_absent)| {
                    layout.read(&column.relation, &column.name, may_be_absent)
                },
            )),
        Expression::Alias { value, .. } | Expression::Shared(_, value) => expression(value, scope),
        Expression::GroupAggregate(value) => {
            let value = expression(value, scope)?.scalar()?;
            Ok(Value::Scalar(value.group_aggregate(), None))
        }
        Expression::Native(op, parts) => {
            let parts = parts
                .iter()
                .map(|arg| expression(arg, scope)?.scalar())
                .collect::<Result<Vec<_>>>()?;
            Ok(Value::Scalar(Sql::native(*op, parts), None))
        }
        Expression::Value(op, args) => operation(*op, args, scope),
    }
}

fn ordering(value: &Sql, scope: &Scope<'_>) -> Result<Vec<Sql>> {
    if let Expression::Value(ValueOp::Order { nulls_last }, args) = value.0.as_ref() {
        let terms = expression(&args[0], scope)?.terms();
        Ok(terms
            .into_iter()
            .map(|term| {
                Sql::native(
                    NativeOp::Order {
                        ascending: true,
                        nulls_last: *nulls_last,
                    },
                    [term],
                )
            })
            .collect())
    } else {
        Ok(vec![expression(value, scope)?.scalar()?])
    }
}

fn operation(op: ValueOp, args: &[Sql], scope: &Scope<'_>) -> Result<Value> {
    let get = |index: usize| expression(&args[index], scope);
    let all = || {
        args.iter()
            .map(|arg| expression(arg, scope))
            .collect::<Result<Vec<_>>>()
    };
    let scalar = |sql, physical| Ok(Value::Scalar(sql, Some(physical)));
    match op {
        ValueOp::Null => Ok(Value::Null),
        ValueOp::TypedNull(physical) => scalar(Sql::value(op, []), physical),
        ValueOp::Scalar {
            carrier: physical, ..
        } => Ok(match get(0)? {
            Value::Scalar(value, existing) => Value::Scalar(value, existing.or(Some(physical))),
            value => value,
        }),
        ValueOp::MovablePredicate => {
            scalar(Sql::value(op, [get(0)?.scalar()?]), PhysicalType::Bool)
        }
        ValueOp::WindowResult => Ok(match get(0)? {
            Value::Scalar(value, physical) => Value::Scalar(Sql::value(op, [value]), physical),
            Value::Flat(slots) => Value::Flat(
                slots
                    .into_iter()
                    .map(|(slot, value)| (slot, Sql::value(op, [value])))
                    .collect(),
            ),
            Value::Null => Value::Null,
        }),
        ValueOp::Product => {
            let mut slots = BTreeMap::from([(
                Slot::tag(),
                literal(&format!("product:{}", args.len()).into())?,
            )]);
            for (index, value) in all()?.into_iter().enumerate() {
                for (mut slot, value) in value.flat()? {
                    slot.path.insert(0, index);
                    slots.insert(slot, value);
                }
            }
            Ok(Value::Flat(slots))
        }
        ValueOp::Field { position, carrier } => match get(0)? {
            Value::Null => Ok(Value::Null),
            Value::Scalar(value, _) => {
                let value = Sql::call(Call::Get, [value, Sql::int(position as u64)]);
                let value = Value::Scalar(value, Some(PhysicalType::Variant));
                if carrier == PhysicalType::Variant {
                    Ok(value)
                } else {
                    value.cast(scalar::product_cast(carrier), None)
                }
            }
            Value::Flat(slots) => {
                let parts = slots
                    .into_iter()
                    .filter_map(|(mut slot, value)| {
                        if slot.path.first() == Some(&position) {
                            slot.path.remove(0);
                            Some((slot, value))
                        } else {
                            None
                        }
                    })
                    .collect::<BTreeMap<_, _>>();
                if parts.is_empty() {
                    return Ok(Value::Null);
                }
                let value = Value::Flat(parts);
                if carrier == PhysicalType::Variant {
                    Ok(value)
                } else {
                    value.cast(scalar::product_cast(carrier), None)
                }
            }
        },
        ValueOp::Variant => match get(0)? {
            Value::Scalar(value, None | Some(PhysicalType::Variant)) => {
                scalar(value, PhysicalType::Variant)
            }
            Value::Null => Ok(Value::Null),
            value => Ok(Value::Flat(value.flat()?)),
        },
        ValueOp::Case => {
            let (fallback, arms) = args
                .split_last()
                .ok_or_else(|| invalid("CASE has no result"))?;
            let mut conditions = Vec::new();
            let mut results = Vec::new();
            for arm in arms.chunks_exact(2) {
                conditions.push(expression(&arm[0], scope)?.scalar()?);
                results.push(expression(&arm[1], scope)?);
            }
            results.push(expression(fallback, scope)?);
            Value::merge(results, |mut values| {
                let fallback = values.pop().unwrap();
                scalar_case(conditions.iter().cloned().zip(values), fallback)
            })
        }
        ValueOp::Coalesce => {
            let values = all()?;
            if values.iter().any(|value| matches!(value, Value::Flat(_))) {
                let mut conditions = values
                    .iter()
                    .map(|value| null_test(&value.present(), true))
                    .collect::<Vec<_>>();
                conditions.pop();
                Value::merge(values, |mut values| {
                    let fallback = values.pop().unwrap();
                    scalar_case(conditions.iter().cloned().zip(values), fallback)
                })
            } else {
                Value::merge(values, coalesce)
            }
        }
        ValueOp::IsNull(negated) => {
            scalar(null_test(&get(0)?.present(), negated), PhysicalType::Bool)
        }
        ValueOp::Equal(negated) => scalar(compare(get(0)?, get(1)?, negated)?, PhysicalType::Bool),
        ValueOp::Boolean { and } => {
            let left = get(0)?.scalar()?;
            let right = get(1)?.scalar()?;
            let value = match (left.constant_bool(), right.constant_bool()) {
                (Some(constant), _) | (_, Some(constant)) if constant != and => Sql::bool(constant),
                (Some(constant), _) if constant == and => right,
                (_, Some(constant)) if constant == and => left,
                _ => Sql::predicates(and, true, [left, right]),
            };
            scalar(value, PhysicalType::Bool)
        }
        ValueOp::ComponentEqual => {
            let (left, right) = (get(0)?, get(1)?);
            if matches!(left, Value::Flat(_)) || matches!(right, Value::Flat(_)) {
                let both_missing = Sql::predicates(
                    true,
                    true,
                    [
                        null_test(&left.present(), false),
                        null_test(&right.present(), false),
                    ],
                );
                scalar(
                    Sql::native(
                        NativeOp::Coalesce,
                        [compare(left, right, false)?, both_missing],
                    ),
                    PhysicalType::Bool,
                )
            } else {
                scalar(
                    Sql::compare(Binary::NullSafe, left.scalar()?, right.scalar()?, true),
                    PhysicalType::Bool,
                )
            }
        }
        ValueOp::Arithmetic(operator) => {
            let left = get(0)?.scalar()?;
            let right = get(1)?.scalar()?;
            Ok(Value::Scalar(
                Sql::binary(operator, left, right, true),
                None,
            ))
        }
        ValueOp::In => {
            let mut values = all()?;
            let value = values.remove(0);
            if matches!(value, Value::Flat(_))
                || values.iter().any(|value| matches!(value, Value::Flat(_)))
            {
                let tests = values
                    .into_iter()
                    .map(|other| compare(value.clone(), other, false))
                    .collect::<Result<Vec<_>>>()?;
                scalar(Sql::predicates(false, true, tests), PhysicalType::Bool)
            } else {
                let values = values
                    .into_iter()
                    .map(Value::scalar)
                    .collect::<Result<Vec<_>>>()?;
                scalar(
                    Sql::in_list(value.scalar()?, values, true),
                    PhysicalType::Bool,
                )
            }
        }
        ValueOp::IsProduct | ValueOp::IsUnit => {
            let unit = op == ValueOp::IsUnit;
            let test = match get(0)? {
                Value::Null => Sql::null(),
                Value::Scalar(value, None | Some(PhysicalType::Variant)) if unit => {
                    is_array_empty(&value)
                }
                Value::Scalar(value, None | Some(PhysicalType::Variant)) => {
                    Sql::call(Call::IsArray, [scalar::render_variant(&value)])
                }
                Value::Scalar(value, _) => {
                    scalar_case([(null_test(&value, true), Sql::bool(false))], Sql::null())
                }
                Value::Flat(slots) => {
                    let tag = slots.get(&Slot::tag()).cloned().unwrap_or_else(Sql::null);
                    if unit {
                        Sql::binary(Operator::Equal, tag, Sql::text("product:0"), true)
                    } else {
                        Sql::compare(Binary::Like, tag, Sql::text("product:%"), true)
                    }
                }
            };
            scalar(test, PhysicalType::Bool)
        }
        ValueOp::Decode { mask, unit } => {
            let value = get(0)?;
            if matches!(value, Value::Flat(_) | Value::Null) {
                return Ok(value);
            }
            use PhysicalType::*;
            let input = value.scalar()?;
            let tag = if args.len() > 1 {
                get(1)?.scalar()?
            } else {
                variant_type(&input)
            };
            let mut slots = BTreeMap::new();
            let mut tags = Vec::new();
            if unit {
                tags.push((is_array_empty(&input), literal(&"product:0".into())?));
            }
            for physical in [Bool, Int, Decimal, Double, Text, Date, Timestamp, Time] {
                if mask & (1 << (physical as u8)) == 0 {
                    continue;
                }
                let label = literal(&physical.variant_tag().into())?;
                let (condition, cast) =
                    stored_payload(&input, &tag, physical, mask & (1 << (Int as u8)) != 0)?;
                tags.push((condition.clone(), label));
                slots.insert(
                    Slot::leaf(physical),
                    scalar_case([(condition, cast)], Sql::null()),
                );
            }
            slots.insert(Slot::tag(), scalar_case(tags, Sql::null()));
            Ok(Value::Flat(slots))
        }
        ValueOp::Display(mask) => {
            let format = |value: &Sql, physical| crate::sql::scalar::display(value, physical, mask);
            let sql = match get(0)? {
                Value::Flat(slots) => {
                    let tag = slots.get(&Slot::tag()).cloned().unwrap_or_else(Sql::null);
                    let arms = slots
                        .iter()
                        .filter_map(|(slot, value)| {
                            let Part::Leaf(physical) = slot.kind else {
                                return None;
                            };
                            if !slot.path.is_empty() {
                                return None;
                            }
                            Some(literal(&physical.variant_tag().into()).and_then(|kind| {
                                Ok((
                                    Sql::binary(Operator::Equal, &tag, kind, true),
                                    format(value, physical),
                                ))
                            }))
                        })
                        .collect::<Result<Vec<_>>>()?;
                    if arms.is_empty() {
                        Sql::null()
                    } else {
                        scalar_case(arms, Sql::null())
                    }
                }
                Value::Scalar(value, physical) => {
                    format(&value, physical.unwrap_or(PhysicalType::Variant))
                }
                Value::Null => Sql::null(),
            };
            scalar(sql, PhysicalType::Text)
        }
        ValueOp::TypeName => scalar(physical_type(get(0)?)?, PhysicalType::Text),
        ValueOp::Order { nulls_last } => Ok(Value::Scalar(
            Sql::native(
                NativeOp::Order {
                    ascending: true,
                    nulls_last,
                },
                [get(0)?.scalar()?],
            ),
            None,
        )),
        ValueOp::Count => scalar(
            Sql::call(
                Call::NullIf,
                [Sql::call(Call::Count, [get(0)?.present()]), Sql::int(0)],
            ),
            PhysicalType::Int,
        ),
        ValueOp::DistinctCount => scalar(distinct(get(0)?), PhysicalType::Int),
        ValueOp::Window {
            name,
            arguments,
            partition,
            running,
        } => {
            let (values, clauses) = args.split_at(arguments);
            let (partition, order) = clauses.split_at(partition);
            let mut values = values
                .iter()
                .map(|value| expression(value, scope))
                .collect::<Result<Vec<_>>>()?;
            let partition = partition
                .iter()
                .map(|value| expression(value, scope))
                .collect::<Result<Vec<_>>>()?
                .into_iter()
                .flat_map(Value::terms)
                .collect::<Vec<_>>();
            let order = order
                .iter()
                .map(|value| ordering(value, scope))
                .collect::<Result<Vec<_>>>()?
                .into_iter()
                .flatten()
                .collect::<Vec<_>>();
            let window = |args: Vec<Sql>| {
                Sql::native(
                    NativeOp::Window {
                        name,
                        arguments: args.len(),
                        partition: partition.len(),
                        running,
                    },
                    args.into_iter()
                        .chain(partition.iter().cloned())
                        .chain(order.iter().cloned()),
                )
            };
            if name != Some(Window::Lag) {
                let args = values
                    .into_iter()
                    .map(Value::scalar)
                    .collect::<Result<Vec<_>>>()?;
                return Ok(Value::Scalar(window(args), None));
            }
            let value = values.remove(0);
            let offset = values.first().cloned().map(Value::scalar).transpose()?;
            let lag = |value: Sql, default: Option<Sql>| {
                let args = [value]
                    .into_iter()
                    .chain(offset.iter().cloned())
                    .chain(default)
                    .collect();
                window(args)
            };
            if let Some(default) = values.pop().filter(|_| arguments > 2) {
                Value::merge(vec![value, default], |mut values| {
                    let default = values.pop();
                    lag(values.pop().unwrap(), default)
                })
            } else {
                Ok(match value {
                    Value::Flat(slots) => Value::Flat(
                        slots
                            .into_iter()
                            .map(|(slot, value)| (slot, lag(value, None)))
                            .collect(),
                    ),
                    Value::Scalar(value, physical) => Value::Scalar(lag(value, None), physical),
                    Value::Null => Value::Null,
                })
            }
        }
        ValueOp::Cast(cast) => {
            let guard = args.get(1).map(|_| get(1)?.scalar()).transpose()?;
            get(0)?.cast(cast, guard.as_ref())
        }
    }
}

enum Tree {
    Select(Select, Vec<(String, Value)>),
    Union(Vec<Tree>, bool),
}

fn check_union_width(actual: usize, expected: usize) -> Result<()> {
    (actual == expected)
        .then_some(())
        .ok_or_else(|| invalid("UNION branches have different widths"))
}

impl Tree {
    fn emit(self, layout: &Schema) -> Result<Query> {
        match self {
            Self::Select(mut select, values) => {
                check_union_width(values.len(), layout.len())?;
                select.projection = values
                    .into_iter()
                    .zip(layout)
                    .map(|((name, value), (_, layout))| {
                        Ok(value.align(layout)?.into_iter().map(move |(slot, sql)| {
                            let column = slot.map_or(name.clone(), |slot| slot.column(&name));
                            sql.aliased(&column)
                        }))
                    })
                    .collect::<Result<Vec<_>>>()?
                    .into_iter()
                    .flatten()
                    .collect();
                Ok(select.query())
            }
            Self::Union(inputs, all) => Ok(Query::union(
                inputs
                    .into_iter()
                    .map(|input| input.emit(layout))
                    .collect::<Result<Vec<_>>>()?,
                all,
            )),
        }
    }
}

fn scope<'a>(
    inputs: impl Iterator<Item = (&'a From, bool)>,
    schemas: &'a HashMap<String, Schema>,
) -> Scope<'a> {
    let relations = inputs
        .filter_map(|(input, may_be_absent)| {
            let RelationRef::Cte(name) = &input.relation else {
                return None;
            };
            Some((
                input.alias.as_deref().unwrap_or(name),
                (schemas.get(name)?, may_be_absent),
            ))
        })
        .collect();
    Scope {
        relations,
        expressions: RefCell::default(),
    }
}

fn select_values(select: Select, scopes: &Scope<'_>) -> Result<Vec<(String, Value)>> {
    let mut result = Vec::new();
    for (index, part) in select.projection.iter().enumerate() {
        match part.0.as_ref() {
            Expression::AllColumns(name) => {
                let (columns, may_be_absent) = scopes
                    .relations
                    .get(name.as_str())
                    .ok_or_else(|| invalid("wildcard has no relation schema"))?;
                result.extend(columns.iter().map(|(column, layout)| {
                    (column.clone(), layout.read(name, column, *may_be_absent))
                }));
            }
            _ => {
                let name = part
                    .output_name()
                    .map(str::to_owned)
                    .unwrap_or_else(|| numbered_name("__column_", index));
                let value = expression(part, scopes)
                    .map_err(|error| invalid(format!("SQL projection {name}: {error}")))?;
                result.push((name, value));
            }
        }
    }
    Ok(result)
}

/// Both sides of an equality use the same exact carrier. Aligning only
/// the intersection of layouts would drop a payload when (for example) a
/// stored Integer and a Decimal probe occupy different columns.
fn lookup_parts(
    mut probe: Value,
    mut target: Value,
    null_safe: bool,
) -> Result<Vec<(bool, Sql, Sql)>> {
    let decode_variant = |value: &Sql, carrier| {
        let tag = variant_type(&value);
        let (condition, payload) = stored_payload(value, &tag, carrier, false)?;
        Ok::<_, CoreError>(Value::Scalar(
            scalar_case([(condition, payload)], Sql::null()),
            Some(carrier),
        ))
    };
    let matching_leaf = |slots: &BTreeMap<Slot, Sql>, carrier: PhysicalType| {
        slots.iter().find_map(|(slot, value)| match slot.kind {
            Part::Leaf(kind)
                if slot.path.is_empty()
                    && (kind == carrier || kind.common(carrier) != PhysicalType::Variant) =>
            {
                Some(Value::Scalar(value.clone(), Some(kind)))
            }
            _ => None,
        })
    };
    // For strict equality with one scalar, only its compatible payload can
    // match. A different alternative yields NULL in that payload column.
    // A null-safe comparison must also distinguish missing and wrong type.
    if !null_safe {
        match (&probe, &target) {
            (Value::Flat(slots), Value::Scalar(_, Some(carrier))) => {
                if let Some(leaf) = matching_leaf(slots, *carrier) {
                    probe = leaf;
                }
            }
            (Value::Scalar(_, Some(carrier)), Value::Flat(slots)) => {
                if let Some(leaf) = matching_leaf(slots, *carrier) {
                    target = leaf;
                }
            }
            _ => {}
        }
        use PhysicalType::Variant;
        match (&probe, &target) {
            (Value::Scalar(value, Some(Variant)), Value::Scalar(_, Some(carrier)))
                if *carrier != Variant =>
            {
                probe = decode_variant(value, *carrier)?;
            }
            (Value::Scalar(_, Some(carrier)), Value::Scalar(value, Some(Variant)))
                if *carrier != Variant =>
            {
                target = decode_variant(value, *carrier)?;
            }
            _ => {}
        }
    }
    let layout = probe.layout().common(&target.layout())?;
    let compound = matches!(layout, Layout::Flat(_));
    let left = probe.align(&layout)?;
    let right = target.align(&layout)?;
    Ok(left
        .into_iter()
        .zip(right)
        .map(|((slot, probe), (_, target))| {
            let optional = compound && slot.as_ref() != Some(&Slot::tag());
            (optional, probe, target)
        })
        .collect())
}

#[derive(Default)]
struct LookupStages {
    ctes: Vec<(String, Query)>,
    by_query: HashMap<Query, String>,
    next: usize,
}

impl LookupStages {
    fn take_name(&mut self, role: &str) -> String {
        self.next += 1;
        format!("__typeql_{role}_{}", self.next)
    }

    fn stage(&mut self, role: &str, select: Select) -> RelationRef {
        let query = select.query();
        let name = if let Some(name) = self.by_query.get(&query) {
            name.clone()
        } else {
            let name = self.take_name(role);
            self.by_query.insert(query.clone(), name.clone());
            self.ctes.push((name.clone(), query));
            name
        };
        RelationRef::Cte(name)
    }

    fn keys(
        &mut self,
        keys: Vec<JoinKey>,
        mut target: From,
        inner: bool,
        scopes: &Scope<'_>,
    ) -> Result<JoinClause> {
        let alias = target
            .alias
            .clone()
            .ok_or_else(|| invalid("lookup has no target alias"))?;
        let mut result = Vec::new();
        let mut projected = BTreeMap::<Sql, String>::new();
        for key in keys {
            let probe = expression(&key.probe, scopes)?;
            let column = Sql::column_like(&alias, &key.column, &key.probe);
            let value = expression(&column, scopes)?;
            // An untyped raw column keeps its original SQL representation.
            if matches!(value, Value::Scalar(_, None)) || matches!(probe, Value::Scalar(_, None)) {
                result.push(JoinKey {
                    probe: probe.scalar()?,
                    ..key
                });
                continue;
            }
            for (optional, probe, value) in lookup_parts(probe, value, key.null_safe)? {
                let column = if let Some(column) = value.as_column() {
                    column.name.clone()
                } else {
                    let next = projected.len() + 1;
                    projected
                        .entry(value)
                        .or_insert_with(|| numbered_name("__typeql_aligned_key_", next))
                        .clone()
                };
                result.push(JoinKey {
                    probe,
                    column,
                    null_safe: key.null_safe || optional,
                });
            }
        }
        if !projected.is_empty() {
            let mut projection = scopes
                .relations
                .get(alias.as_str())
                .ok_or_else(|| invalid("aligned lookup target has no schema"))?
                .0
                .iter()
                .flat_map(|(name, layout)| match layout {
                    Layout::Null | Layout::Scalar(_) => {
                        vec![Sql::column(&alias, name, layout.scalar_carrier(), true).aliased(name)]
                    }
                    Layout::Flat(slots) => slots
                        .iter()
                        .map(|slot| {
                            let name = slot.column(name);
                            Sql::column(&alias, &name, slot.physical(), true).aliased(&name)
                        })
                        .collect(),
                })
                .collect::<Vec<_>>();
            projection.extend(
                projected
                    .into_iter()
                    .map(|(value, name)| value.aliased(&name)),
            );
            let mut input = Select::new(projection);
            input.from = Some(target.clone());
            target.relation = self.stage("lookup_target", input);
        }
        Ok(JoinClause::Equal {
            target,
            keys: result,
            inner,
        })
    }

    fn project_probes(&mut self, select: &mut Select, values: &mut [(String, Value)]) {
        while let Some(position) = select.joins.iter_mut().position(|join| {
            join.equality_keys()
                .iter()
                .any(|key| key.probe.as_column().is_none())
        }) {
            let stage_alias = self.take_name("lookup_input");
            let mut following = select.joins.split_off(position);
            let scope = select
                .from
                .iter()
                .filter_map(|from| from.alias.clone())
                .chain(
                    select
                        .joins
                        .iter()
                        .filter_map(JoinClause::alias)
                        .map(str::to_owned),
                )
                .collect::<BTreeSet<_>>();
            let mut operands = BTreeMap::new();
            for key in following[0].equality_keys() {
                if key.probe.as_column().is_none() {
                    let next = operands.len() + 1;
                    let name = operands
                        .entry(key.probe.clone())
                        .or_insert_with(|| numbered_name("__typeql_lookup_key_", next));
                    key.probe = Sql::column_like(&stage_alias, name, &key.probe);
                }
            }

            // Projection values here are already physical. Carry only the
            // columns needed by the remaining joins and output expressions.
            let preceding = std::mem::replace(&mut select.joins, following);
            let mut carried = BTreeMap::<ColumnRef, String>::new();
            let mut carry = |column: &ColumnRef| {
                if scope.contains(&column.relation) {
                    let next = carried.len() + 1;
                    carried
                        .entry(column.clone())
                        .or_insert_with(|| numbered_name("__typeql_input_column_", next));
                }
            };
            for (_, value) in values.iter_mut() {
                match value {
                    Value::Null => {}
                    Value::Scalar(value, _) => value.visit_columns(&mut carry),
                    Value::Flat(slots) => slots
                        .values()
                        .for_each(|value| value.visit_columns(&mut carry)),
                }
            }
            select.expressions_mut(|value| value.visit_columns(&mut carry));

            let map = |column: &ColumnRef| {
                carried
                    .get(column)
                    .map(|name| column.at(&stage_alias, name))
            };
            for (_, value) in values.iter_mut() {
                value.map_columns(&map);
            }
            select.expressions_mut(|value| value.map_columns(&map));

            let mut projection = carried
                .into_iter()
                .map(|(column, name)| column.at(&column.relation, &column.name).aliased(&name))
                .collect::<Vec<_>>();
            projection.extend(
                operands
                    .into_iter()
                    .map(|(value, name)| value.aliased(&name)),
            );
            let mut stage = Select::new(projection);
            stage.from = select.from.take();
            stage.joins = preceding;
            select.from = Some(From::aliased(
                self.stage("lookup_probes", stage),
                &stage_alias,
            ));
        }
    }
}

fn lower(
    query: &Query,
    schemas: &HashMap<String, Schema>,
    stages: &mut LookupStages,
) -> Result<(Tree, Schema)> {
    match query.0.as_ref() {
        Node::Select(select) => {
            let scopes = scope(
                select
                    .from
                    .iter()
                    .map(|from| (from, false))
                    .chain(select.joins.iter().map(|join| {
                        (
                            join.target(),
                            matches!(join, JoinClause::Equal { inner: false, .. }),
                        )
                    })),
                schemas,
            );
            let mut values = select_values(select.clone(), &scopes)?;
            let mut output = select.clone();
            output.joins = select
                .joins
                .iter()
                .map(|join| match join {
                    JoinClause::Cross(_) => Ok(join.clone()),
                    JoinClause::Equal {
                        target,
                        keys: parts,
                        inner,
                    } => stages.keys(parts.clone(), target.clone(), *inner, &scopes),
                    JoinClause::Temporal { .. } => Err(invalid("temporal lookup was not aligned")),
                })
                .collect::<Result<_>>()?;
            for clause in &mut output.clauses {
                let (values, split) = match clause {
                    Clause::Group(values) => (values, true),
                    Clause::Where(values) | Clause::Having(values) | Clause::Qualify(values) => {
                        (values, false)
                    }
                    Clause::Order(terms) => {
                        *terms = terms
                            .iter()
                            .map(|value| ordering(value, &scopes))
                            .collect::<Result<Vec<_>>>()?
                            .into_iter()
                            .flatten()
                            .collect();
                        continue;
                    }
                    Clause::GroupingSets { keys, .. } => (keys, false),
                    Clause::Limit(_) => continue,
                };
                *values = values
                    .iter()
                    .map(|value| {
                        let value = expression(value, &scopes)?;
                        if split {
                            Ok(value.terms())
                        } else {
                            Ok(vec![value.scalar()?])
                        }
                    })
                    .collect::<Result<Vec<_>>>()?
                    .into_iter()
                    .flatten()
                    .collect();
            }
            for clause in &mut output.clauses {
                if let Clause::Where(terms) = clause {
                    terms.retain(|term| term.constant_bool() != Some(true));
                }
            }
            output
                .clauses
                .retain(|clause| !matches!(clause, Clause::Where(terms) if terms.is_empty()));
            output.projection.clear();
            stages.project_probes(&mut output, &mut values);
            let layout = values
                .iter()
                .map(|(name, value)| (name.clone(), value.layout()))
                .collect();
            Ok((Tree::Select(output, values), layout))
        }
        Node::Union { inputs, all } => {
            let mut children = Vec::new();
            let mut layout: Option<Schema> = None;
            for input in inputs {
                let (node, columns) = lower(input, schemas, stages)?;
                if let Some(layout) = &mut layout {
                    check_union_width(columns.len(), layout.len())?;
                    for ((_, accumulated), (_, layout)) in layout.iter_mut().zip(columns) {
                        *accumulated = accumulated.common(&layout)?;
                    }
                } else {
                    layout = Some(columns);
                }
                children.push(node);
            }
            Ok((Tree::Union(children, *all), layout.unwrap_or_default()))
        }
    }
}

pub(super) fn normalize(
    ctes: &[(String, Query)],
    output: &Query,
) -> Result<(Vec<(String, Query)>, Query)> {
    let mut schemas = HashMap::new();
    let mut stages = LookupStages::default();
    for (name, input) in ctes {
        let (tree, layout) = lower(input, &schemas, &mut stages)
            .map_err(|error| invalid(format!("relation {name}: {error}")))?;
        stages.ctes.push((name.clone(), tree.emit(&layout)?));
        schemas.insert(name.clone(), layout);
    }
    let (tree, layout) = lower(output, &schemas, &mut stages)?;
    let mut layout = layout;
    for (_, column) in &mut layout {
        if let Layout::Flat(slots) = column {
            let mut physical = None;
            for slot in slots.iter() {
                if !slot.path.is_empty() {
                    return Err(invalid("display projection contains a product"));
                }
                if let Part::Leaf(kind) = slot.kind {
                    physical = Some(physical.map_or(kind, |old: PhysicalType| old.common(kind)));
                }
            }
            if physical == Some(PhysicalType::Variant) {
                return Err(invalid("display projection has no scalar carrier"));
            }
            *column = Layout::Scalar(ScalarLayout {
                physical: physical.unwrap_or(PhysicalType::Text),
                nullable: true,
                align_as: physical,
            });
        }
    }
    Ok((stages.ctes, tree.emit(&layout)?))
}
