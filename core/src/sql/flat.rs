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
    cell::{OnceCell, RefCell},
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
};

type Schema = Vec<(String, Layout)>;
pub(super) type Roles = HashMap<usize, Vec<Arc<str>>>;

/// The physical vocabulary of a logical type. No SQL value participates in
/// choosing which role and leaf identify an alternative.
pub(in crate::sql) enum TypeLayout {
    Absent,
    Scalar { carrier: PhysicalType, literal: Option<Arc<Literal>> },
    Product { shape: Shape, fields: Vec<Arc<TypeLayout>> },
    Optional(Arc<TypeLayout>),
    Union(Vec<Arc<TypeLayout>>),
}

impl TypeLayout {
    fn slots(&self, roles: &Roles) -> BTreeMap<Slot, SlotLayout> {
        let mut slots = BTreeMap::new();
        self.collect_slots(roles, &mut Vec::new(), false, &mut slots);
        slots
    }

    fn collect_slots(
        &self,
        roles: &Roles,
        path: &mut Vec<Step>,
        optional: bool,
        slots: &mut BTreeMap<Slot, SlotLayout>,
    ) {
        let visible = |present, literal| SlotLayout {
            nullable: optional, present: present && !optional, literal, proof: SlotProof::default(),
        };
        match self {
            Self::Absent => {}
            Self::Scalar { carrier, literal } => {
                let slot = Slot { path: path.clone(), kind: Part::Leaf(*carrier) };
                slots.insert(slot, visible(false, literal.clone()));
            }
            Self::Product { shape, fields } => {
                let slot = Slot { path: path.clone(), kind: Part::Marker(*shape) };
                slots.insert(slot, visible(true, None));
                for (index, field) in fields.iter().enumerate() {
                    path.push(role_step(roles, *shape, index));
                    field.collect_slots(roles, path, optional, slots);
                    path.pop();
                }
            }
            Self::Optional(inner) => inner.collect_slots(roles, path, true, slots),
            Self::Union(parts) => {
                let inputs = parts.iter().map(|part| part.slots(roles)).collect::<Vec<_>>();
                let mut joined = inputs.iter().cloned().reduce(common_slots).unwrap_or_default();
                typed_slot_proofs(&mut joined, &inputs);
                let prefix = |slot: &Slot| Some(Slot {
                    path: path.iter().cloned().chain(slot.path.iter().cloned()).collect(),
                    kind: slot.kind,
                });
                slots.extend(joined.into_iter().map(|(slot, mut metadata)| {
                    if optional {
                        metadata = metadata.optional();
                    }
                    metadata.proof = metadata.proof.remap(&prefix);
                    (prefix(&slot).unwrap(), metadata)
                }));
            }
        }
    }

    fn annotate(slots: &BTreeMap<Slot, SlotLayout>, value: Value) -> Value {
        let Value::Flat(mut flat) = value else { return value; };
        for (slot, layout) in slots {
            let Some(expression) = flat.get(slot) else { continue; };
            if let Some(literal) = &layout.literal {
                if flat.literals.get(slot).or_else(|| expression.known_literal()).is_none() {
                    flat.literals.insert(slot.clone(), literal.clone());
                }
            }
            if layout.proof == SlotProof::default() { continue; }
            if layout.proof.witnesses().any(|witness| !flat.contains_key(witness)) { continue; }
            flat.proofs.insert(slot.clone(), layout.proof.clone());
        }
        Value::Flat(flat)
    }
}

/// Materialize the annotations only for layouts that the lowered SQL reads.
struct LayoutAnnotations<'a> {
    types: &'a [Arc<TypeLayout>],
    slots: Vec<OnceCell<BTreeMap<Slot, SlotLayout>>>,
}

impl LayoutAnnotations<'_> {
    fn get(&self, index: usize, roles: &Roles) -> Option<&BTreeMap<Slot, SlotLayout>> {
        let dtype = self.types.get(index)?;
        Some(self.slots[index].get_or_init(|| {
            let mut slots = dtype.slots(roles);
            slots.retain(|_, layout| layout.literal.is_some() || layout.proof != SlotProof::default());
            slots
        }))
    }
}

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

#[derive(Clone, Debug, PartialEq, Eq)]
struct ScalarLayout {
    physical: PhysicalType,
    nullable: bool,
    // An explicit carrier can refine the SQL node's physical type. Without
    // one, its own physical type still participates in layout alignment.
    align_as: Option<PhysicalType>,
    literal: Option<Arc<Literal>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SlotLayout {
    nullable: bool,
    // An inhabited shape is known by the plan until a nullable value or
    // incompatible alternative requires a discriminator column.
    present: bool,
    literal: Option<Arc<Literal>>,
    // The value's type establishes these facts about its leaves.
    proof: SlotProof,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct SlotProof {
    witness: Option<Slot>,
    labels: Option<LabelLayout>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum LabelLayout {
    Witnesses(Arc<[(Slot, Arc<Literal>)]>),
    Codes(Arc<[Arc<Literal>]>),
}

impl SlotProof {
    fn witnesses(&self) -> impl Iterator<Item = &Slot> {
        let labels = match &self.labels {
            Some(LabelLayout::Witnesses(labels)) => labels.as_ref(),
            _ => &[],
        };
        self.witness.iter().chain(labels.iter().map(|(slot, _)| slot))
    }

    fn without_overlapping_input(self, other: &BTreeMap<Slot, SlotLayout>) -> Self {
        if self.witnesses().any(|slot| other.keys().any(|peer| slot.compatible(peer))) {
            Self::default()
        } else {
            self
        }
    }

    fn remap(&self, slot: &impl Fn(&Slot) -> Option<Slot>) -> Self {
        let labels = match &self.labels {
            Some(LabelLayout::Witnesses(labels)) => labels.iter()
                .map(|(witness, literal)| Some((slot(witness)?, literal.clone())))
                .collect::<Option<Vec<_>>>()
                .map(|labels| LabelLayout::Witnesses(labels.into())),
            labels => labels.clone(),
        };
        Self { witness: self.witness.as_ref().and_then(slot), labels }
    }
}

impl SlotLayout {
    fn materializes_leaf(&self, slot: &Slot) -> bool {
        self.proof.labels.is_none() && self.fixed_component(slot).is_none()
    }

    fn fixed_component(&self, slot: &Slot) -> Option<&Literal> {
        if slot.path.is_empty() || self.nullable || !matches!(slot.kind, Part::Leaf(_)) {
            return None;
        }
        self.literal.as_deref()
    }

    fn optional(&self) -> Self {
        Self {
            nullable: true,
            present: false,
            literal: self.literal.clone(),
            proof: self.proof.clone(),
        }
    }

    fn merge(self, other: Self) -> Self {
        Self {
            nullable: self.nullable || other.nullable,
            present: self.present && other.present,
            literal: (self.literal == other.literal).then_some(self.literal).flatten(),
            proof: if self.proof == other.proof { self.proof } else { SlotProof::default() },
        }
    }
}

/// A slot is identified by its path and the kind of its leaf. Named roles
/// keep the same path even when alternatives put them in other positions.
/// A present product with null components is distinct from a null product.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Slot {
    path: Vec<Step>,
    kind: Part,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Step {
    Position(usize),
    Role(Arc<str>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    Marker(Shape),
    Leaf(PhysicalType),
    Discriminator,
    LabelCode,
}

impl Slot {
    fn compatible(&self, other: &Self) -> bool {
        self.path == other.path && match (self.kind, other.kind) {
            (Part::Leaf(a), Part::Leaf(b)) => a == b || a.common(b) != PhysicalType::Variant,
            _ => self.kind == other.kind,
        }
    }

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

    fn discriminator(path: &[Step]) -> Self {
        Self {
            path: path.to_vec(),
            kind: Part::Discriminator,
        }
    }

    fn label_code(path: &[Step]) -> Self {
        Self { path: path.to_vec(), kind: Part::LabelCode }
    }

    fn is_code(&self) -> bool {
        matches!(self.kind, Part::Discriminator | Part::LabelCode)
    }

    fn physical(&self) -> PhysicalType {
        match self.kind {
            Part::Discriminator | Part::LabelCode => PhysicalType::Int,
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
            match part {
                Step::Position(position) => write!(&mut column, "_{position}").unwrap(),
                Step::Role(role) => write!(&mut column, "_r{}_{role}", role.len()).unwrap(),
            }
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
            Part::Discriminator | Part::LabelCode => column.push_str("_kind"),
        }
        column
    }
}

#[derive(Clone)]
enum Value {
    Null,
    Scalar(Sql, Option<PhysicalType>),
    Flat(FlatValue),
}

#[derive(Clone, Default)]
struct FlatValue {
    expressions: BTreeMap<Slot, Sql>,
    proofs: BTreeMap<Slot, SlotProof>,
    literals: BTreeMap<Slot, Arc<Literal>>,
}

impl FlatValue {
    fn new(expressions: BTreeMap<Slot, Sql>) -> Self {
        Self { expressions, proofs: BTreeMap::new(), literals: BTreeMap::new() }
    }

    fn with_layout(expressions: BTreeMap<Slot, Sql>, layout: &BTreeMap<Slot, SlotLayout>) -> Self {
        let proofs = layout.iter().filter(|(_, layout)| layout.proof != SlotProof::default())
            .map(|(slot, layout)| (slot.clone(), layout.proof.clone())).collect();
        let literals = layout.iter().filter_map(|(slot, layout)| {
            Some((slot.clone(), layout.literal.clone()?))
        }).collect();
        Self { expressions, proofs, literals }
    }

    fn remap(&self, map: impl Fn(&Slot) -> Option<Slot>) -> Self {
        let expressions = self.expressions.iter().filter_map(|(slot, expression)| {
            Some((map(slot)?, expression.clone()))
        }).collect();
        let proofs = self.proofs.iter().filter_map(|(slot, proof)| {
            Some((map(slot)?, proof.remap(&map)))
        }).collect();
        let literals = self.literals.iter().filter_map(|(slot, literal)| {
            Some((map(slot)?, literal.clone()))
        }).collect();
        Self { expressions, proofs, literals }
    }

    fn insert_under(&mut self, step: &Step, field: Self) {
        let field = field.remap(|slot| {
            let mut slot = slot.clone();
            slot.path.insert(0, step.clone());
            Some(slot)
        });
        self.expressions.extend(field.expressions);
        self.proofs.extend(field.proofs);
        self.literals.extend(field.literals);
    }
}

impl std::ops::Deref for FlatValue {
    type Target = BTreeMap<Slot, Sql>;
    fn deref(&self) -> &Self::Target { &self.expressions }
}

impl IntoIterator for FlatValue {
    type Item = (Slot, Sql);
    type IntoIter = std::collections::btree_map::IntoIter<Slot, Sql>;
    fn into_iter(self) -> Self::IntoIter { self.expressions.into_iter() }
}

impl<'a> IntoIterator for &'a FlatValue {
    type Item = (&'a Slot, &'a Sql);
    type IntoIter = std::collections::btree_map::Iter<'a, Slot, Sql>;
    fn into_iter(self) -> Self::IntoIter { self.expressions.iter() }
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
            slots.get(&slot).cloned().or_else(|| {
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
                    .map(|layout| SlotLayout {
                        literal: None,
                        proof: SlotProof::default(),
                        ..layout.clone()
                    })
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
            (Some(layout), None) => SlotLayout {
                proof: layout.proof.clone().without_overlapping_input(&right),
                ..layout.optional()
            },
            (None, Some(layout)) => SlotLayout {
                proof: layout.proof.clone().without_overlapping_input(&left),
                ..layout.optional()
            },
            (None, None) => unreachable!(),
        };
        layout.insert(slot, metadata);
    }
    let removed = layout.iter().filter_map(|(slot, visible)| {
        let ambiguous_code = matches!(visible.proof.labels, Some(LabelLayout::Codes(_)))
            && layout.keys().any(|peer| peer != slot && peer.path == slot.path);
        let missing_witness = visible.proof.witnesses().any(|witness| {
            layout.get(witness).is_none_or(|hidden| !hidden.materializes_leaf(witness))
        });
        (ambiguous_code || missing_witness).then(|| slot.clone())
    }).collect::<Vec<_>>();
    for slot in removed {
        layout.get_mut(&slot).expect("known layout slot").proof = SlotProof::default();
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

fn alternatives<'a>(slots: impl Iterator<Item = &'a Slot>) -> BTreeMap<Vec<Step>, Vec<Slot>> {
    let mut paths: BTreeMap<Vec<Step>, Vec<Slot>> = BTreeMap::new();
    for slot in slots.filter(|slot| !slot.is_code()) {
        paths
            .entry(slot.path.clone())
            .or_default()
            .push(slot.clone());
    }
    paths
}

fn needs_kind(alternatives: &[Slot], layouts: &BTreeMap<Slot, SlotLayout>) -> bool {
    let markers = alternatives.iter().filter(|slot| matches!(slot.kind, Part::Marker(_)));
    markers.clone().nth(1).is_some() && markers.into_iter().any(|slot| {
        layouts[slot].proof.witness.is_none()
    })
}

/// A typed leaf that only one alternative can inhabit can identify that
/// alternative. Reconstruct the literal and the presence of the kind from
/// that leaf at each read, including optional reads through a lookup.
fn typed_slot_proofs(slots: &mut BTreeMap<Slot, SlotLayout>, inputs: &[BTreeMap<Slot, SlotLayout>]) {
    if inputs.len() < 2 { return; }
    let choose = |index: usize, slot: &Slot, other: &dyn Fn(usize) -> bool| {
        inputs[index].iter().find_map(|(candidate, layout)| {
            (candidate != slot
                && candidate.path.starts_with(&slot.path[..slot.path.len().saturating_sub(1)])
                && matches!(candidate.kind, Part::Leaf(_))
                && !layout.nullable && layout.literal.is_none()
                && slots.get(candidate).is_some_and(|layout| layout.materializes_leaf(candidate))
                && inputs.iter().enumerate().all(|(i, alternatives)| {
                    i == index || !other(i) || alternatives.keys().all(|peer| !candidate.compatible(peer))
                }))
                .then(|| candidate.clone())
        })
    };
    let choices = slots.iter().filter_map(|(slot, layout)| match slot.kind {
        Part::Leaf(_) if !slot.path.is_empty() && layout.literal.is_none() => {
            let arms = inputs.iter().enumerate().filter(|(_, input)| input.contains_key(slot))
                .map(|(i, input)| {
                    let part = &input[slot];
                    let literal = part.literal.as_ref().filter(|_| !part.nullable)?;
                    let other = |j: usize| inputs[j].get(slot)
                        .is_none_or(|layout| layout.literal.as_ref() != Some(literal));
                    let witness = choose(i, slot, &other).or_else(|| {
                        input.iter().find_map(|(candidate, layout)| {
                            (matches!(candidate.kind, Part::Marker(_))
                                && layout.present
                                && slot.path.starts_with(&candidate.path)
                                && inputs.iter().enumerate().all(|(j, input)| {
                                    j == i || !other(j) || !input.contains_key(candidate)
                                }))
                            .then(|| candidate.clone())
                        })
                    });
                    Some((witness, literal.clone()))
                }).collect::<Option<Vec<_>>>()?;
            let distinct = arms.iter().map(|(_, literal)| literal.clone()).collect::<BTreeSet<_>>();
            if distinct.len() < 2 { return None; }
            let witnesses = arms.into_iter().map(|(slot, literal)| Some((slot?, literal)))
                .collect::<Option<Vec<_>>>();
            let labels = if let Some(witnesses) = witnesses {
                LabelLayout::Witnesses(witnesses.into())
            } else {
                // Every alternative carries one literal at this path, and
                // the other columns cannot identify it. Use the kind number.
                if slots.keys().any(|peer| peer.path == slot.path && peer != slot) {
                    return None;
                }
                LabelLayout::Codes(distinct.into_iter().collect())
            };
            Some((slot.clone(), SlotProof { witness: None, labels: Some(labels) }))
        }
        Part::Marker(_) => {
            let mut owners = inputs.iter().enumerate().filter(|(_, input)| input.contains_key(slot));
            let (index, input) = owners.next()?;
            if owners.next().is_some() || !input[slot].present { return None; }
            let witness = choose(index, slot, &|_| true)?;
            if !witness.path.starts_with(&slot.path) { return None; }
            Some((slot.clone(), SlotProof { witness: Some(witness), labels: None }))
        }
        _ => None,
    }).collect::<Vec<_>>();
    for (slot, proof) in choices {
        slots.get_mut(&slot).expect("known layout slot").proof = proof;
    }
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
        if let Some(witness) = &slots[slot].proof.witness {
            return Some(witness.clone());
        }
        let sole_marker = || slots.keys().filter(|peer| {
            peer.path == slot.path && matches!(peer.kind, Part::Marker(_))
        }).nth(1).is_none();
        if matches!(slot.kind, Part::Marker(Shape::Identity(_))) && sole_marker() {
            let mut key = slot.path.clone();
            key.push(Step::Position(0));
            let fields = slots
                .iter()
                .filter(|(slot, layout)| slot.path == key && layout.materializes_leaf(slot))
                .map(|(slot, _)| slot)
                .cloned()
                .collect::<Vec<_>>();
            match fields.as_slice() {
                [field] if matches!(field.kind, Part::Leaf(_)) => return Some(field.clone()),
                _ if needs_kind(&fields, slots) => return Some(Slot::discriminator(&key)),
                _ => {}
            }
        }
        if slots[slot].present {
            return slots.iter().find_map(|(slot, layout)| {
                (matches!(slot.kind, Part::Leaf(_))
                    && !layout.nullable
                    && layout.materializes_leaf(slot)).then(|| slot.clone())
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
            let label_code = alternatives.iter().any(|slot| {
                matches!(slots[slot].proof.labels, Some(LabelLayout::Codes(_)))
            });
            let discriminated = needs_kind(&alternatives, slots);
            if label_code {
                columns.push(Slot::label_code(&path));
            }
            if discriminated {
                columns.push(Slot::discriminator(&path));
            }
            columns.extend(
                alternatives
                    .iter()
                    .filter(|slot| match slot.kind {
                        Part::Marker(_) => {
                            !discriminated && Self::materializes(slot, slots)
                        }
                        _ => slots[*slot].materializes_leaf(slot),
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
                    literal: layout.literal.clone(),
                    proof: SlotProof::default(),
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
                    ..layout.clone()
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
                    literal: (left.literal == right.literal && a == b).then(|| left.literal.clone()).flatten(),
                }))
            }
            _ => Ok(Self::Flat(common_slots(self.slots(), other.slots()))),
        }
    }

    fn needs_match_column(&self) -> bool {
        match self {
            Self::Flat(slots) => slots.iter().any(|(slot, layout)| {
                layout.fixed_component(slot).is_some()
                    || (layout.present && Self::presence_witness(slot, slots).is_none())
            }),
            _ => false,
        }
    }

    fn read(&self, relation: &str, column: &str, absent: Option<&str>) -> Value {
        let may_be_absent = absent.is_some();
        match self {
            Self::Null => Value::Null,
            Self::Scalar(layout) => Value::Scalar(
                Sql::column_in_range(
                    relation,
                    column,
                    layout.physical,
                    layout.nullable || may_be_absent,
                    layout.literal.clone(),
                ),
                layout.align_as,
            ),
            Self::Flat(slots) => {
                let mut values = BTreeMap::new();
                for (path, alternatives) in alternatives(slots.keys()) {
                    if let Some(leaf) = alternatives.iter().find(|slot| {
                        matches!(slots[*slot].proof.labels, Some(LabelLayout::Codes(_)))
                    }) {
                        let slot = Slot::label_code(&path);
                        let code = Sql::column(
                            relation,
                            &slot.column(column),
                            PhysicalType::Int,
                            may_be_absent || slots[leaf].nullable,
                        );
                        values.insert(slot, code);
                    }
                    let discriminator = needs_kind(&alternatives, slots).then(|| {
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
                        let layout = &slots[&slot];
                        if layout.proof.labels.is_some() { continue; }
                        let value = if let Some(literal) = layout.fixed_component(&slot) {
                            let literal = Sql::literal(literal.clone());
                            match absent {
                                Some(matched) => {
                                    let matched = Sql::column(relation, matched, PhysicalType::Bool, true);
                                    scalar_case([(null_test(&matched, true), literal)], Sql::null())
                                }
                                None => literal,
                            }
                        } else { match (&discriminator, slot.kind) {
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
                            _ => Sql::column_in_range(
                                relation,
                                &slot.column(column),
                                slot.physical(),
                                layout.nullable || may_be_absent,
                                layout.literal.clone(),
                            ),
                        }};
                        values.insert(slot, value);
                    }
                }
                for (slot, layout) in slots {
                    if let Some(labels) = &layout.proof.labels {
                        let sql = match labels {
                            LabelLayout::Witnesses(labels) => scalar_case(
                                labels.iter().map(|(witness, literal)| {
                                    (null_test(&values[witness], true), Sql::literal(literal.as_ref().clone()))
                                }),
                                Sql::null(),
                            ),
                            LabelLayout::Codes(labels) => {
                                let tag = &values[&Slot::label_code(&slot.path)];
                                scalar_case(labels.iter().enumerate().map(|(position, literal)| {
                                    (alternative_test(tag, position), Sql::literal(literal.as_ref().clone()))
                                }), Sql::null())
                            }
                        };
                        values.insert(slot.clone(), sql);
                    }
                }
                Value::Flat(FlatValue::with_layout(values, slots))
            }
        }
    }
}

impl Value {
    fn rewrite_scalars(&mut self, mut rewrite: impl FnMut(&mut Sql)) {
        match self {
            Self::Null => {}
            Self::Scalar(value, _) => rewrite(value),
            Self::Flat(slots) => slots.expressions.values_mut().for_each(rewrite),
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
                literal: value.known_literal().cloned(),
            }),
            Self::Flat(slots) => Layout::Flat(
                slots
                    .iter()
                    .filter(|(slot, _)| !slot.is_code())
                    .map(|(slot, sql)| {
                        let layout = SlotLayout {
                            nullable: sql.nullable(),
                            present: matches!(slot.kind, Part::Marker(_))
                                && sql.constant_bool() == Some(true),
                            literal: slots.literals.get(slot).or_else(|| sql.known_literal()).cloned(),
                            proof: slots.proofs.get(slot).cloned().unwrap_or_default(),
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
                            Part::Marker(_) | Part::Discriminator | Part::LabelCode => None,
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
                let mut roots = slots.iter().filter(|(slot, _)| slot.path.is_empty() && !slot.is_code());
                if let (Some((_, single)), None) = (roots.next(), roots.next()) {
                    return single.clone();
                }
                let present = Sql::predicates(
                    false,
                    true,
                    slots
                        .iter()
                        .filter(|(slot, _)| slot.path.is_empty() && !slot.is_code())
                        .map(|(_, value)| null_test(value, true)),
                );
                scalar_case([(present, Sql::bool(true))], Sql::null())
            }
        }
    }

    fn flat(self) -> BTreeMap<Slot, Sql> {
        self.into_flat().expressions
    }

    fn into_flat(self) -> FlatValue {
        match self {
            Self::Flat(slots) => slots,
            Self::Null => FlatValue::default(),
            Self::Scalar(value, physical) => FlatValue::new(BTreeMap::from([(
                Slot::leaf(physical.unwrap_or_else(|| value.physical())),
                value,
            )])),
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
                let value = if slot.is_code() {
                    let alternatives = &target_shapes[&slot.path];
                    let label = alternatives.iter().find_map(|leaf| {
                        let Some(LabelLayout::Codes(labels)) = &target[leaf].proof.labels else {
                            return None;
                        };
                        Some((leaf, labels))
                    });
                    if let Some((leaf, labels)) = label {
                        if let Some(value) = values.get(leaf) {
                            scalar_case(labels.iter().enumerate().map(|(position, literal)| {
                                let test = Sql::binary(
                                    Operator::Equal, value.clone(), Sql::literal(literal.as_ref().clone()), false,
                                );
                                (test, Sql::int(position as u64 + 1))
                            }), Sql::null())
                        } else {
                            Sql::null()
                        }
                    } else {
                        values
                            .get(&slot)
                            .filter(|_| source_shapes.get(&slot.path) == Some(alternatives))
                            .cloned()
                            .unwrap_or_else(|| discriminator(values, alternatives))
                    }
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
        if let Layout::Flat(slots) = &mut layout {
            let values = values
                .into_iter()
                .map(|value| {
                    let source = value.layout().slots();
                    let mut values = align_leaves(value.flat(), slots)?;
                    let physical = Self::flat_columns(&values, &source, slots);
                    values.extend(
                        physical
                            .into_iter()
                            .filter(|(slot, _)| slot.is_code()),
                    );
                    Ok(values)
                })
                .collect::<Result<Vec<_>>>()?;
            let discriminators = Layout::flat_columns(slots)
                .into_iter()
                .filter(Slot::is_code);
            let expressions = slots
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
                    .collect();
            Ok(Self::Flat(FlatValue::with_layout(expressions, slots)))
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
                .filter(|(slot, _)| slot.path.is_empty() && !slot.is_code())
                .enumerate()
                .map(|(position, (slot, value))| {
                    let name = match slot.kind {
                        Part::Marker(Shape::Product { .. } | Shape::Unit) => "ARRAY",
                        Part::Marker(Shape::Identity(_)) => "RECORD",
                        Part::Leaf(kind) => kind.variant_tag(),
                        Part::Discriminator | Part::LabelCode => unreachable!(),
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
        .filter(|(slot, _)| !slot.is_code());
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
    roles: &'a Roles,
    layouts: &'a LayoutAnnotations<'a>,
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

fn role_step(roles: &Roles, shape: Shape, position: usize) -> Step {
    if let Shape::Product { roles: Some(name), arity } = shape {
        if let Some(fields) = roles.get(&name).filter(|fields| fields.len() == arity) {
            if let Some(role) = fields.get(position) {
                return Step::Role(role.clone());
            }
        }
    }
    Step::Position(position)
}

fn project_field(slots: &FlatValue, step: &Step) -> Value {
    let field = slots.remap(|slot| {
        (slot.path.first() == Some(step)).then(|| {
            let mut slot = slot.clone();
            slot.path.remove(0);
            slot
        })
    });
    if field.is_empty() { Value::Null } else { Value::Flat(field) }
}

fn product_field(slots: &FlatValue, roles: &Roles, position: usize) -> Result<Value> {
    let mut paths = BTreeMap::<Step, Vec<Sql>>::new();
    for (marker, present) in slots {
        if !marker.path.is_empty() { continue; }
        if let Part::Marker(shape @ Shape::Product { arity, .. }) = marker.kind {
            if position < arity {
                paths.entry(role_step(roles, shape, position)).or_default().push(present.clone());
            }
        }
    }
    if paths.len() <= 1 {
        let step = paths.into_keys().next().unwrap_or(Step::Position(position));
        return Ok(project_field(slots, &step));
    }
    let (conditions, mut fields): (Vec<_>, Vec<_>) = paths.into_iter().map(|(step, markers)| {
        let condition = Sql::predicates(false, true, markers.iter().map(|marker| null_test(marker, true)));
        (condition, project_field(slots, &step))
    }).unzip();
    fields.push(Value::Null);
    Value::merge(fields, |mut values| {
        let fallback = values.pop().unwrap();
        scalar_case(conditions.iter().cloned().zip(values), fallback)
    })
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
        ValueOp::TypedLayout(index) => Ok(TypeLayout::annotate(
            scope.layouts.get(index, scope.roles).ok_or_else(|| invalid("missing logical slot layout"))?,
            get(0)?,
        )),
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
                FlatValue::new(slots
                    .into_iter()
                    .map(|(slot, value)| (slot, Sql::value(op, [value])))
                    .collect()),
            ),
            Value::Null => Value::Null,
        }),
        ValueOp::Product(shape) => {
            let mut slots = FlatValue::new(BTreeMap::from([(Slot::marker(shape), Sql::bool(true))]));
            for (index, value) in all()?.into_iter().enumerate() {
                slots.insert_under(&role_step(scope.roles, shape, index), value.into_flat());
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
            let mut slots = FlatValue::new(BTreeMap::from([(Slot::marker(Shape::Identity(domain)), present)]));
            slots.insert_under(&Step::Position(0), value.into_flat());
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
                            .filter(|slot| slot.path.is_empty() && !slot.is_code())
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
                    if identity {
                        Ok(project_field(&slots, &Step::Position(position)))
                    } else {
                        product_field(&slots, scope.roles, position)
                    }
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
            value => Ok(Value::Flat(value.into_flat())),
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
            Ok(Value::Flat(FlatValue::new(slots)))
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
        ValueOp::Display { mask, promote_date } => {
            let format = |value: &Sql, physical| -> Result<Sql> {
                if promote_date && physical == PhysicalType::Date {
                    let timestamp = widen_payload(value, PhysicalType::Date, PhysicalType::Timestamp)?;
                    return Ok(scalar::display(&timestamp, PhysicalType::Timestamp, mask));
                }
                Ok(scalar::display(value, physical, mask))
            };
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
                            Some(format(value, physical).map(|formatted| (null_test(value, true), formatted)))
                        })
                        .collect::<Result<Vec<_>>>()?;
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
                    format(&value, physical)?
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
                        FlatValue::new(slots
                            .into_iter()
                            .map(|(slot, value)| (slot, lag(value, None)))
                            .collect()),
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
    roles: &'a Roles,
    layouts: &'a LayoutAnnotations<'a>,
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
        roles,
        layouts,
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
        .map(|((slot, probe), (_, target))| {
            let root_discriminator = slot
                .as_ref()
                .is_some_and(|slot| slot.path.is_empty() && slot.is_code());
            let optional =
                slot.is_some() && !root_discriminator && probe.nullable() && target.nullable();
            (optional, probe, target)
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
    next: usize,
}

impl LookupStages {
    fn take_name(&mut self, role: &str) -> String {
        self.next += 1;
        format!("__typeql_{role}_{}", self.next)
    }

    fn stage(&mut self, role: &str, select: Select) -> RelationRef {
        // These projections belong to the already identified input or
        // lookup rows. The flattened query is not their identity.
        let name = self.take_name(role);
        self.ctes.push((name.clone(), select.query()));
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
                let null_safe = key.null_safe || optional;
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
                    null_safe,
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
    roles: &Roles,
    layouts: &LayoutAnnotations<'_>,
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
                roles,
                layouts,
            );
            let mut output = select.clone();
            let mut expressions = Vec::new();
            output.expressions_mut(|value| expressions.push(value.clone()));
            for value in &expressions {
                record_reads(value, &mut scopes.reads)?;
            }
            output.joins.clear();
            for join in &select.joins {
                let join = match join {
                    JoinClause::Cross(_) => join.clone(),
                    JoinClause::Equal { target, keys, inner } => {
                        stages.keys(keys.clone(), target.clone(), *inner, &scopes)?
                    }
                    JoinClause::Temporal { .. } => return Err(invalid("temporal lookup was not aligned")),
                };
                output.joins.push(join);
            }
            let mut values = select_values(select.clone(), &scopes)?;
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
                let (node, columns) = lower(input, schemas, stages, roles, layouts)?;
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
    roles: &Roles,
    types: &[Arc<TypeLayout>],
) -> Result<(Vec<(String, Query)>, Query)> {
    let mut schemas = HashMap::new();
    let mut stages = LookupStages::default();
    let layouts = LayoutAnnotations {
        types,
        slots: types.iter().map(|_| OnceCell::new()).collect(),
    };
    for (name, input) in ctes {
        let (tree, layout) = lower(input, &schemas, &mut stages, roles, &layouts)
            .map_err(|error| invalid(format!("relation {name}: {error}")))?;
        stages.ctes.push((name.clone(), tree.emit(&layout)?));
        schemas.insert(name.clone(), layout);
    }
    let (tree, layout) = lower(output, &schemas, &mut stages, roles, &layouts)?;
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
                literal: None,
            });
        }
    }
    Ok((stages.ctes, tree.emit(&layout)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn label_case(right_type: PhysicalType) -> BTreeMap<Slot, SlotLayout> {
        let product = |tag: &str, carrier| TypeLayout::Product {
            shape: Shape::Product { roles: Some(0), arity: 2 },
            fields: vec![
                Arc::new(TypeLayout::Scalar { carrier: PhysicalType::Text, literal: Some(Arc::new(Literal::Text(tag.into()))) }),
                Arc::new(TypeLayout::Scalar { carrier, literal: None }),
            ],
        };
        let roles = Roles::from([(0, vec![Arc::from("source"), Arc::from("key")])]);
        TypeLayout::Union(vec![
            Arc::new(product("integer", PhysicalType::Int)),
            Arc::new(product("other", right_type)),
        ]).slots(&roles)
    }

    #[test]
    fn typed_payloads_witness_literal_labels() {
        let layout = label_case(PhysicalType::Text);
        let emitted = Layout::flat_columns(&layout);
        assert!(layout.values().any(|slot| {
            matches!(&slot.proof.labels, Some(LabelLayout::Witnesses(labels)) if labels.len() == 2)
        }));
        assert_eq!(emitted.len(), 2);
        assert!(emitted.iter().all(|slot| matches!(slot.kind, Part::Leaf(_))));
    }

    #[test]
    fn indistinguishable_payloads_keep_only_the_label_code() {
        let layout = label_case(PhysicalType::Int);
        let emitted = Layout::flat_columns(&layout);
        assert!(layout.values().any(|slot| {
            matches!(&slot.proof.labels, Some(LabelLayout::Codes(labels)) if labels.len() == 2)
        }));
        assert_eq!(emitted.len(), 2);
        assert_eq!(emitted.iter().filter(|slot| slot.kind == Part::LabelCode).count(), 1);
    }
}
