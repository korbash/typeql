//! Derived recovery fields (semantics §5.4.1, architecture §3.10
//! `field_derivations`). Recipes become implementation cells over the read of
//! the selected source that represents the target; logical cells and types do
//! not change.
use super::bindings::{recovery_properties, RecoveryProperties};
use super::*;
use crate::lua_boundary::ScalarSyntax;
use crate::recoverability::{Deriver, StoredColumn};
use crate::semantic_plan::subject::{term, term_on};
use crate::semantic_plan::values::StaticType;
use crate::storage::bindings::{
    columns, Contract, FieldDerivation, ReadKind, RecoveryDiscriminator, RecoveryRole,
};
use crate::storage::cell_operation::{Datum, Member};
use crate::storage::CellInput;
use crate::storage::ReadCells;
use std::rc::Rc;

/// Pass-local proof retained until its automatic declaration is refreshed.
/// Related groups share the parent view, never a mutable catalogue.
pub(super) struct PreparedRecovery {
    pub target: CellId,
    pub visible: CellId,
    pub properties: Rc<RecoveryProperties>,
    pub subset: bool,
    pub derived: Derived,
}

impl PreparedRecovery {
    /// An automatic group may be partial. For an explicit check, reuse the
    /// recipes only when every promised field is present and there is no
    /// alternative identity to try if an inverse lookup fails.
    pub fn covers_requirement(&self) -> bool {
        let properties = &self.properties;
        properties.identifying.candidates().len() == 1
            && properties.promised.iter().all(|(name, _)| {
                properties.identifying.hidden(name) || self.derived.provides(name)
            })
    }
}

type AutomaticGroups = BTreeMap<BTreeMap<String, String>, Option<PreparedRecovery>>;

#[derive(Clone)]
pub(super) struct Derived {
    /// The identifying fields every read of the record stores.
    pub identity: Vec<String>,
    /// Every read of the record in `namespace.name` order, each with the
    /// recipes it gives; no read is chosen (semantics §5.4.2).
    pub reads: Vec<DerivedRead>,
    pub parts: Vec<DerivedPart>,
    pub discriminator: Option<RecoveryDiscriminator>,
}

impl Derived {
    pub(super) fn provides(&self, name: &str) -> bool {
        self.reads.iter().any(|read| read.fields.iter().any(|(field, _)| field.field == name))
    }

    /// The tables of a proof include all parts of a partition, even though
    /// its single union read has no table binding of its own.
    pub(super) fn bindings(&self) -> BTreeSet<&String> {
        self.reads.iter().map(|read| &read.binding)
            .chain(self.parts.iter().map(|part| &part.binding))
            .collect()
    }
}

/// The identifying fields of a recovery (semantics §5.4, §5.4.2).
#[derive(PartialEq)]
pub(super) enum Identifying {
    /// Every one of these: the projections of a fact value, a fixed
    /// identity, or none for a single-fact set.
    All(Vec<String>),
    /// The first of these total injective metrics, ranked by cell, that
    /// every table of the record stores: the tables join by it.
    OneOf(Vec<String>),
    /// A restricted view may need an identifying property outside the view.
    Available {
        candidates: Vec<String>,
        hidden: BTreeSet<String>,
    },
}

#[derive(Clone)]
pub(super) struct DerivedPart {
    pub source: String,
    pub population: CellId,
    pub binding: String,
    pub literals: Vec<crate::datum::Datum>,
    pub bound: Option<crate::semantic_plan::Type>,
}

/// One read of the record (reverse-sources.md «Несколько таблиц одного
/// множества»): a table, or the union of the parts of a partition, with
/// the identity and every promised property it recovers on the whole set,
/// in view order, with their implementation cells.
#[derive(Clone)]
pub(super) struct DerivedRead {
    pub source: String,
    pub binding: String,
    pub kind: ReadKind,
    pub population: CellId,
    pub fields: Vec<(FieldDerivation, CellId)>,
}

/// `Base.metric` for a declared metric, the presentation for a dimension.
pub(crate) fn metric_name(store: &crate::storage::Store, cell: &CellId) -> Result<String> {
    let formula = store
        .formula(cell)?
        .ok_or("missing metric formula for its name")?;
    let result = store.require_result(cell)?;
    Ok(match result.r#type {
        StaticType::Set(dtype) => dtype.presentation()?,
        StaticType::Metric(dtype) => {
            let name = match &formula.operation {
                Operation::SourceField { key, .. } => key.name.clone(),
                Operation::HistoryProjection(name) => name.clone(),
                Operation::Member(member) => member.name.clone().unwrap_or_default(),
                Operation::NamedValue { .. } | Operation::Formula { .. } => {
                    match formula.inputs.iter().rev().find_map(|input| match input {
                        CellInput::Cell(cell) => Some(*cell),
                        CellInput::Name(_) => None,
                    }) {
                        Some(inner) => return metric_name(store, &inner),
                        None => String::new(),
                    }
                }
                _ => return Ok(format!("формула на {}", dtype.domain.presentation()?)),
            };
            let name = crate::semantic_plan::identity::metric_label(&name);
            format!("{}.{name}", dtype.domain.presentation()?)
        }
        _ => "значение".into(),
    })
}

/// One selected table that stores the target or a part of it.
#[derive(Clone)]
struct Part {
    name: String,
    binding: String,
    domain: CellId,
    source: crate::storage::bindings::Representation,
}

/// The promised properties derived from one table: each one or the
/// premise it misses.
struct PromisedProperty {
    name: String,
    cell: CellId,
    term: crate::semantic_plan::subject::Term,
    domain: Option<crate::semantic_plan::Type>,
    result: crate::semantic_plan::Type,
    projection: Option<Vec<String>>,
}

/// All proofs of one property on one table, in the solver's order.
/// Each proof keeps its own premises and executable cell.
type FieldRecipes = Vec<(FieldDerivation, CellId)>;

#[derive(Clone)]
struct PartDerived {
    population: CellId,
    fields: Vec<std::result::Result<FieldRecipes, String>>,
}

impl Identifying {
    fn candidates(&self) -> Vec<Vec<String>> {
        match self {
            Self::All(fields) => vec![fields.clone()],
            Self::OneOf(names)
            | Self::Available {
                candidates: names, ..
            } => names.iter().map(|name| vec![name.clone()]).collect(),
        }
    }

    fn hidden(&self, name: &str) -> bool {
        matches!(self, Self::Available { hidden, .. } if hidden.contains(name))
    }

    fn required(&self, role: RecoveryRole, name: &str) -> bool {
        !matches!(role, RecoveryRole::Automatic) && !self.hidden(name)
    }
}

/// Each record has one typed identity. The automatic catalogue publishes
/// distinct compatible groups independently. For a requirement, any proof
/// is sufficient. Candidate identities are always ranked by CellId.
#[derive(Default)]
struct Alternatives {
    groups: Vec<Derived>,
    failure: Option<CoreError>,
}

impl Alternatives {
    fn consider(&mut self, candidate: Result<Derived>) -> Result<()> {
        match candidate {
            Ok(derived) => self.groups.push(derived),
            Err(error @ CoreError::Invalid(_)) => {
                self.failure.get_or_insert(error);
            }
            Err(error) => return Err(error),
        }
        Ok(())
    }

    fn finish<T>(
        mut self,
        target_name: &str,
        mut check: impl FnMut(&mut Derived) -> Result<T>,
    ) -> Result<(Derived, T)> {
        // Keep the old deterministic preference among proofs. A larger
        // group only wins after its references have also been proven.
        self.groups
            .sort_by_key(|group| std::cmp::Reverse(group.reads.len()));
        let mut failure = None;
        for mut group in self.groups {
            match check(&mut group) {
                Ok(proof) => return Ok((group, proof)),
                Err(error) if error.invalidates_command() => return Err(error),
                Err(error) => {
                    failure.get_or_insert(error);
                }
            }
        }
        Err(failure.or(self.failure).unwrap_or_else(|| {
            format!("{target_name}: ни одна перечисляющая таблица не восстанавливает идентичность {target_name}").into()
        }))
    }
}

fn names(parts: &[Part]) -> String {
    parts
        .iter()
        .map(|part| part.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

type PartitionTest = (
    crate::semantic_plan::subject::Term,
    CellId,
    crate::semantic_plan::Type,
    crate::semantic_plan::Type,
);

/// Group candidates by tested expression. Coverage and a common identity
/// are still proved by derive_partition, including for nominal partitions.
fn partition_groups(
    tests: &[Option<PartitionTest>],
    domains: &[crate::semantic_plan::domains::Domain],
) -> Result<BTreeSet<Vec<usize>>> {
    let mut families = Vec::<Vec<usize>>::new();
    for (index, test) in tests.iter().enumerate() {
        crate::interrupt::charge(1 + families.len())?;
        // A provably empty branch contributes no facts and should not
        // force every candidate to recover its properties there.
        let empty = match test {
            Some((_, _, _, bound)) => bound.single_literal().is_none() && bound.is_empty()?,
            None => domains[index].disjoint(&domains[index])?,
        };
        if empty {
            continue;
        }
        if let Some(family) = families.iter_mut().find(|family| {
            tests[family[0]].as_ref().map(|test| &test.0) == test.as_ref().map(|test| &test.0)
        }) {
            family.push(index);
        } else {
            families.push(vec![index]);
        }
    }
    let mut groups = BTreeSet::new();
    for family in families {
        // Preserve the single pass over a literal partition in rule 7.
        let mut seen = std::collections::HashSet::new();
        let mut distinct = true;
        for &index in &family {
            let Some(values) = tests[index]
                .as_ref()
                .and_then(|test| test.3.finite_literals())
            else {
                distinct = false;
                break;
            };
            crate::interrupt::charge(values.len())?;
            if !values.into_iter().all(|(_, value)| seen.insert(value)) {
                distinct = false;
                break;
            }
        }
        if distinct {
            groups.insert(family);
            continue;
        }

        // Edges mean that two branches cannot be used together. Store only
        // conflicts, in ascending index order, not the disjoint pairs.
        crate::interrupt::charge(family.len())?;
        let mut conflicts = vec![Vec::new(); family.len()];
        for (i, &left) in family.iter().enumerate() {
            crate::interrupt::charge(i)?;
            for (j, &right) in family[..i].iter().enumerate() {
                let apart = match (&tests[left], &tests[right]) {
                    (Some(a), Some(b)) => a.3.disjoint(&b.3)?,
                    _ => domains[left].disjoint(&domains[right])?,
                };
                if !apart {
                    crate::interrupt::charge(2)?;
                    conflicts[i].push(j);
                    conflicts[j].push(i);
                }
            }
        }
        maximal_partitions(&family, &conflicts, &mut groups)?;
    }
    Ok(groups)
}

/// Iterative Bron–Kerbosch on the disjointness graph. Every cover of
/// nonempty parts is maximal: any extra part would overlap the cover.
/// A maximal extension must take the pivot or one of its conflicts.
/// Exclude earlier choices in sibling branches so each set is emitted once.
fn maximal_partitions(
    family: &[usize],
    conflicts: &[Vec<usize>],
    groups: &mut BTreeSet<Vec<usize>>,
) -> Result<()> {
    use crate::interrupt::charge;
    charge(family.len())?;
    let (fixed, choices): (Vec<_>, Vec<_>) =
        (0..family.len()).partition(|&i| conflicts[i].is_empty());
    let mut stack = vec![(fixed, choices, Vec::<usize>::new())];
    while let Some((selected, mut choices, mut excluded)) = stack.pop() {
        let Some(&pivot) = choices.first() else {
            if excluded.is_empty() {
                charge(selected.len())?;
                let mut group: Vec<_> = selected.into_iter().map(|i| family[i]).collect();
                group.sort_unstable();
                groups.insert(group);
            }
            continue;
        };
        charge(choices.len())?;
        let mut cursor = 0;
        while cursor < choices.len() {
            let next = choices[cursor];
            if next != pivot && conflicts[pivot].binary_search(&next).is_err() {
                cursor += 1;
                continue;
            }
            // Alternative copies on independent branches multiply. Charge
            // each extension before materializing any of its search state.
            charge(selected.len() + choices.len() + excluded.len())?;
            choices.swap_remove(cursor);
            let compatible = |i: &usize| conflicts[next].binary_search(i).is_err();
            let mut extended = selected.clone();
            extended.push(next);
            stack.push((
                extended,
                choices.iter().copied().filter(compatible).collect(),
                excluded.iter().copied().filter(compatible).collect(),
            ));
            excluded.push(next);
        }
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn overlapping_partitions_enumerate_all_maximal_groups_and_allow_cancellation() -> Result<()> {
    // The middle branch overlaps both outside branches. An independent
    // pair of copies must combine with either resolution of that overlap.
    use crate::semantic_plan::subject::Term;
    use crate::semantic_plan::{domains::Domain, identity::BuiltinKind, Type};
    let number = Type::builtin(BuiltinKind::Number);
    let literal = |i| number.literal(&Datum::Integer(i));
    let metric = CellId::fixture("partition");
    let tests = [
        literal(1)?,
        literal(1)?.union(&literal(2)?)?,
        literal(2)?,
        literal(3)?,
        literal(3)?,
        literal(4)?,
        Type::empty(),
    ]
    .map(|bound| Some((Term::Leaf(metric), metric, number.clone(), bound)));
    let domains = vec![Domain::typed(number); tests.len()];
    let groups = partition_groups(&tests, &domains)?;
    assert_eq!(
        groups,
        BTreeSet::from([
            vec![0, 2, 3, 5],
            vec![0, 2, 4, 5],
            vec![1, 3, 5],
            vec![1, 4, 5],
        ])
    );
    let family: Vec<_> = (0..40).collect();
    let copies: Vec<_> = family.iter().map(|i| vec![i ^ 1]).collect();
    let error = crate::interrupt::cancel_after(1024, || {
        maximal_partitions(&family, &copies, &mut BTreeSet::new())
    })
    .unwrap_err();
    assert!(matches!(error, CoreError::Limit(_)));
    Ok(())
}

/// The message of a property no column of a table stores.
const NO_COLUMN: &str =
    "ни одна колонка выбранных таблиц не хранит это свойство; добавьте колонку с его формулой";

impl Graph {
    /// One group per common identity or complete partition. A group can
    /// admit several identifying metrics. Its record will use the first
    /// common one by rank, so do not register the same tables twice.
    pub(super) fn automatic_groups(
        &self,
        target: &CellId,
        visible: &CellId,
        bindings: &BTreeMap<String, String>,
    ) -> Result<AutomaticGroups> {
        let store = &crate::context::current().store;
        let properties = Rc::new(recovery_properties(store, target, visible, bindings)?);
        let groups = self.recovery_groups(
            target,
            &properties.promised,
            &properties.identifying,
            bindings,
            RecoveryRole::Automatic,
        )?;
        let mut sets = AutomaticGroups::new();
        for derived in groups.groups {
            let used = derived.bindings();
            let sources = bindings
                .iter()
                .filter(|(_, key)| used.contains(*key))
                .map(|(name, key)| (name.clone(), key.clone()))
                .collect::<BTreeMap<_, _>>();
            if sets.contains_key(&sources) {
                continue;
            }
            let subset = sources.len() != bindings.len();
            // The first ranked key of a larger joined group can also
            // identify a smaller one. In isolation the smaller group would
            // use that earlier key, including its presence guards.
            let earlier_key = subset
                && derived.parts.is_empty()
                && sets
                    .keys()
                    .any(|prior| sources.keys().all(|name| prior.contains_key(name)));
            sets.insert(
                sources,
                (!earlier_key).then(|| PreparedRecovery {
                    target: *target,
                    visible: *visible,
                    properties: Rc::clone(&properties),
                    subset,
                    derived,
                }),
            );
        }
        Ok(sets)
    }

    /// Keep every usable recipe of a compatible set of reads. Only a
    /// requirement promises a complete view, and only its explicit list
    /// obliges every supplied table to participate in the proof.
    pub(super) fn derive_recovery<T>(
        &self,
        target: &CellId,
        target_fields: &[(String, CellId)],
        identity: &Identifying,
        sources: &BTreeMap<String, String>,
        role: RecoveryRole,
        check: impl FnMut(&mut Derived) -> Result<T>,
    ) -> Result<(Derived, T)> {
        let groups = self.recovery_groups(target, target_fields, identity, sources, role)?;
        let name = metric_name(&crate::context::current().store, target)?;
        groups.finish(&name, check)
    }

    fn recovery_groups(
        &self,
        target: &CellId,
        target_fields: &[(String, CellId)],
        identity: &Identifying,
        sources: &BTreeMap<String, String>,
        role: RecoveryRole,
    ) -> Result<Alternatives> {
        let explicit = role.explicit();
        let store = &crate::context::current().store;
        let StaticType::Set(target_type) = store.require_result(target)?.r#type else {
            return Err("recovery target must be a dimension".into());
        };
        let target_name = target_type.presentation()?;
        let target_domain = store
            .cell_dimension_domain(target)?
            .ok_or("recovery target must be a dimension")?;
        let mut whole = Vec::new();
        let mut parts = Vec::new();
        // Tables of the whole set whose row a fact may lack (semantics §5.3).
        let mut optional = Vec::new();
        let mut domains = Vec::new();
        for (name, binding) in sources {
            let Some(physical) = store.checked_physical_binding(binding)? else {
                continue;
            };
            let Contract::Representation(source) = physical.contract else {
                continue;
            };
            let domain = source.domain.cell(store)?;
            let Some(candidate) = store.cell_dimension_domain(&domain)? else {
                continue;
            };
            let part = Part {
                name: name.clone(),
                binding: binding.clone(),
                domain,
                source,
            };
            let kind = part.source.read_kind(&target_domain, &candidate)?;
            if part.source.optional && kind.is_none() {
                if !explicit {
                    continue;
                }
                // A table of the whole set whose row a fact may lack
                // contradicts a table of a subset: outside it there is no
                // property (semantics §5.3).
                return Err(format!(
                    "{name}: optional = true — таблица всего {target_name}, в которой у факта может не быть строки; у таблицы над подмножеством вне него свойства нет, это противоречит optional"
                )
                .into());
            }
            if kind == Some(ReadKind::Optional) {
                optional.push(part);
            } else if kind == Some(ReadKind::Whole) {
                whole.push(part);
            } else if kind == Some(ReadKind::Part) {
                parts.push(part);
                domains.push(candidate);
            } else if explicit {
                let stored = match store.require_result(&part.domain)?.r#type {
                    StaticType::Set(dtype) => dtype.presentation()?,
                    _ => return Err("stored set must be a dimension".into()),
                };
                return Err(format!(
                    "{target_name}: from перечисляет только таблицы {target_name} и его частей; {name} хранит {stored}"
                )
                .into());
            }
        }
        // A record assembled from parts holds no other table yet (semantics
        // §5.4.2, item 2): an optional table beside a partition is an error.
        if explicit && whole.is_empty() && !optional.is_empty() && !parts.is_empty() {
            return Err(format!(
                "{target_name}: таблица optional ({}) рядом с разбиением на части ({}); запись из частей других таблиц не содержит, нужна таблица, хранящая всё {target_name}",
                names(&optional),
                names(&parts)
            )
            .into());
        }
        // An optional table does not list the facts: some table must.
        if whole.is_empty() && parts.is_empty() && !optional.is_empty() {
            return Err(format!(
                "{target_name}: таблица optional ({}) не перечисляет факты {target_name}; нужна таблица, хранящая всё {target_name}",
                names(&optional)
            )
            .into());
        }
        if whole.is_empty() && parts.is_empty() {
            return Err(format!(
                "{target_name}: ни одна выбранная таблица не хранит {target_name}"
            )
            .into());
        }
        let mut read_fetch = store.fetch();
        let null =
            crate::semantic_plan::Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
        let promised = target_fields
            .iter()
            .map(|(name, cell)| {
                let (_, value) = read_fetch.read(cell)?;
                let (domain, result) = match value.r#type {
                    StaticType::Metric(dtype) => (Some(dtype.domain), dtype.result),
                    StaticType::Set(dtype) => (None, dtype),
                    _ => {
                        return Err(
                            format!("{target_name}.{name}: поле должно быть метрикой").into()
                        )
                    }
                };
                let projection = match &domain {
                    Some(domain) => crate::storage::bindings::row_key::projection(
                        domain,
                        cell,
                        &null,
                        &mut read_fetch,
                    )?,
                    None => None,
                };
                Ok(PromisedProperty {
                    name: name.clone(),
                    cell: *cell,
                    term: term_on(cell, &target_domain, &mut read_fetch)?,
                    domain,
                    result,
                    projection,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let mut choices = Alternatives::default();
        if !whole.is_empty() {
            choices = self.derive_joined(
                &target_name,
                &target_domain,
                target_fields,
                &promised,
                identity,
                whole,
                parts.clone(),
                optional,
                role,
            )?;
            // A whole-table group may still fail on a referenced key.
            // Only a fixed bundle rules out a separate partition proof.
            if explicit {
                return Ok(choices);
            }
        }
        if parts.is_empty() {
            return Ok(choices);
        }
        // Rule 7 only proves a partition from filters of the target itself.
        let mut evaluator = cell_evaluator()?;
        let mut tests = Vec::new();
        for part in &parts {
            let mut proof = None;
            if let Some(predicate) = target_filter(&target_domain, part)? {
                if let Some(test) = evaluator.static_test(predicate, &mut read_fetch)? {
                    proof = Some((
                        term(&test.subject, &mut read_fetch)?,
                        test.subject,
                        test.entire,
                        test.bound,
                    ));
                }
            }
            tests.push(proof);
        }
        let groups = if explicit {
            BTreeSet::from([(0..parts.len()).collect()])
        } else {
            partition_groups(&tests, &domains)?
        };
        for indices in groups {
            choices.consider(self.derive_partition(
                &target_name,
                &target_type,
                target_fields,
                &promised,
                identity,
                indices.iter().map(|&i| parts[i].clone()).collect(),
                indices.iter().map(|&i| domains[i].clone()).collect(),
                indices.iter().map(|&i| tests[i].clone()).collect(),
                role,
            ))?;
        }
        Ok(choices)
    }

    #[allow(clippy::too_many_arguments)]
    fn derive_partition(
        &self,
        target_name: &str,
        target_type: &crate::semantic_plan::Type,
        target_fields: &[(String, CellId)],
        promised: &[PromisedProperty],
        identifying: &Identifying,
        parts: Vec<Part>,
        domains: Vec<crate::semantic_plan::domains::Domain>,
        tests: Vec<Option<PartitionTest>>,
        role: RecoveryRole,
    ) -> Result<Derived> {
        let store = &crate::context::current().store;
        // Compare finite bounds in one pass over their normalized literals.
        let literals = tests
            .iter()
            .map(|test| {
                test.as_ref()
                    .and_then(|(_, _, _, bound)| bound.finite_literals())
            })
            .collect::<Vec<_>>();
        let mut seen = std::collections::HashSet::new();
        let mut carrier = None;
        let same_test = tests
            .first()
            .and_then(Option::as_ref)
            .is_some_and(|(first, _, _, _)| {
                tests
                    .iter()
                    .all(|test| test.as_ref().is_some_and(|(term, _, _, _)| term == first))
            });
        let distinct_literals = same_test
            && literals.iter().all(|literals| {
                literals.as_ref().is_some_and(|literals| {
                    literals.iter().all(|(primitive, value)| {
                        carrier.get_or_insert_with(|| primitive.clone()) == primitive
                            && seen.insert(value)
                    })
                })
            });
        if !distinct_literals {
            for left in 0..parts.len() {
                for right in left + 1..parts.len() {
                    let by_test = match (&tests[left], &tests[right]) {
                        (Some((a, _, _, left)), Some((b, _, _, right))) => {
                            a == b && left.disjoint(right)?
                        }
                        _ => false,
                    };
                    if !by_test && !domains[left].disjoint(&domains[right])? {
                        return Err(format!(
                            "{target_name}: не доказано, что части {} и {} не пересекаются",
                            parts[left].name, parts[right].name
                        )
                        .into());
                    }
                }
            }
        }
        let partition = if same_test {
            let (_, _, entire, _) = tests[0].as_ref().expect("one static test");
            match entire.finite_literals().filter(|_| distinct_literals) {
                Some(values) => values.iter().all(|(primitive, value)| {
                    Some(primitive) == carrier.as_ref() && seen.contains(value)
                }),
                None => {
                    let mut union = crate::semantic_plan::Type::empty();
                    for test in tests.iter().flatten() {
                        union = union.union(&test.3)?;
                    }
                    entire.subtype(&union)?
                }
            }
        } else {
            false
        };
        let covered = partition || {
            // Parts typed by disjoint bases cover a union of those bases.
            let mut union = crate::semantic_plan::Type::empty();
            let mut nominal = true;
            for (part, domain) in parts.iter().zip(&domains) {
                match store.require_result(&part.domain)?.r#type {
                    StaticType::Set(dtype) => {
                        nominal &= crate::semantic_plan::domains::Domain::typed(dtype.clone())
                            .equivalent(domain)?;
                        union = union.union(&dtype)?;
                    }
                    _ => nominal = false,
                }
            }
            nominal && target_type.subtype(&union)?
        };
        if !covered {
            return Err(format!(
                "{target_name}: не доказано, что части {} покрывают {target_name}",
                names(&parts)
            )
            .into());
        }
        let discriminator = match tests.first() {
            Some(Some((term, _, _, _))) if partition => {
                use crate::semantic_plan::subject::Term;
                let mut cursor = term;
                let mut roles = Vec::new();
                while let Term::Project { parent, role } = cursor {
                    roles.push(role.clone());
                    cursor = parent;
                }
                roles.reverse();
                match cursor {
                    Term::Leaf(metric) => Some(RecoveryDiscriminator {
                        metric: *metric,
                        roles,
                    }),
                    _ => None,
                }
            }
            _ => None,
        };
        let premise = match tests.first() {
            Some(Some((_, tested, _, _))) if partition => {
                let metric = metric_name(store, tested)?;
                let kind = if literals.iter().all(Option::is_some) {
                    "литералам"
                } else {
                    "типам значений"
                };
                format!(
                    "части {} разбивают {target_name} по {kind} {metric}",
                    names(&parts)
                )
            }
            _ => format!("части {} разбивают {target_name} по типам", names(&parts)),
        };
        let derived = parts
            .iter()
            .map(|part| self.derive_part(target_name, promised, part))
            .collect::<Result<Vec<_>>>()?;
        // A field of a partition must be recoverable in every branch.
        // Narrowing may make a different recipe applicable in each one.
        let covered = (0..target_fields.len())
            .map(|index| derived.iter().all(|part| part.fields[index].is_ok()))
            .collect::<Vec<_>>();
        let mut errors = Vec::new();
        for part in &derived {
            for ((name, _), field) in target_fields.iter().zip(&part.fields) {
                if identifying.required(role, name) {
                    if let Err(cause) = field {
                        errors.push(cause.clone());
                    }
                }
            }
        }
        if !errors.is_empty() {
            return Err(errors.join("\n").into());
        }
        let identity = identifying
            .candidates()
            .into_iter()
            .find(|fields| {
                fields.iter().all(|name| {
                    target_fields
                        .iter()
                        .zip(&covered)
                        .any(|((field, _), ok)| field == name && *ok)
                })
            })
            .ok_or_else(|| {
                format!(
                    "{target_name}: части {} не восстанавливают общую идентичность",
                    names(&parts)
                )
            })?;
        let population = complete(CellFormula {
            operation: Operation::OneOf,
            inputs: derived
                .iter()
                .map(|part| CellInput::Cell(part.population))
                .collect(),
        })?;
        let mut fields = Vec::new();
        for (index, (name, _)) in target_fields.iter().enumerate() {
            if !covered[index] || (identifying.hidden(name) && !identity.contains(name)) {
                continue;
            }
            let mut field = FieldDerivation {
                field: name.clone(),
                subject: format!("{target_name}.{name}"),
                rule: "parts".into(),
                source: Some(names(&parts)),
                columns: vec![],
                premises: vec![premise.clone()],
                keys: vec![],
                cell: None,
            };
            let arms = derived.iter().map(|part| {
                let recipes = part.fields[index].as_ref().expect("covered in every part");
                (part.population, recipes)
            });
            let implementation = self.partition_case(population, &mut field, arms)?;
            fields.push((field, implementation));
        }
        Ok(Derived {
            identity,
            reads: vec![DerivedRead {
                source: names(&parts),
                binding: String::new(),
                kind: ReadKind::Partition,
                population,
                fields,
            }],
            discriminator,
            parts: parts
                .into_iter()
                .zip(derived)
                .zip(literals)
                .zip(tests)
                .map(|(((part, derived), literal), test)| DerivedPart {
                    source: part.name.clone(),
                    population: derived.population,
                    binding: part.binding,
                    literals: literal
                        .into_iter()
                        .flatten()
                        .map(|(_, value)| value)
                        .collect(),
                    bound: test.map(|(_, _, _, bound)| bound),
                })
                .collect(),
        })
    }

    fn partition_case<'a>(
        &self,
        population: CellId,
        explanation: &mut FieldDerivation,
        arms: impl IntoIterator<Item = (CellId, &'a FieldRecipes)>,
    ) -> Result<CellId> {
        let mut inputs = vec![CellInput::Cell(population)];
        for (part_population, recipes) in arms {
            let condition = complete(CellFormula {
                operation: Operation::Call {
                    method: crate::storage::cell_operation::Method::Is,
                    arguments: vec![crate::storage::cell_operation::Argument::Dimension(1)],
                },
                inputs: vec![
                    CellInput::Cell(population),
                    CellInput::Cell(part_population),
                ],
            })?;
            inputs.push(CellInput::Cell(condition));
            // Choices are local to the value in an arm. Independent arms
            // never require a product of implementations.
            inputs.push(CellInput::Cell(crate::recoverability::implementation_choice(
                recipes.iter().map(|(_, cell)| *cell),
                complete,
            )?));
            let mut evidence = Vec::new();
            for (field, _) in recipes {
                let source = field.source.as_deref().unwrap_or_default();
                for column in &field.columns {
                    let column = format!("{source}.{column}");
                    if !explanation.columns.contains(&column) {
                        explanation.columns.push(column);
                    }
                }
                for key in &field.keys {
                    if !explanation.keys.contains(key) {
                        explanation.keys.push(key.clone());
                    }
                }
                let mut premises = vec![format!("{source}: {}", field.rule)];
                premises.extend(field.premises.iter().cloned());
                if recipes.len() == 1 {
                    for premise in premises {
                        if !explanation.premises.contains(&premise) {
                            explanation.premises.push(premise);
                        }
                    }
                } else {
                    evidence.push(format!("({})", premises.join(", ")));
                }
            }
            if !evidence.is_empty() {
                explanation.premises.push(evidence.join(" или "));
            }
        }
        let null = RecipeBuild {
            graph: self,
            read: population,
            selection: population,
            before_row_condition: false,
            row: None,
            slots: BTreeMap::new(),
            substituted: BTreeMap::new(),
        }
        .null()?;
        inputs.push(CellInput::Cell(null));
        complete(CellFormula { operation: Operation::Case, inputs })
    }

    /// Tables of the whole target, of its filtered parts and optional
    /// tables: every one is a read of the record, in `namespace.name` order,
    /// joined by identity when the query reads it. Every table stores the
    /// identity. Each table that recovers a property on the whole target is
    /// a recipe of it (semantics §5.4.2); a table of a part is one only when
    /// the property's value outside the part follows from its filter. A
    /// required property without a recipe rules out this group.
    #[allow(clippy::too_many_arguments)]
    fn derive_joined(
        &self,
        target_name: &str,
        target_domain: &crate::semantic_plan::domains::Domain,
        target_fields: &[(String, CellId)],
        promised: &[PromisedProperty],
        identifying: &Identifying,
        whole: Vec<Part>,
        parts: Vec<Part>,
        optional: Vec<Part>,
        role: RecoveryRole,
    ) -> Result<Alternatives> {
        let mut tables = whole
            .into_iter()
            .map(|part| (ReadKind::Whole, part))
            .chain(parts.into_iter().map(|part| (ReadKind::Part, part)))
            .chain(optional.into_iter().map(|part| (ReadKind::Optional, part)))
            .collect::<Vec<_>>();
        tables.sort_by(|(_, a), (_, b)| a.name.cmp(&b.name));
        // A recipe is local to the row it describes. At a left join the
        // planner guards the entire recipe by the actual match of that row.
        let derived = tables.iter()
            .map(|(_, table)| self.derive_part(target_name, promised, table))
            .collect::<Result<Vec<_>>>()?;
        let stores = |derived: &PartDerived, name: &str| {
            target_fields
                .iter()
                .position(|(field, _)| field == name)
                .is_some_and(|index| derived.fields[index].is_ok())
        };
        // Each candidate defines a maximal compatible group. An optional
        // read or a filtered part may join a group, never enumerate it.
        let explicit = role.explicit();
        let mut choices = Alternatives::default();
        for identity in identifying.candidates() {
            let compatible = |part: &PartDerived| identity.iter().all(|name| stores(part, name));
            if !explicit
                && !tables.iter().zip(&derived).any(|((kind, _), part)| {
                    *kind == ReadKind::Whole && compatible(part)
                })
            {
                // Keep the solver's precise reason for a missing identity
                // (e.g. where the inverse chain stopped).
                if choices.failure.is_none() {
                    let errors = tables
                        .iter()
                        .zip(&derived)
                        .filter(|((kind, _), _)| *kind == ReadKind::Whole)
                        .map(|(_, part)| part)
                        .flat_map(|part| target_fields.iter().zip(&part.fields))
                        .filter(|((name, _), _)| identity.contains(name))
                        .filter_map(|(_, field)| field.as_ref().err().cloned())
                        .collect::<Vec<_>>();
                    if !errors.is_empty() {
                        choices.failure = Some(errors.join("\n").into());
                    }
                }
                continue;
            }
            let mut group = Vec::new();
            for ((kind, table), part) in tables.iter().zip(&derived) {
                if explicit || compatible(part) {
                    group.push(((*kind, table), part.clone()));
                }
            }
            if group.is_empty() {
                continue;
            }
            choices.consider(self.joined_group(
                target_name,
                target_domain,
                target_fields,
                identifying,
                &identity,
                group,
                role,
            ))?;
        }
        Ok(choices)
    }

    #[allow(clippy::too_many_arguments)]
    fn joined_group(
        &self,
        target_name: &str,
        target_domain: &crate::semantic_plan::domains::Domain,
        target_fields: &[(String, CellId)],
        identifying: &Identifying,
        identity: &[String],
        group: Vec<((ReadKind, &Part), PartDerived)>,
        role: RecoveryRole,
    ) -> Result<Derived> {
        let (tables, derived): (Vec<_>, Vec<_>) = group.into_iter().unzip();
        let mut errors = Vec::new();
        // Whether table `t` is a recipe of property `i`.
        let mut recipe = vec![vec![false; target_fields.len()]; tables.len()];
        for (index, (name, cell)) in target_fields.iter().enumerate() {
            let subject = format!("{target_name}.{name}");
            if identity.contains(name) {
                for (table, ((_, part), derived)) in tables.iter().zip(&derived).enumerate() {
                    if let Err(cause) = &derived.fields[index] {
                        if tables.len() == 1 {
                            errors.push(cause.clone());
                            continue;
                        }
                        errors.push(format!(
                            "{subject}: таблица {} не хранит идентичность {target_name}",
                            part.name
                        ));
                    }
                    recipe[table][index] = true;
                }
                continue;
            }
            if identifying.hidden(name) {
                continue;
            }
            let mut uncovered = Vec::new();
            for (table, ((kind, part), derived)) in tables.iter().zip(&derived).enumerate() {
                if derived.fields[index].is_err() {
                    continue;
                }
                if *kind == ReadKind::Part && !self.null_outside(target_domain, part, cell)? {
                    uncovered.push(part);
                    continue;
                }
                recipe[table][index] = true;
            }
            if !identifying.required(role, name) || recipe.iter().any(|table| table[index]) {
                continue;
            }
            if !uncovered.is_empty() {
                for part in uncovered {
                    let condition = self.part_condition(part)?;
                    errors.push(format!(
                        "{subject}: таблица {} хранит только факты {target_name}, где {condition}; для остальных фактов значение не следует из фильтра",
                        part.name
                    ));
                }
                continue;
            }
            let mut causes = Vec::new();
            for part in &derived {
                if let Err(error) = &part.fields[index] {
                    if !causes.contains(error) {
                        causes.push(error.clone());
                    }
                }
            }
            if causes.len() > 1 {
                let generic = format!("{subject}: {NO_COLUMN}");
                causes.retain(|cause| *cause != generic);
            }
            errors.extend(causes);
        }
        if !errors.is_empty() {
            return Err(errors.join("\n").into());
        }
        let tables_len = tables.len();
        let mut reads = Vec::new();
        for (table, ((kind, part), derived)) in tables.into_iter().zip(derived).enumerate() {
            let mut fields = Vec::new();
            for (index, field) in derived.fields.into_iter().enumerate() {
                if !recipe[table][index] {
                    continue;
                }
                for (mut field, implementation) in field.map_err(CoreError::from)? {
                    if tables_len > 1 && !identity.contains(&target_fields[index].0) {
                        field.premises.push(match kind {
                            ReadKind::Whole => format!(
                                "{}: таблица всего {target_name}; соединение по идентичности, когда факты перечисляет другая таблица",
                                part.name
                            ),
                            ReadKind::Optional => format!(
                                "{}: левое соединение; строки может не быть (optional), её колонки — NULL",
                                part.name
                            ),
                            _ => format!(
                                "{}: левое соединение; вне части {} = null по фильтру",
                                part.name, field.subject
                            ),
                        });
                    }
                    fields.push((field, implementation));
                }
            }
            reads.push(DerivedRead {
                source: part.name.clone(),
                binding: part.binding.clone(),
                kind,
                population: derived.population,
                fields,
            });
        }
        Ok(Derived {
            identity: identity.to_vec(),
            reads,
            parts: vec![],
            discriminator: None,
        })
    }

    /// Outside a part, a property is null if the filter covers its
    /// defined facts or even its entire applicability (including nulls).
    fn null_outside(
        &self,
        target_domain: &crate::semantic_plan::domains::Domain,
        part: &Part,
        property: &CellId,
    ) -> Result<bool> {
        let store = &crate::context::current().store;
        let mut read_fetch = store.fetch();
        let Some(predicate) = target_filter(target_domain, part)? else {
            return Ok(false);
        };
        let wanted = term(property, &mut read_fetch)?;
        if matches!(
            term(&predicate, &mut read_fetch)?,
            crate::semantic_plan::subject::Term::Presence { value, absent: false } if *value == wanted
        ) {
            return Ok(true);
        }
        // Never follow a relation to another fact or strip a membership guard.
        let crate::semantic_plan::subject::Term::Leaf(field) = wanted else {
            return Ok(false);
        };
        let Some(when) = store.cell(&field).and_then(|cell| cell.formula.source_when()) else {
            return Ok(false);
        };
        cell_evaluator()?.condition_covers(predicate, when, &mut read_fetch)
    }

    /// The filter of a part, rendered over its fact.
    fn part_condition(&self, part: &Part) -> Result<String> {
        let store = &crate::context::current().store;
        let mut read_fetch = store.fetch();
        let mut names = |cell: &CellId| metric_name(store, cell);
        let mut conditions = Vec::new();
        let mut cell = part.domain;
        while let Some((receiver, predicate)) = filter_of(store, &cell)? {
            let predicate = term(&predicate, &mut read_fetch)?;
            let mut deriver = Deriver {
                columns: &[],
                fetch: &mut read_fetch,
                names: &mut names,
            };
            conditions.insert(0, deriver.render(&predicate)?);
            cell = receiver;
        }
        Ok(conditions.join(" и "))
    }

    /// Derives every promised property from one table storing `part`: the
    /// target itself or a part of it. Its population is the read filtered by
    /// the row condition, derived from the stored set's filter or given by
    /// `t:with_inverse` (rule 7).
    fn derive_part(
        &self,
        target_name: &str,
        promised: &[PromisedProperty],
        part: &Part,
    ) -> Result<PartDerived> {
        let store = &crate::context::current().store;
        let subject = |field: &str| format!("{target_name}.{field}");
        let source_name = &part.name;
        let selection = part.source.selection.cell(store)?;
        let members = columns(store, &selection)?;
        let row = part.source.row.as_ref().map(|row| row.cell(store)).transpose()?;
        let slots = crate::storage::bindings::row_slots(store, &part.source)?
            .into_iter()
            .collect::<BTreeMap<_, _>>();
        let mut read_fetch = store.fetch();
        let stored = stored_columns(store, &members, &slots, &mut read_fetch)?;
        let read = complete(CellFormula {
            operation: Operation::ImplementationRead(part.binding.clone()),
            inputs: vec![CellInput::Cell(part.domain)],
        })?;
        let mut names = |cell: &CellId| metric_name(store, cell);
        let determined = Deriver {
            columns: &stored,
            fetch: &mut read_fetch,
            names: &mut names,
        }.unfold()?;
        // Rule 7: the condition on rows, explicit or derived from the filters
        // of the stored set over its stored columns; a chain of filters is
        // their conjunction. It is evaluated on the physical values of the
        // row: the types the stored set narrows hold only on rows that pass
        // it, so it never reads them (semantics §5.4.1).
        let (conditions, explicit) = row_conditions(store, &part.source, &part.domain)?;
        let mut build = RecipeBuild {
            graph: self,
            read,
            selection,
            before_row_condition: !conditions.is_empty(),
            row,
            slots,
            substituted: BTreeMap::new(),
        };
        let mut population = read;
        let mut row_premise = None;
        for condition in conditions {
            let mut deriver = Deriver {
                columns: &stored,
                fetch: &mut read_fetch,
                names: &mut names,
            };
            match deriver.rewrite(&condition, &mut build, &determined)? {
                Some(rewritten) => {
                    population = complete(CellFormula {
                        operation: Operation::Call {
                            method: crate::storage::cell_operation::Method::Filter,
                            arguments: vec![crate::storage::cell_operation::Argument::Input(1)],
                        },
                        inputs: vec![CellInput::Cell(population), CellInput::Cell(rewritten)],
                    })?;
                    row_premise = Some(match explicit {
                        true => format!("{source_name}: строки заданы with_inverse"),
                        false => {
                            format!("{source_name}: строки выведены из фильтра хранимого множества")
                        }
                    });
                }
                None if explicit => {
                    return Err(format!(
                        "{source_name}: условие with_inverse должно читать только колонки таблицы"
                    )
                    .into())
                }
                // A filter that the stored columns do not express selects no
                // rows: every row of the table is then a fact of its set by
                // the author's declaration (semantics §5.4.1, rule 7), and
                // the data check of the table holds every row to the
                // reader's promises.
                None => {}
            }
        }
        if build.before_row_condition {
            // The same expression can now use promises valid only on facts.
            build.before_row_condition = false;
            build.substituted.clear();
        }
        let mut fields = Vec::new();
        let mut evaluator = cell_evaluator()?;
        let constraints = evaluator.filter_constraints(&part.domain, &mut read_fetch)?;
        let null =
            crate::semantic_plan::Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
        for property in promised {
            let PromisedProperty {
                name,
                cell,
                term: requested,
                domain,
                result,
                projection,
            } = property;
            let result = evaluator.apply_filter_constraints(
                *cell, requested, result.clone(), &constraints, &mut read_fetch,
            )?;
            // A constructed key (e.g. id and revision) carries the
            // restrictions of its inputs even when the filter did not
            // explicitly construct that tuple.
            let result = if constraints.has_type_bounds()
                && matches!(requested, crate::semantic_plan::subject::Term::Tuple(_))
            {
                constraints.key_range(requested, result)?
            } else {
                result
            };
            let mut role = None;
            if let (Some(path), Some(domain)) = (projection, domain) {
                for (column, member) in &members {
                    if crate::storage::bindings::row_key::projection(
                        domain,
                        member,
                        &null,
                        &mut read_fetch,
                    )?
                    .is_some_and(|stored| &stored == path)
                    {
                        role = Some(column.clone());
                        break;
                    }
                }
            }
            let mut deriver = Deriver {
                columns: &stored,
                fetch: &mut read_fetch,
                names: &mut names,
            };
            let derivations = match role {
                Some(column) => Ok(vec![(crate::recoverability::Recipe::Column { column }, vec![])]),
                None => deriver.derive_on_part(
                    &subject(name), requested, &property.result, &result, &determined,
                )?,
            };
            let recipes = match derivations {
                Ok(recipes) => recipes,
                Err(error) => {
                    fields.push(Err(error));
                    continue;
                }
            };
            // A direct equation already stores the logical value, including
            // NULL outside the condition. For computed recoveries apply the
            // guard on these same rows.
            // A proved non-null result on the part already implies when.
            let condition = match requested {
                crate::semantic_plan::subject::Term::Leaf(id)
                    if recipes.iter().any(|(recipe, _)| {
                        !matches!(recipe, crate::recoverability::Recipe::Column { .. })
                    }) && result != null && !result.disjoint(&null)? =>
                {
                    store.cell(id).and_then(|cell| cell.formula.source_when())
                }
                _ => None,
            };
            // If P lives on another table, the proven inverse still recovers
            // the entire logical value (including NULL) from its equation.
            // Applying P locally must not require another physical read.
            let guard = match condition {
                Some(predicate) => deriver.rewrite(&predicate, &mut build, &determined)?,
                None => None,
            };
            let mut variants = Vec::new();
            let mut seen = BTreeSet::new();
            for (recipe, mut premises) in recipes {
                let mut used = Vec::new();
                recipe.columns(&mut used);
                let mut keys = Vec::new();
                recipe.keys(&mut keys);
                if let Some(premise) = &row_premise {
                    premises.push(premise.clone());
                }
                let mut field = FieldDerivation {
                    field: name.clone(),
                    subject: subject(name),
                    rule: recipe.rule().into(),
                    source: Some(source_name.clone()),
                    columns: used,
                    premises,
                    keys: keys.iter().map(|key| metric_name(store, key)).collect::<Result<_>>()?,
                    cell: None,
                };
                let implementation = crate::recoverability::implementation(
                    &recipe, &mut build, &mut read_fetch,
                )?;
                let implementation = match guard {
                    Some(condition) if !matches!(recipe, crate::recoverability::Recipe::Column { .. }) => {
                        build.conditional(condition, implementation, &mut field.columns)?
                    }
                    _ => implementation,
                };
                if seen.insert(implementation) {
                    variants.push((field, implementation));
                }
            }
            if variants.is_empty() {
                return Err(CoreError::Internal("empty successful field derivation".into()));
            }
            fields.push(Ok(variants));
        }
        Ok(PartDerived { population, fields })
    }

    /// The formulas a table of the whole set (or an `optional` one) supplies
    /// beyond its promised properties (semantics §5.4.2, item 3): each
    /// binding whose formula is computed, read directly (rule 1), and the
    /// computed fact or tuple a slot decodes (rules 4 and 2: `buyer.manager`
    /// from a stored `buyer.manager.id`). Rule 1 selects one equivalent
    /// copy of a slot. Distinct inverse paths remain alternatives.
    pub(super) fn derive_stored(&self, binding: &str) -> Result<Vec<DerivedStored>> {
        let store = &crate::context::current().store;
        let Some(physical) = store.checked_physical_binding(binding)? else {
            return Ok(vec![]);
        };
        let Contract::Representation(source) = physical.contract else {
            return Ok(vec![]);
        };
        let domain = source.domain.cell(store)?;
        let selection = source.selection.cell(store)?;
        let members = columns(store, &selection)?.into_iter().collect::<BTreeMap<_, _>>();
        let row = source.row.as_ref().map(|row| row.cell(store)).transpose()?;
        let slots = crate::storage::bindings::row_slots(store, &source)?
            .into_iter()
            .collect::<BTreeMap<_, _>>();
        let mut fetch = store.fetch();
        let listed = members.iter().map(|(name, cell)| (name.clone(), *cell)).collect::<Vec<_>>();
        let stored = stored_columns(store, &listed, &slots, &mut fetch)?;
        let read = complete(CellFormula {
            operation: Operation::ImplementationRead(binding.to_owned()),
            inputs: vec![CellInput::Cell(domain)],
        })?;
        let mut build = RecipeBuild {
            graph: self,
            read,
            selection,
            before_row_condition: false,
            row,
            slots,
            substituted: BTreeMap::new(),
        };
        let base_property = |term: &crate::semantic_plan::subject::Term| -> Result<bool> {
            Ok(match term {
                crate::semantic_plan::subject::Term::Leaf(leaf) => matches!(
                    store.formula(leaf)?.map(|formula| formula.operation),
                    Some(Operation::SourceField { .. })
                ),
                _ => false,
            })
        };
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        // Rule 1: the slot stores the formula itself.
        for column in &stored {
            let cell = members[&column.name];
            if base_property(&column.term)? {
                continue;
            }
            // Even a reference key is a stored composition when the
            // reference itself cannot be decoded. The caller excludes
            // slots already used to implement a recovered reference.
            let key = crate::semantic_plan::values::stored_key(cell, &mut fetch)?;
            // A base property is read by its recipes, never as a stored formula:
            // the slot of `price:with_inverse(f)` stores price only through f.
            if matches!(store.formula(&key)?.map(|formula| formula.operation), Some(Operation::SourceField { .. })) {
                continue;
            }
            if !matches!(fetch.read(&key)?.1.value, crate::semantic_plan::values::Value::Metric(_)) {
                continue;
            }
            if !seen.insert(key) {
                continue;
            }
            let recipe = crate::recoverability::Recipe::Column { column: column.name.clone() };
            out.push(DerivedStored {
                formula: key,
                slot: column.name.clone(),
                rule: recipe.rule().into(),
                implementation: crate::recoverability::implementation(&recipe, &mut build, &mut fetch)?,
                decoded: false,
            });
        }
        // Rules 4 and 2: the computed fact a stored key identifies, the
        // computed tuple a stored role belongs to.
        let mut names = |cell: &CellId| metric_name(store, cell);
        let determined = Deriver { columns: &stored, fetch: &mut fetch, names: &mut names }.unfold()?;
        // A directly stored parent and an inverse through another slot
        // are independent ways to supply the same computed fact.
        let mut parents = BTreeSet::new();
        let mut implementations = out.iter()
            .map(|entry| (entry.formula, entry.implementation))
            .collect::<BTreeSet<_>>();
        for column in &stored {
            let key = crate::semantic_plan::values::stored_key(members[&column.name], &mut fetch)?;
            let Some(parent) = decoded_parent(&key, &mut fetch)? else {
                continue;
            };
            let parent_term = term(&parent, &mut fetch)?;
            if base_property(&parent_term)? {
                continue;
            }
            let parent_key = crate::semantic_plan::values::stored_key(parent, &mut fetch)?;
            let StaticType::Metric(dtype) = fetch.read(&parent_key)?.1.r#type else {
                continue;
            };
            if !parents.insert(parent_key) {
                continue;
            }
            let mut names = |cell: &CellId| metric_name(store, cell);
            let derivations = Deriver { columns: &stored, fetch: &mut fetch, names: &mut names }
                .derive_all(&column.name, &parent_term, &dtype.result, &determined)?;
            let Ok(recipes) = derivations else { continue };
            for (recipe, _) in recipes {
                let mut used = Vec::new();
                recipe.columns(&mut used);
                let Some(slot) = used.into_iter().next() else { continue };
                let implementation = crate::recoverability::implementation(&recipe, &mut build, &mut fetch)?;
                if implementations.insert((parent_key, implementation)) {
                    out.push(DerivedStored {
                        formula: parent_key,
                        slot,
                        rule: recipe.rule().into(),
                        implementation,
                        decoded: true,
                    });
                }
            }
        }
        Ok(out)
    }

    fn read_column(&self, read: CellId, selection: CellId, row: Option<CellId>, column: &str) -> Result<CellId> {
        // The physical type of a column of `t:row` is its declared type.
        let mut inputs = vec![CellInput::Cell(read), CellInput::Cell(selection)];
        inputs.extend(row.map(CellInput::Cell));
        let stored = complete(CellFormula {
            operation: Operation::ImplementationColumn(column.into()),
            inputs,
        })?;
        // The stored column read as a member of the read population.
        complete(CellFormula {
            operation: Operation::Member(Member {
                name: Some(column.into()),
                ..Default::default()
            }),
            inputs: vec![CellInput::Cell(read), CellInput::Cell(stored)],
        })
    }
}

/// Implementation cells of a recipe over the read of the representing
/// source (crate::recoverability::implementation).
struct RecipeBuild<'g> {
    graph: &'g Graph,
    read: CellId,
    selection: CellId,
    /// The row condition decides *which* physical rows are facts. It reads
    /// a column with its type declared by `t:row` (trusted for the whole
    /// table), otherwise with its nullable physical carrier; never with a
    /// type the condition itself narrows (semantics §3.2, order, item 4).
    before_row_condition: bool,
    /// The `row.COL` cells of `t:row`.
    row: Option<CellId>,
    /// The expressions of the full bindings by slot label.
    slots: BTreeMap<String, CellId>,
    /// Cells of those expressions over the read, by expression cell.
    substituted: BTreeMap<CellId, CellId>,
}

impl RecipeBuild<'_> {
    /// Preserve the field's population. A failed or unknown condition gives
    /// a missing value, never a row filter. Record the guard's inputs in
    /// explanations as well as in the actual implementation graph.
    fn conditional(&mut self, predicate: CellId, value: CellId, columns: &mut Vec<String>) -> Result<CellId> {
        let store = &crate::context::current().store;
        let mut pending = vec![predicate];
        let mut seen = BTreeSet::new();
        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            let cell = store.require_cell(&id)?;
            match &cell.formula.operation {
                Operation::ImplementationColumn(name) | Operation::ImplementationSlot(name) => {
                    if !columns.contains(name) {
                        columns.push(name.clone());
                    }
                }
                _ => pending.extend(crate::storage::bindings::recipe_inputs(&cell).1),
            }
        }
        let null = self.null()?;
        complete(CellFormula {
            operation: Operation::Case,
            inputs: [self.read, predicate, value, null].into_iter().map(CellInput::Cell).collect(),
        })
    }

    fn null(&mut self) -> Result<CellId> {
        crate::recoverability::Build::literal(self, &Datum::Null)
    }

    /// The physical column `name` of the read with the type `dtype`.
    fn typed_column(&mut self, name: &str, dtype: &crate::semantic_plan::Type) -> Result<CellId> {
        let dtype = super::type_cell_for(dtype, &mut complete)?;
        let raw = complete(CellFormula {
            operation: Operation::RowColumn(name.into()),
            inputs: vec![CellInput::Cell(self.read), CellInput::Cell(dtype)],
        })?;
        let row = complete(CellFormula {
            operation: Operation::Composition(vec![name.into()]),
            inputs: vec![CellInput::Cell(raw)],
        })?;
        self.graph.read_column(self.read, self.selection, Some(row), name)
    }
}

/// Substitute a physical expression once per input DAG. The caller supplies
/// the read's column cells, including their (possibly widened) types. The
/// slot's promised type and any optional presence guard belong to its caller.
pub(crate) trait RowExpression: crate::recoverability::Build {
    fn substitutions(&mut self) -> &mut BTreeMap<CellId, CellId>;
    fn physical_column(&mut self, name: &str) -> Result<CellId>;

    fn over_read(&mut self, store: &crate::storage::Store, cell: CellId) -> Result<CellId> {
        if let Some(&known) = self.substitutions().get(&cell) {
            return Ok(known);
        }
        let mut formula = store.formula(&cell)?
            .ok_or_else(|| CoreError::Internal("expression cell without a formula".into()))?;
        let result = match &formula.operation {
            Operation::RowColumn(name) => self.physical_column(name)?,
            _ => {
                for (index, input) in formula.inputs.iter_mut().enumerate() {
                    if index == 0 && matches!(formula.operation, Operation::Case) {
                        *input = CellInput::Cell(self.read());
                    } else if let CellInput::Cell(id) = input {
                        *id = self.over_read(store, *id)?;
                    }
                }
                self.complete(formula)?
            }
        };
        self.substitutions().insert(cell, result);
        Ok(result)
    }
}

impl RowExpression for RecipeBuild<'_> {
    fn substitutions(&mut self) -> &mut BTreeMap<CellId, CellId> {
        &mut self.substituted
    }

    fn physical_column(&mut self, name: &str) -> Result<CellId> {
        let column = self.graph.read_column(self.read, self.selection, self.row, name)?;
        if !self.before_row_condition {
            return Ok(column);
        }
        let store = &crate::context::current().store;
        if let Some(row) = self.row {
            if let crate::semantic_plan::values::Value::Composition { members, .. } = &store.require_result(&row)?.value {
                if members.iter().any(|(column, _)| column == name) {
                    return Ok(column);
                }
            }
        }
        // Without a declaration the condition reads the nullable physical
        // carrier. In particular membership in a promised singleton must
        // still inspect this row.
        let result = store.require_result(&column)?;
        let declared = crate::semantic_plan::evaluation::set_type(&result)?;
        let Some(carrier) = crate::scalar::row_carrier(&declared)? else {
            return Ok(column);
        };
        // Reuse a column that already has the full nullable carrier. In
        // particular a nullable integer needs no synthetic row or second
        // member; a singleton still needs its wider type before filtering.
        if declared.subtype(&carrier)? && carrier.subtype(&declared)? {
            return Ok(column);
        }
        self.typed_column(name, &carrier)
    }
}

/// A formula a table supplies beyond the promised properties: its key
/// (`semantic_plan::values::stored_key`), the slot it is read from, the
/// rule and the implementation cell over the read.
pub(super) struct DerivedStored {
    pub formula: CellId,
    pub slot: String,
    pub rule: String,
    pub implementation: CellId,
    /// Decoded from the slot (rules 4 and 2) rather than read directly.
    pub decoded: bool,
}

/// The stored columns of a table for the deriver. Of several slots storing
/// one formula the first is read: a column before an expression, then by
/// name or label (semantics §5.4.1, rule 1), never by declaration order.
pub(crate) fn stored_columns(
    store: &crate::storage::Store,
    members: &[(String, CellId)],
    slots: &BTreeMap<String, CellId>,
    fetch: &mut dyn crate::storage::ReadCells,
) -> Result<Vec<StoredColumn>> {
    let mut stored = Vec::new();
    for (name, cell) in members {
        stored.push(StoredColumn {
            name: name.clone(),
            physical: name.clone(),
            term: term(cell, fetch)?,
        });
    }
    let mut expression = BTreeSet::new();
    for (label, cell) in slots {
        if !matches!(store.formula(cell)?.map(|formula| formula.operation), Some(Operation::RowColumn(_))) {
            expression.insert(label.clone());
        }
    }
    stored.sort_by(|a, b| (expression.contains(&a.name), &a.name).cmp(&(expression.contains(&b.name), &b.name)));
    Ok(stored)
}

/// The computed value a stored formula decodes to: the fact whose key it
/// applies (`buyer.manager` of `buyer.manager.id`, rule 4) or the tuple
/// whose role it projects (rule 2).
fn decoded_parent(
    key: &CellId,
    fetch: &mut dyn crate::storage::ReadCells,
) -> Result<Option<CellId>> {
    use crate::semantic_plan::values::Value;
    let (formula, value) = fetch.read(key)?;
    let parent = match (&formula.operation, &value.value) {
        (Operation::Member(member), _) if member.projection => match formula.inputs.first() {
            Some(CellInput::Cell(parent)) => *parent,
            _ => return Ok(None),
        },
        (Operation::Member(_), _) => match crate::semantic_plan::subject::member_inputs(&formula, fetch)? {
            Some((receiver, _)) => receiver,
            None => return Ok(None),
        },
        (_, Value::Metric(plan)) => match &plan.expression {
            crate::semantic_plan::Expr::Apply { receiver, .. } => *receiver,
            _ => return Ok(None),
        },
        _ => return Ok(None),
    };
    Ok(matches!(fetch.read(&parent)?.1.value, Value::Metric(_)).then_some(parent))
}

/// The predicates of the chain `D:filter(a):filter(b)` of a stored set,
/// innermost first.
pub(crate) fn filter_chain(
    store: &crate::storage::Store,
    cell: &CellId,
) -> Result<(CellId, Vec<CellId>)> {
    let mut predicates = Vec::new();
    let mut cell = *cell;
    while let Some((receiver, predicate)) = filter_of(store, &cell)? {
        predicates.push(predicate);
        cell = receiver;
    }
    predicates.reverse();
    Ok((cell, predicates))
}

/// Rule 7 uses the publication's explicit inverse in place of (not in
/// addition to) inferred predicates. The latter may be unrepresentable.
pub(crate) fn row_conditions(
    store: &crate::storage::Store,
    source: &crate::storage::bindings::Representation,
    domain: &CellId,
) -> Result<(Vec<CellId>, bool)> {
    match source.row_inverse.as_slice() {
        [] => Ok((filter_chain(store, domain)?.1, false)),
        conditions => Ok((
            conditions.iter().map(|condition| condition.cell(store)).collect::<Result<_>>()?,
            true,
        )),
    }
}

impl crate::recoverability::Build for RecipeBuild<'_> {
    fn complete(&mut self, formula: CellFormula) -> Result<CellId> {
        complete(formula)
    }

    fn column(&mut self, column: &str) -> Result<CellId> {
        // One path for every slot (semantics §5.3): its expression over the
        // read, typed by its formula.
        let Some(expression) = self.slots.get(column).copied() else {
            return self.physical_column(column);
        };
        let store = &crate::context::current().store;
        let untyped_column = store
            .formula(&expression)?
            .is_some_and(|formula| matches!(formula.operation, Operation::RowColumn(_)) && formula.inputs.len() == 1);
        let mut value = self.over_read(store, expression)?;
        // A column the short form names without `t:row` has the formula's
        // type already; otherwise the slot types the value by its formula.
        if !self.before_row_condition && !untyped_column {
            value = complete(CellFormula {
                operation: Operation::ImplementationSlot(column.into()),
                inputs: [self.read, self.selection, value].into_iter().map(CellInput::Cell).collect(),
            })?;
        }
        Ok(value)
    }

    fn literal(&mut self, value: &Datum) -> Result<CellId> {
        use crate::lua_boundary::LuaDatum;
        let mut syntax = ScalarSyntax::null();
        syntax.value = match value {
            Datum::Null => LuaDatum::Null,
            Datum::Boolean(value) => LuaDatum::Boolean(*value),
            Datum::Integer(value) => LuaDatum::Integer(*value),
            Datum::Unsigned(value) => LuaDatum::Unsigned(*value),
            Datum::Number(value) => LuaDatum::Number(*value),
            Datum::String(value) => LuaDatum::String(value.clone()),
            Datum::List(_) | Datum::Record(_) => return Err("literal must be a scalar".into()),
        };
        self.graph.literal_cell(&syntax, true)
    }

    fn read(&self) -> CellId {
        self.read
    }

    fn restrict(&mut self, key: CellId, base: &crate::semantic_plan::Type) -> Result<CellId> {
        let store = &crate::context::current().store;
        let declared = store.physical_declared_metric(&key)?;
        let name = match store.formula(&declared)?.map(|formula| formula.operation) {
            Some(Operation::SourceField { key, .. }) => key.name,
            _ => return Err("a restricted key must be a declared property".into()),
        };
        let receiver = super::cell_build::type_cell_for(base, &mut complete)?;
        complete(CellFormula {
            operation: Operation::Member(Member {
                name: Some(name),
                ..Default::default()
            }),
            inputs: vec![CellInput::Cell(receiver), CellInput::Cell(key)],
        })
    }
}

/// A filter over the target with a predicate defined on the target.
/// A read of `M.v` on a subset M can name the same logical property as
/// `D.v`, but a filter using it may lose facts of D outside M.
fn target_filter(
    target: &crate::semantic_plan::domains::Domain,
    part: &Part,
) -> Result<Option<CellId>> {
    let store = &crate::context::current().store;
    let Some((receiver, predicate)) = filter_of(store, &part.domain)? else {
        return Ok(None);
    };
    let Some(receiver) = store.cell_dimension_domain(&receiver)? else {
        return Ok(None);
    };
    if !target.equivalent(&receiver)? {
        return Ok(None);
    }
    let Some(domain) = crate::semantic_plan::domains::Domain::metric_cell(
        &predicate, &mut store.fetch(),
    )? else {
        return Ok(None);
    };
    Ok(domain.covers(target)?.then_some(predicate))
}

/// The parent and predicate used to assemble recovery operations.
pub(super) fn filter_of(store: &crate::storage::Store, cell: &CellId) -> Result<Option<(CellId, CellId)>> {
    let mut fetch = store.fetch();
    let formula = fetch.cell(cell)?.formula.clone();
    crate::semantic_plan::subject::filter_inputs(formula, &mut fetch)
}
