//! Lower logical records and sums to ordinary SQL columns.
use super::{
    Binary, Call, Clause, ColumnRef, Expression, From, JoinClause, JoinKey, Literal, NativeOp,
    Node, Query, RelationRef, Select, Shape, Sql, Unary, ValueOp,
};
use crate::{
    formula::{Operator, Window},
    sql::{
        numbered_name,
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

fn match_column(schema: &Schema) -> String {
    let mut name = "__typeql_join_present".to_string();
    while schema.iter().any(|(column, _)| *column == name) {
        name.insert(0, '_');
    }
    name
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Layout {
    Null,
    Scalar(ScalarLayout),
    Flat(BTreeMap<Slot, SlotLayout>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ScalarLayout {
    physical: PhysicalType,
    nullable: bool,
    // An explicit carrier can refine the SQL node's physical type. Without
    // one, its own physical type still participates in layout alignment.
    align_as: Option<PhysicalType>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SlotLayout {
    nullable: bool,
    // An inhabited shape is known by the plan until a nullable value or
    // incompatible alternative requires a discriminator column.
    present: bool,
}

impl SlotLayout {
    fn optional(self) -> Self {
        Self {
            nullable: true,
            present: false,
        }
    }

    fn merge(self, other: Self) -> Self {
        Self {
            nullable: self.nullable || other.nullable,
            present: self.present && other.present,
        }
    }
}

/// Paths are positional within the statically identified shape. A marker is
/// TRUE when that shape is inhabited and NULL otherwise. A present product
/// with all nullable leaves absent is still distinct from a null product.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Slot {
    path: Vec<usize>,
    kind: Part,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    Marker(Shape),
    Leaf(PhysicalType),
    Discriminator,
}

impl Slot {
    fn marker(shape: Shape) -> Self {
        Self {
            path: Vec::new(),
            kind: Part::Marker(shape),
        }
    }

    fn leaf(physical: PhysicalType) -> Self {
        Self {
            path: Vec::new(),
            kind: Part::Leaf(physical),
        }
    }

    fn discriminator(path: &[usize]) -> Self {
        Self {
            path: path.to_vec(),
            kind: Part::Discriminator,
        }
    }

    fn physical(&self) -> PhysicalType {
        match self.kind {
            Part::Discriminator => PhysicalType::Int,
            Part::Marker(_) => PhysicalType::Bool,
            Part::Leaf(physical) => physical,
        }
    }

    fn column(&self, name: &str) -> String {
        use std::fmt::Write as _;
        let mut column = match name {
            crate::model::FACT_IDENTITY | crate::model::READ_IDENTITY => name.to_owned(),
            _ => format!("__p{}_{name}", name.len()),
        };
        for part in &self.path {
            write!(&mut column, "_{part}").unwrap();
        }
        match self.kind {
            Part::Marker(Shape::Unit) => column.push_str("_unit"),
            Part::Marker(Shape::Product { roles, arity }) => {
                write!(&mut column, "_tuple{arity}").unwrap();
                if let Some(roles) = roles {
                    write!(&mut column, "_r{roles}").unwrap();
                }
            }
            Part::Marker(Shape::Identity(domain)) => {
                write!(&mut column, "_id{domain}").unwrap();
            }
            Part::Leaf(physical) => {
                column.push('_');
                column.push_str(physical.projection());
            }
            Part::Discriminator => column.push_str("_kind"),
        }
        column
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

fn case_parts<T>(
    branches: impl IntoIterator<Item = (Sql, T)>,
    mut fallback: T,
) -> (Vec<(Sql, T)>, T) {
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
    (arms, fallback)
}

fn scalar_case(branches: impl IntoIterator<Item = (Sql, Sql)>, fallback: Sql) -> Sql {
    let (arms, fallback) = case_parts(branches, fallback);
    if arms.iter().all(|(when, then)| then == &fallback && !when.local_failure()) {
        return fallback;
    }
    let fallback = (fallback != Sql::null()).then_some(fallback);
    Sql::native_case(None, arms, fallback)
}

fn common_slots(
    left: BTreeMap<Slot, SlotLayout>,
    right: BTreeMap<Slot, SlotLayout>,
) -> BTreeMap<Slot, SlotLayout> {
    let slots = left
        .keys()
        .chain(right.keys())
        .cloned()
        .collect::<BTreeSet<_>>();
    let mut layout = BTreeMap::new();
    for slot in slots {
        let metadata = |slots: &BTreeMap<Slot, SlotLayout>| {
            slots.get(&slot).copied().or_else(|| {
                let narrower = match slot.kind {
                    Part::Leaf(PhysicalType::Decimal) => PhysicalType::Int,
                    Part::Leaf(PhysicalType::Timestamp) => PhysicalType::Date,
                    _ => return None,
                };
                slots
                    .get(&Slot {
                        path: slot.path.clone(),
                        kind: Part::Leaf(narrower),
                    })
                    .copied()
            })
        };
        let wider = match slot.kind {
            Part::Leaf(PhysicalType::Int) => Some(PhysicalType::Decimal),
            Part::Leaf(PhysicalType::Date) => Some(PhysicalType::Timestamp),
            _ => None,
        };
        if wider.is_some_and(|physical| {
            let wider = Slot {
                path: slot.path.clone(),
                kind: Part::Leaf(physical),
            };
            left.contains_key(&wider) || right.contains_key(&wider)
        }) {
            continue;
        }
        let metadata = match (metadata(&left), metadata(&right)) {
            (Some(left), Some(right)) => left.merge(right),
            (Some(layout), None) | (None, Some(layout)) => layout.optional(),
            (None, None) => unreachable!(),
        };
        layout.insert(slot, metadata);
    }
    layout
}

fn align_leaves(
    mut values: BTreeMap<Slot, Sql>,
    target: &BTreeMap<Slot, SlotLayout>,
) -> Result<BTreeMap<Slot, Sql>> {
    for slot in target.keys() {
        let (from, to) = match slot.kind {
            Part::Leaf(PhysicalType::Decimal) => (PhysicalType::Int, PhysicalType::Decimal),
            Part::Leaf(PhysicalType::Timestamp) => (PhysicalType::Date, PhysicalType::Timestamp),
            _ => continue,
        };
        let narrower = Slot {
            path: slot.path.clone(),
            kind: Part::Leaf(from),
        };
        if target.contains_key(&narrower) {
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
        }
    }
    Ok(values)
}

fn alternatives<'a>(slots: impl Iterator<Item = &'a Slot>) -> BTreeMap<Vec<usize>, Vec<Slot>> {
    let mut paths: BTreeMap<Vec<usize>, Vec<Slot>> = BTreeMap::new();
    for slot in slots.filter(|slot| slot.kind != Part::Discriminator) {
        paths
            .entry(slot.path.clone())
            .or_default()
            .push(slot.clone());
    }
    paths
}

fn alternative_test(discriminator: &Sql, position: usize) -> Sql {
    Sql::binary(
        Operator::Equal,
        discriminator,
        Sql::int((position + 1) as u64),
        false,
    )
}

fn discriminator(values: &BTreeMap<Slot, Sql>, slots: &[Slot]) -> Sql {
    scalar_case(
        slots.iter().enumerate().filter_map(|(position, slot)| {
            let value = values.get(slot)?;
            Some((null_test(value, true), Sql::int((position + 1) as u64)))
        }),
        Sql::null(),
    )
}

impl Layout {
    fn presence_witness(slot: &Slot, slots: &BTreeMap<Slot, SlotLayout>) -> Option<Slot> {
        if matches!(slot.kind, Part::Marker(Shape::Identity(_))) {
            let mut key = slot.path.clone();
            key.push(0);
            let fields = slots
                .keys()
                .filter(|slot| slot.path == key)
                .collect::<Vec<_>>();
            match fields.as_slice() {
                [field] if matches!(field.kind, Part::Leaf(_)) => return Some((*field).clone()),
                [_, _, ..] => return Some(Slot::discriminator(&key)),
                _ => {}
            }
        }
        if slots[slot].present {
            return slots.iter().find_map(|(slot, layout)| {
                (matches!(slot.kind, Part::Leaf(_)) && !layout.nullable).then(|| slot.clone())
            });
        }
        None
    }

    fn materializes(slot: &Slot, slots: &BTreeMap<Slot, SlotLayout>) -> bool {
        !slots[slot].present && Self::presence_witness(slot, slots).is_none()
    }

    fn flat_columns(slots: &BTreeMap<Slot, SlotLayout>) -> Vec<Slot> {
        let mut columns = Vec::new();
        for (path, alternatives) in alternatives(slots.keys()) {
            if alternatives.len() > 1 {
                columns.push(Slot::discriminator(&path));
            }
            columns.extend(
                alternatives
                    .iter()
                    .filter(|slot| match slot.kind {
                        Part::Marker(_) => {
                            alternatives.len() == 1 && Self::materializes(slot, slots)
                        }
                        _ => true,
                    })
                    .cloned(),
            );
        }
        columns
    }

    fn scalar_carrier(&self) -> PhysicalType {
        match self {
            Self::Null => PhysicalType::Text,
            Self::Scalar(layout) => layout.physical,
            Self::Flat(_) => PhysicalType::Variant,
        }
    }

    fn slots(&self) -> BTreeMap<Slot, SlotLayout> {
        match self {
            Self::Null => BTreeMap::new(),
            Self::Scalar(layout) => BTreeMap::from([(
                Slot::leaf(layout.align_as.unwrap_or(layout.physical)),
                SlotLayout {
                    nullable: layout.nullable,
                    present: false,
                },
            )]),
            Self::Flat(slots) => slots.clone(),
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
            (Self::Null, Self::Null) => Ok(Self::Null),
            (Self::Null, Self::Flat(slots)) | (Self::Flat(slots), Self::Null) => Ok(Self::Flat(
                slots
                    .iter()
                    .map(|(slot, layout)| (slot.clone(), layout.optional()))
                    .collect(),
            )),
            (Self::Scalar(left), Self::Scalar(right)) => {
                let a = left.align_as.unwrap_or(left.physical);
                let b = right.align_as.unwrap_or(right.physical);
                let common = a.common(b);
                if common == PhysicalType::Variant && a != b {
                    return Ok(Self::Flat(common_slots(self.slots(), other.slots())));
                }
                Ok(Self::Scalar(ScalarLayout {
                    physical: common,
                    nullable: left.nullable || right.nullable,
                    align_as: Some(common),
                }))
            }
            _ => Ok(Self::Flat(common_slots(self.slots(), other.slots()))),
        }
    }

    fn needs_match_column(&self) -> bool {
        match self {
            Self::Flat(slots) => slots.iter().any(|(slot, layout)| {
                layout.present && Self::presence_witness(slot, slots).is_none()
            }),
            _ => false,
        }
    }

    fn read(&self, relation: &str, column: &str, absent: Option<&str>) -> Value {
        let may_be_absent = absent.is_some();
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
            Self::Flat(slots) => {
                let mut values = BTreeMap::new();
                for (path, alternatives) in alternatives(slots.keys()) {
                    let discriminator = (alternatives.len() > 1).then(|| {
                        let slot = Slot::discriminator(&path);
                        let nullable =
                            may_be_absent || alternatives.iter().all(|slot| slots[slot].nullable);
                        let value = Sql::column(
                            relation,
                            &slot.column(column),
                            PhysicalType::Int,
                            nullable,
                        );
                        values.insert(slot, value.clone());
                        value
                    });
                    for (position, slot) in alternatives.into_iter().enumerate() {
                        let layout = slots[&slot];
                        let value = match (&discriminator, slot.kind) {
                            (Some(discriminator), Part::Marker(_)) => scalar_case(
                                [(alternative_test(discriminator, position), Sql::bool(true))],
                                Sql::null(),
                            ),
                            (_, Part::Marker(_)) if layout.present && !may_be_absent => {
                                Sql::bool(true)
                            }
                            (_, Part::Marker(_)) if !Self::materializes(&slot, slots) => {
                                let witness = match Self::presence_witness(&slot, slots) {
                                    Some(witness) => Sql::column(
                                        relation,
                                        &witness.column(column),
                                        witness.physical(),
                                        true,
                                    ),
                                    None => Sql::column(
                                        relation,
                                        absent.expect("optional join output"),
                                        PhysicalType::Bool,
                                        true,
                                    ),
                                };
                                scalar_case(
                                    [(null_test(&witness, true), Sql::bool(true))],
                                    Sql::null(),
                                )
                            }
                            _ => Sql::column(
                                relation,
                                &slot.column(column),
                                slot.physical(),
                                layout.nullable || may_be_absent,
                            ),
                        };
                        values.insert(slot, value);
                    }
                }
                Value::Flat(values)
            }
        }
    }
}

impl Value {
    fn rewrite_scalars(&mut self, mut rewrite: impl FnMut(&mut Sql)) {
        match self {
            Self::Null => {}
            Self::Scalar(value, _) => rewrite(value),
            Self::Flat(slots) => slots.values_mut().for_each(rewrite),
        }
    }

    fn map_columns(&mut self, map: &impl Fn(&ColumnRef) -> Option<Sql>) {
        self.rewrite_scalars(|value| value.map_columns(map));
    }

    fn layout(&self) -> Layout {
        match self {
            Self::Null => Layout::Null,
            Self::Scalar(value, align_as) => Layout::Scalar(ScalarLayout {
                physical: align_as.unwrap_or_else(|| value.physical()),
                nullable: value.nullable(),
                align_as: *align_as,
            }),
            Self::Flat(slots) => Layout::Flat(
                slots
                    .iter()
                    .filter(|(slot, _)| slot.kind != Part::Discriminator)
                    .map(|(slot, sql)| {
                        let layout = SlotLayout {
                            nullable: sql.nullable(),
                            present: matches!(slot.kind, Part::Marker(_))
                                && sql.constant_bool() == Some(true),
                        };
                        (slot.clone(), layout)
                    })
                    .collect(),
            ),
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
                            Part::Marker(_) | Part::Discriminator => None,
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
            Self::Flat(slots) => {
                if let Some(discriminator) = slots.get(&Slot::discriminator(&[])) {
                    return discriminator.clone();
                }
                let mut roots = slots.iter().filter(|(slot, _)| slot.path.is_empty());
                if let (Some((_, single)), None) = (roots.next(), roots.next()) {
                    return single.clone();
                }
                let present = Sql::predicates(
                    false,
                    false,
                    slots
                        .iter()
                        .filter(|(slot, _)| slot.path.is_empty())
                        .map(|(_, value)| null_test(value, true)),
                );
                scalar_case([(present, Sql::bool(true))], Sql::null())
            }
        }
    }

    fn flat(self) -> BTreeMap<Slot, Sql> {
        match self {
            Self::Flat(slots) => slots,
            Self::Null => BTreeMap::new(),
            Self::Scalar(value, physical) => BTreeMap::from([(
                Slot::leaf(physical.unwrap_or_else(|| value.physical())),
                value,
            )]),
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
            Self::Flat(ref slots) => {
                let Layout::Flat(layout) = self.layout() else {
                    unreachable!()
                };
                let mut terms = Self::flat_columns(slots, &layout, &layout)
                    .into_iter()
                    .map(|(_, value)| value)
                    .filter(|value| !value.is_nonnull_literal())
                    .collect::<Vec<_>>();
                if terms.is_empty() {
                    terms.push(Sql::bool(true));
                }
                terms
            }
        }
    }

    fn flat_columns(
        values: &BTreeMap<Slot, Sql>,
        source: &BTreeMap<Slot, SlotLayout>,
        target: &BTreeMap<Slot, SlotLayout>,
    ) -> Vec<(Slot, Sql)> {
        let source_shapes = alternatives(source.keys());
        let target_shapes = alternatives(target.keys());
        Layout::flat_columns(target)
            .into_iter()
            .map(|slot| {
                let value = if slot.kind == Part::Discriminator {
                    let alternatives = &target_shapes[&slot.path];
                    values
                        .get(&slot)
                        .filter(|_| source_shapes.get(&slot.path) == Some(alternatives))
                        .cloned()
                        .unwrap_or_else(|| discriminator(values, alternatives))
                } else {
                    values
                        .get(&slot)
                        .cloned()
                        .unwrap_or_else(|| null_of(slot.physical()))
                };
                (slot, value)
            })
            .collect()
    }

    fn project(self, layout: &Layout) -> Result<Vec<(Option<Slot>, Sql)>> {
        match layout {
            Layout::Flat(target) => {
                let source = self.layout().slots();
                let values = align_leaves(self.flat(), target)?;
                Ok(Self::flat_columns(&values, &source, target)
                    .into_iter()
                    .map(|(slot, value)| (Some(slot), value))
                    .collect())
            }
            _ => self.align(layout),
        }
    }

    fn align(self, layout: &Layout) -> Result<Vec<(Option<Slot>, Sql)>> {
        match layout {
            Layout::Null => Ok(vec![(None, Sql::null())]),
            Layout::Scalar(layout) => {
                let value = match (self, &layout.align_as) {
                    (Self::Null, Some(physical)) => null_of(*physical),
                    (Self::Scalar(value, from), Some(to)) => {
                        let from = from.unwrap_or_else(|| value.physical());
                        if from == *to {
                            value
                        } else {
                            widen_payload(&value, from, *to)?
                        }
                    }
                    (value, _) => value.scalar()?,
                };
                Ok(vec![(None, value)])
            }
            Layout::Flat(slots) => {
                let mut values = align_leaves(self.flat(), slots)?;
                Ok(slots
                    .keys()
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
        let mut layouts = values.iter().map(Value::layout);
        let mut layout = layouts.next().unwrap_or(Layout::Null);
        for next in layouts {
            layout = layout.common(&next)?;
        }
        // A choice with no value in any alternative is still absent. It
        // must not introduce the default Text carrier of a SQL NULL case.
        if matches!(layout, Layout::Null) {
            return Ok(Self::Null);
        }
        if let Layout::Flat(slots) = &layout {
            let values = values
                .into_iter()
                .map(|value| {
                    let source = value.layout().slots();
                    let mut values = align_leaves(value.flat(), slots)?;
                    let physical = Self::flat_columns(&values, &source, slots);
                    values.extend(
                        physical
                            .into_iter()
                            .filter(|(slot, _)| slot.kind == Part::Discriminator),
                    );
                    Ok(values)
                })
                .collect::<Result<Vec<_>>>()?;
            let discriminators = Layout::flat_columns(slots)
                .into_iter()
                .filter(|slot| slot.kind == Part::Discriminator);
            Ok(Self::Flat(
                slots
                    .keys()
                    .cloned()
                    .chain(discriminators)
                    .map(|slot| {
                        let args = values
                            .iter()
                            .map(|value| value.get(&slot).cloned().unwrap_or_else(Sql::null))
                            .collect();
                        (slot, make(args))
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

pub(super) fn null_test(value: &Sql, negated: bool) -> Sql {
    if value.constant().is_some() || value.is_untyped_null() {
        return Sql::bool((!value.is_untyped_null()) == negated);
    }
    // A selected non-null literal witnesses presence independently of the
    // literal's payload. NULL does not select a CASE arm, so a nullable test
    // becomes COALESCE(p, FALSE), including when the witness is a tuple field.
    if let Expression::Native(
        NativeOp::Case {
            simple: false,
            fallback: false,
        },
        arms,
    ) = value.0.as_ref()
    {
        if let [when, then] = arms.as_slice() {
            if then.is_nonnull_literal() {
                let present = if when.nullable() {
                    coalesce(vec![when.clone(), Sql::bool(false)])
                } else {
                    when.clone()
                };
                return match negated {
                    true => present,
                    false => Sql::unary(Unary::Not, present, true),
                };
            }
        }
    }
    // A CASE of literals has the same presence regardless of their payloads.
    // Retain its ordered conditions, including a NULL-producing first arm
    // (as introduced by choose), and compare only the branch nullness.
    if let Expression::Native(
        NativeOp::Case {
            simple: false,
            fallback,
        },
        parts,
    ) = value.0.as_ref()
    {
        let end = parts.len() - usize::from(*fallback);
        let literal = |part: &Sql| part.is_nonnull_literal() || part.is_literal_null();
        if parts[..end].chunks_exact(2).all(|pair| literal(&pair[1]))
            && (!fallback || literal(parts.last().unwrap()))
        {
            let arms = parts[..end].chunks_exact(2).map(|pair| {
                (
                    pair[0].clone(),
                    Sql::bool(pair[1].is_nonnull_literal() == negated),
                )
            });
            let present = *fallback && parts.last().unwrap().is_nonnull_literal();
            return scalar_case(arms, Sql::bool(present == negated));
        }
    }
    Sql::native(
        NativeOp::IsNull {
            negated,
            wrapped: true,
        },
        [value.clone()],
    )
}

fn decoded_scalar(physical: PhysicalType) -> Result<PhysicalType> {
    if physical == PhysicalType::Variant {
        return Err(invalid("mixed-kind column was not decoded at its read"));
    }
    Ok(physical)
}

fn physical_type(value: Value) -> Result<Sql> {
    Ok(match value {
        Value::Null => Sql::null(),
        Value::Scalar(value, physical) => {
            let physical = physical.unwrap_or_else(|| value.physical());
            let physical = decoded_scalar(physical)?;
            scalar_case(
                [(null_test(&value, true), Sql::text(physical.variant_tag()))],
                Sql::null(),
            )
        }
        Value::Flat(slots) => {
            let discriminator = slots.get(&Slot::discriminator(&[]));
            let arms = slots
                .iter()
                .filter(|(slot, _)| slot.path.is_empty() && slot.kind != Part::Discriminator)
                .enumerate()
                .map(|(position, (slot, value))| {
                    let name = match slot.kind {
                        Part::Marker(Shape::Product { .. } | Shape::Unit) => "ARRAY",
                        Part::Marker(Shape::Identity(_)) => "RECORD",
                        Part::Leaf(kind) => kind.variant_tag(),
                        Part::Discriminator => unreachable!(),
                    };
                    let present = discriminator.map_or_else(
                        || null_test(value, true),
                        |tag| alternative_test(tag, position),
                    );
                    (present, Sql::text(name))
                });
            scalar_case(arms, Sql::null())
        }
    })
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
    let layout = left.layout().common(&right.layout())?;
    let parts = left
        .project(&layout)?
        .into_iter()
        .zip(right.project(&layout)?)
        .map(|((_, left), (_, right))| component_equal(left, right));
    let equal = Sql::predicates(true, true, parts);
    let result = if negate {
        Sql::unary(Unary::Not, equal, false)
    } else {
        equal
    };
    Ok(scalar_case([(present, result)], Sql::null()))
}

fn component_equal(left: Sql, right: Sql) -> Sql {
    match (left.constant_bool(), right.constant_bool()) {
        (Some(a), Some(b)) => Sql::bool(a == b),
        _ if left.is_untyped_null() => null_test(&right, false),
        _ if right.is_untyped_null() => null_test(&left, false),
        _ if !left.nullable() && !right.nullable() => {
            Sql::binary(Operator::Equal, left, right, false)
        }
        _ => Sql::compare(Binary::NullSafe, left, right, false),
    }
}

fn union_scalar_equality(union: &Value, scalar: &Value) -> Result<Option<Sql>> {
    let Value::Flat(slots) = union else {
        return Ok(None);
    };
    let Value::Scalar(probe, probe_type) = scalar else {
        return Ok(None);
    };
    let probe_type = &probe_type.unwrap_or_else(|| probe.physical());
    if *probe_type == PhysicalType::Variant || slots.keys().any(|slot| !slot.path.is_empty()) {
        return Ok(None);
    }
    let mut matches = Vec::new();
    let discriminator = slots.get(&Slot::discriminator(&[]));
    let alternatives = slots
        .iter()
        .filter(|(slot, _)| slot.kind != Part::Discriminator);
    for (position, (slot, value)) in alternatives.enumerate() {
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
            false,
            [
                discriminator.map_or_else(
                    || null_test(&value, true),
                    |tag| alternative_test(tag, position),
                ),
                Sql::binary(Operator::Equal, value, probe, false),
            ],
        ));
    }
    let equal = Sql::predicates(false, true, matches);
    Ok(Some(scalar_case(
        [(
            Sql::predicates(
                false,
                true,
                [null_test(&union.present(), false), null_test(probe, false)],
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
            let Layout::Flat(layout) = Value::Flat(slots.clone()).layout() else {
                unreachable!()
            };
            for (slot, value) in Value::flat_columns(&slots, &layout, &layout) {
                if value.is_nonnull_literal() {
                    continue;
                }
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
    relations: HashMap<&'a str, (&'a Schema, Option<String>)>,
    expressions: RefCell<HashMap<Sql, Value>>,
    reads: HashMap<super::SqlId, u8>,
}

fn record_reads(value: &Sql, reads: &mut HashMap<super::SqlId, u8>) -> Result<()> {
    let count = reads.entry(value.1).or_default();
    *count = (*count + 1).min(2);
    if *count == 1 {
        let inputs = super::share::inputs(value);
        crate::interrupt::planning_charge(1 + inputs.len())?;
        for input in inputs {
            record_reads(input, reads)?;
        }
    }
    Ok(())
}

/// Preserve the left-to-right selection of a COALESCE over one carrier.
/// A choice read elsewhere keeps its identity and its own physical layout.
fn coalesce_operands<'a>(
    value: &'a Sql,
    carrier: PhysicalType,
    reads: &HashMap<super::SqlId, u8>,
    operands: &mut Vec<&'a Sql>,
) {
    if let Expression::Value(ValueOp::Coalesce, parts) = value.0.as_ref() {
        if value.physical() == carrier && reads.get(&value.1) == Some(&1) {
            for part in parts {
                coalesce_operands(part, carrier, reads, operands);
            }
            return;
        }
    }
    operands.push(value);
}

fn expression(value: &Sql, scope: &Scope<'_>) -> Result<Value> {
    crate::interrupt::planning_charge(1)?;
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
                Some((layout, may_be_absent.as_deref()))
            })
            .map_or_else(
                || Value::Scalar(value.clone(), None),
                |(layout, may_be_absent)| {
                    layout.read(&column.relation, &column.name, may_be_absent)
                },
            )),
        Expression::Alias { value, .. } => expression(value, scope),
        Expression::GroupAggregate(value) => {
            let value = expression(value, scope)?.scalar()?;
            Ok(Value::Scalar(value.group_aggregate(), None))
        }
        Expression::Native(op, parts) => {
            let parts = parts
                .iter()
                .map(|arg| expression(arg, scope)?.scalar())
                .collect::<Result<Vec<_>>>()?;
            let value = if let NativeOp::IsNull { negated, .. } = op {
                let normalized = null_test(&parts[0], *negated);
                if matches!(
                    normalized.0.as_ref(),
                    Expression::Native(NativeOp::IsNull { .. }, _)
                ) {
                    // Retain the caller's parentheses when no simplification
                    // applies. Native and logical checks use the same rule.
                    Sql::native(*op, parts)
                } else {
                    normalized
                }
            } else {
                Sql::native(*op, parts)
            };
            Ok(Value::Scalar(value, None))
        }
        Expression::Value(op, args) => operation(*op, args, scope),
        Expression::Found(..) => Err(invalid("lookup was not joined before lowering")),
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
        ValueOp::LookupDemand => Err(invalid("lookup demand was not resolved before lowering")),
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
        ValueOp::Product(shape) => {
            let mut slots = BTreeMap::from([(Slot::marker(shape), Sql::bool(true))]);
            for (index, value) in all()?.into_iter().enumerate() {
                for (mut slot, value) in value.flat() {
                    slot.path.insert(0, index);
                    slots.insert(slot, value);
                }
            }
            Ok(Value::Flat(slots))
        }
        ValueOp::Identity(domain) => {
            let value = get(0)?;
            let witness = value.present();
            let present = if witness.nullable() {
                scalar_case([(null_test(&witness, true), Sql::bool(true))], Sql::null())
            } else {
                Sql::bool(true)
            };
            let mut slots = BTreeMap::from([(Slot::marker(Shape::Identity(domain)), present)]);
            for (mut slot, value) in value.flat() {
                slot.path.insert(0, 0);
                slots.insert(slot, value);
            }
            Ok(Value::Flat(slots))
        }
        ValueOp::ShapeMatches(shape) => {
            let value = get(0)?;
            let marker = Slot::marker(shape);
            let matches = match &value {
                Value::Flat(slots) if slots.contains_key(&marker) => {
                    if let Some(discriminator) = slots.get(&Slot::discriminator(&[])) {
                        let position = slots
                            .keys()
                            .filter(|slot| slot.path.is_empty() && slot.kind != Part::Discriminator)
                            .position(|slot| *slot == marker)
                            .expect("matched shape is one alternative");
                        coalesce(vec![
                            alternative_test(discriminator, position),
                            Sql::bool(false),
                        ])
                    } else {
                        null_test(&slots[&marker], true)
                    }
                }
                _ => Sql::bool(false),
            };
            scalar(matches, PhysicalType::Bool)
        }
        ValueOp::Field { carrier, .. } | ValueOp::IdentityPayload(carrier) => {
            let input = get(0)?;
            let identity = matches!(op, ValueOp::IdentityPayload(_));
            let position = if let ValueOp::Field { position, .. } = op {
                position
            } else {
                0
            };
            let value = match input {
                Value::Null => Ok(Value::Null),
                value @ Value::Scalar(..) if identity => Ok(value),
                Value::Scalar(..) => Err(invalid("product field has no typed layout")),
                Value::Flat(slots) => {
                    if identity
                        && !slots.keys().any(|slot| {
                            slot.path.is_empty()
                                && matches!(slot.kind, Part::Marker(Shape::Identity(_)))
                        })
                    {
                        return Ok(Value::Flat(slots));
                    }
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
                    Ok(Value::Flat(parts))
                }
            }?;
            if carrier == PhysicalType::Variant {
                Ok(value)
            } else {
                value.cast(scalar::product_cast(carrier), None)
            }
        }
        ValueOp::Variant => match get(0)? {
            Value::Scalar(value, None | Some(PhysicalType::Variant)) => {
                scalar(value, PhysicalType::Variant)
            }
            Value::Null => Ok(Value::Null),
            value => Ok(Value::Flat(value.flat())),
        },
        ValueOp::Case => {
            let (fallback, arms) = args
                .split_last()
                .ok_or_else(|| invalid("CASE has no result"))?;
            let mut branches = Vec::new();
            for arm in arms.chunks_exact(2) {
                branches.push((expression(&arm[0], scope)?.scalar()?, &arm[1]));
            }
            // Simplify literal SQL guards before combining layouts. An
            // absent fact's display guard can select NULL unconditionally;
            // its unreachable label contributes no scalar alternative.
            let (branches, fallback) = case_parts(branches, fallback);
            let mut conditions = Vec::new();
            let mut results = Vec::new();
            for (condition, result) in branches {
                conditions.push(condition);
                results.push(expression(result, scope)?);
            }
            results.push(expression(fallback, scope)?);
            Value::merge(results, |mut values| {
                let fallback = values.pop().unwrap();
                scalar_case(conditions.iter().cloned().zip(values), fallback)
            })
        }
        ValueOp::Coalesce => {
            let carrier = args.iter().filter(|value| !value.is_literal_null()).map(Sql::physical)
                .reduce(PhysicalType::common);
            let values = if let Some(carrier) = carrier {
                let mut operands = Vec::new();
                for arg in args {
                    coalesce_operands(arg, carrier, &scope.reads, &mut operands);
                }
                operands.into_iter()
                    .map(|value| expression(value, scope))
                    .collect::<Result<Vec<_>>>()?
            } else {
                all()?
            };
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
                _ if left == right => left,
                // In a value each operand is still a node with its own readers.
                // Flattening here would copy nested operands before placement.
                _ => Sql::native(NativeOp::Predicates { and, wrapped: true }, [left, right]),
            };
            scalar(value, PhysicalType::Bool)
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
            let test =
                match get(0)? {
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
                    Value::Flat(ref slots) => {
                        let matches = slots.iter().filter(|(slot, _)| {
                        slot.path.is_empty() && matches!(slot.kind,
                            Part::Marker(Shape::Unit) if unit
                        ) || slot.path.is_empty() && matches!(slot.kind,
                            Part::Marker(Shape::Product { .. } | Shape::Unit) if !unit
                        )
                    }).map(|(_, value)| null_test(value, true));
                        let test = Sql::predicates(false, true, matches);
                        scalar_case(
                            [(
                                null_test(&Value::Flat(slots.clone()).present(), false),
                                Sql::null(),
                            )],
                            test,
                        )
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
            let tag = get(1)?.scalar()?;
            let mut slots = BTreeMap::new();
            if unit {
                let presence =
                    scalar_case([(is_array_empty(&input), Sql::bool(true))], Sql::null());
                slots.insert(Slot::marker(Shape::Unit), presence);
            }
            for physical in [Bool, Int, Decimal, Double, Text, Date, Timestamp, Time] {
                if mask & (1 << (physical as u8)) == 0 {
                    continue;
                }
                let (condition, cast) =
                    stored_payload(&input, &tag, physical, mask & (1 << (Int as u8)) != 0)?;
                slots.insert(
                    Slot::leaf(physical),
                    scalar_case([(condition, cast)], Sql::null()),
                );
            }
            Ok(Value::Flat(slots))
        }
        ValueOp::JsonScalar => {
            let text = get(1)?.scalar()?;
            let encode = |physical| crate::sql::scalar::json_scalar(&text, physical);
            let encoded = match get(0)? {
                Value::Null => Sql::null(),
                Value::Scalar(value, physical) => {
                    encode(physical.unwrap_or_else(|| value.physical()))
                }
                Value::Flat(slots) => {
                    let quoted = slots
                        .iter()
                        .filter_map(|(slot, value)| match slot.kind {
                            Part::Leaf(
                                PhysicalType::Text
                                | PhysicalType::Date
                                | PhysicalType::Timestamp
                                | PhysicalType::Time,
                            ) if slot.path.is_empty() => Some(null_test(value, true)),
                            _ => None,
                        })
                        .collect::<Vec<_>>();
                    if quoted.is_empty() {
                        text.clone()
                    } else {
                        let condition = Sql::predicates(false, false, quoted);
                        scalar_case([(condition, encode(PhysicalType::Text))], text.clone())
                    }
                }
            };
            scalar(
                if encoded.nullable() {
                    coalesce(vec![encoded, Sql::text("null")])
                } else {
                    encoded
                },
                PhysicalType::Text,
            )
        }
        ValueOp::Display(mask) => {
            let format = |value: &Sql, physical| crate::sql::scalar::display(value, physical, mask);
            let sql = match get(0)? {
                Value::Flat(slots) => {
                    let arms = slots
                        .iter()
                        .filter_map(|(slot, value)| {
                            let Part::Leaf(physical) = slot.kind else {
                                return None;
                            };
                            if !slot.path.is_empty() {
                                return None;
                            }
                            Some((null_test(value, true), format(value, physical)))
                        })
                        .collect::<Vec<_>>();
                    if arms.is_empty() {
                        Sql::null()
                    } else {
                        scalar_case(arms, Sql::null())
                    }
                }
                Value::Scalar(value, physical) => {
                    let physical = physical.unwrap_or_else(|| value.physical());
                    let physical = if mask == 0 {
                        physical
                    } else {
                        decoded_scalar(physical)?
                    };
                    format(&value, physical)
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
                        Ok(value.project(layout)?.into_iter().map(move |(slot, sql)| {
                            let column = slot.map_or(name.clone(), |slot| slot.column(&name));
                            sql.aliased(&column)
                        }))
                    })
                    .collect::<Result<Vec<_>>>()?
                    .into_iter()
                    .flatten()
                    .collect();
                if select.projection.is_empty() {
                    select.projection.push(Sql::int(1).aliased("__row"));
                }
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
            Some((input.alias.as_deref().unwrap_or(name), {
                let schema = schemas.get(name)?;
                (schema, may_be_absent.then(|| match_column(schema)))
            }))
        })
        .collect();
    Scope {
        relations,
        expressions: RefCell::default(),
        reads: HashMap::new(),
    }
}

fn select_values(select: Select, scopes: &Scope<'_>) -> Result<Vec<(String, Value)>> {
    let mut result = Vec::new();
    for (index, part) in select.projection.iter().enumerate() {
        match part.0.as_ref() {
            Expression::AllColumns(name) => {
                let (columns, matched) = scopes
                    .relations
                    .get(name.as_str())
                    .ok_or_else(|| invalid("wildcard has no relation schema"))?;
                result.extend(columns.iter().map(|(column, layout)| {
                    (
                        column.clone(),
                        layout.read(name, column, matched.as_deref()),
                    )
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
    // A raw input column with no independent layout keeps the scalar
    // representation established by the read contract.
    if matches!(probe, Value::Scalar(_, None)) || matches!(target, Value::Scalar(_, None)) {
        return Ok(vec![(false, probe.scalar()?, target.scalar()?)]);
    }
    let reference_payload = |value: &Value, peer: &Value| -> Result<Option<Value>> {
        let Value::Scalar(raw, Some(PhysicalType::Variant)) = value else {
            return Ok(None);
        };
        let Value::Scalar(_, Some(carrier)) = peer else {
            return Ok(None);
        };
        if *carrier == PhysicalType::Variant {
            return Ok(None);
        }
        // The declaration of this nominal key fixes its carrier. Keep the
        // checked conversion guarded at the probe, with no runtime type scan.
        let payload = scalar_case(
            [(null_test(raw, true), scalar::tagged_payload(raw, *carrier))],
            Sql::null(),
        );
        Ok(Some(Value::Scalar(payload, Some(*carrier))))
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
        if let Some(payload) = reference_payload(&probe, &target)? {
            probe = payload;
        } else if let Some(payload) = reference_payload(&target, &probe)? {
            target = payload;
        }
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
    }
    let layout = probe.layout().common(&target.layout())?;
    let presence = (!null_safe && matches!(layout, Layout::Flat(_)))
        .then(|| (probe.present(), target.present()));
    let left = probe.project(&layout)?;
    let right = target.project(&layout)?;
    let mut result = left
        .into_iter()
        .zip(right)
        .filter_map(|((slot, probe), (_, target))| {
            if slot.is_some() && probe.is_nonnull_literal() && probe == target {
                return None;
            }
            let root_discriminator = slot
                .as_ref()
                .is_some_and(|slot| slot.path.is_empty() && slot.kind == Part::Discriminator);
            let optional =
                slot.is_some() && !root_discriminator && probe.nullable() && target.nullable();
            Some((optional, probe, target))
        })
        .collect::<Vec<_>>();
    if let Some((probe, target)) = presence {
        let needs_probe = result.iter().all(|(optional, _, _)| *optional)
            && (probe.nullable() || target.nullable());
        if result.is_empty() || needs_probe {
            let witness = |value: Sql| {
                if value.nullable() {
                    scalar_case([(null_test(&value, true), Sql::bool(true))], Sql::null())
                } else {
                    Sql::bool(true)
                }
            };
            result.push((false, witness(probe), witness(target)));
        }
    }
    Ok(result)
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
        let metadata = scopes.relations.get(alias.as_str());
        let reserved = metadata
            .into_iter()
            .flat_map(|(schema, _)| schema.iter().map(|(name, _)| name.as_str()))
            .collect::<BTreeSet<_>>();
        let mut available = 0;
        for key in keys {
            let probe = expression(&key.probe, scopes)?;
            let value = scopes
                .relations
                .get(alias.as_str())
                .and_then(|(schema, _)| {
                    let (_, layout) = schema.iter().find(|(name, _)| name == &key.column)?;
                    Some(layout.read(&alias, &key.column, None))
                });
            let value = match value {
                Some(value) => value,
                None => expression(&Sql::column_like(&alias, &key.column, &key.probe), scopes)?,
            };
            for (optional, probe, value) in lookup_parts(probe, value, key.null_safe)? {
                let column = if let Some(column) = value.as_column() {
                    column.name.clone()
                } else {
                    projected
                        .entry(value)
                        .or_insert_with(|| loop {
                            available += 1;
                            let name = numbered_name("key", available);
                            if !reserved.contains(name.as_str()) {
                                break name;
                            }
                        })
                        .clone()
                };
                result.push(JoinKey {
                    probe,
                    column,
                    null_safe: key.null_safe || optional,
                });
            }
        }
        let witness = metadata.and_then(|(schema, matched)| {
            let matched = matched.as_ref()?;
            schema
                .iter()
                .any(|(_, layout)| layout.needs_match_column())
                .then_some(matched)
        });
        if !projected.is_empty() || witness.is_some() {
            let mut projection = metadata
                .ok_or_else(|| invalid("aligned lookup target has no schema"))?
                .0
                .iter()
                .flat_map(|(name, layout)| match layout {
                    Layout::Null | Layout::Scalar(_) => {
                        vec![Sql::column(&alias, name, layout.scalar_carrier(), true).aliased(name)]
                    }
                    Layout::Flat(slots) => Layout::flat_columns(slots)
                        .into_iter()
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
            if let Some(witness) = witness {
                projection.push(Sql::bool(true).aliased(witness));
            }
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
            let mut stage_alias = "p".to_owned();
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
            while scope.contains(&stage_alias)
                || following
                    .iter()
                    .any(|join| join.alias() == Some(&stage_alias))
            {
                stage_alias.push('_');
            }
            let mut operands = BTreeMap::new();
            // All keys available at this relation level share one boundary.
            // A key depending on a later join waits for the next level.
            for join in &mut following {
                for key in join.equality_keys() {
                    let mut available = true;
                    key.probe
                        .visit_columns(&mut |column| available &= scope.contains(&column.relation));
                    if available && key.probe.as_column().is_none() {
                        let next = operands.len() + 1;
                        let name = operands
                            .entry(key.probe.clone())
                            .or_insert_with(|| numbered_name("k", next));
                        key.probe = Sql::column_like(&stage_alias, name, &key.probe);
                    }
                }
            }

            // Projection values here are already physical. Carry only the
            // columns needed by the remaining joins and output expressions.
            let preceding = std::mem::replace(&mut select.joins, following);
            let mut conditions = Vec::new();
            if operands.keys().any(Sql::contains_window) {
                conditions =
                    select.take_input_conditions(&|column| scope.contains(&column.relation));
            }
            let reuse_probe = |value: &mut Sql| {
                *value = value.rewrite(&mut |node| {
                    operands
                        .get(node)
                        .map(|name| Sql::column_like(&stage_alias, name, node))
                });
            };
            for (_, value) in values.iter_mut() {
                value.rewrite_scalars(reuse_probe);
            }
            select.expressions_mut(reuse_probe);
            conditions
                .extend(select.take_input_conditions(&|column| scope.contains(&column.relation)));
            let mut carried = BTreeMap::<ColumnRef, String>::new();
            let mut carry = |column: &ColumnRef| {
                if scope.contains(&column.relation) {
                    let next = carried.len() + 1;
                    carried
                        .entry(column.clone())
                        .or_insert_with(|| numbered_name("c", next));
                }
            };
            for (_, value) in values.iter_mut() {
                value.rewrite_scalars(|value| value.visit_columns(&mut carry));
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
            if !conditions.is_empty() {
                stage.clauses.push(Clause::Where(conditions));
            }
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
            let mut scopes = scope(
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
            let mut output = select.clone();
            let mut expressions = Vec::new();
            output.expressions_mut(|value| expressions.push(value.clone()));
            for value in &expressions {
                record_reads(value, &mut scopes.reads)?;
            }
            let mut values = select_values(select.clone(), &scopes)?;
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
                    Clause::Where(values) => (values, false),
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
                match clause {
                    Clause::Where(terms) => {
                        *terms = Sql::predicate_terms(true, std::mem::take(terms));
                    }
                    Clause::Group(terms) => {
                        let mut seen = BTreeSet::new();
                        terms.retain(|term| seen.insert(term.clone()));
                    }
                    _ => {}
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
            for slot in slots.keys() {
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
