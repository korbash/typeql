//! Derived recovery fields (semantics §5.4.1, architecture §3.10
//! `field_derivations`). Recipes become implementation cells over the read of
//! the selected source that represents the target; logical cells and types do
//! not change.
use super::*;
use crate::lua_boundary::ScalarSyntax;
use crate::recoverability::{term, Deriver, StoredColumn};
use crate::semantic_plan::values::StaticType;
use crate::storage::bindings::{columns, Contract, FieldDerivation, RecoveryDiscriminator};
use crate::storage::cell_operation::{Datum, Member};
use crate::storage::CellInput;
use crate::storage::ReadCells;

pub(super) struct Derived {
    /// The read of the selected table that represents the target.
    pub population: CellId,
    /// The promised properties read with the population, in view order,
    /// with their implementation cells.
    pub fields: Vec<(FieldDerivation, CellId)>,
    /// Other tables of the set joined by identity, each with the identity
    /// and the properties it alone stores.
    pub joins: Vec<DerivedJoin>,
    pub parts: Vec<DerivedPart>,
    pub discriminator: Option<RecoveryDiscriminator>,
}

pub(super) struct DerivedPart {
    pub population: CellId,
    pub binding: String,
    pub literals: Vec<crate::datum::Datum>,
    pub bound: Option<crate::semantic_plan::Type>,
}

/// A table of the set joined by identity (reverse-sources.md «Несколько
/// таблиц одного множества»).
pub(super) struct DerivedJoin {
    pub source: String,
    pub binding: String,
    pub inner: bool,
    pub population: CellId,
    pub fields: Vec<(FieldDerivation, CellId)>,
}

impl Derived {
    /// Every derived property with its implementation, wherever it is read.
    pub fn all_fields(&self) -> impl Iterator<Item = &(FieldDerivation, CellId)> {
        self.fields
            .iter()
            .chain(self.joins.iter().flat_map(|join| join.fields.iter()))
    }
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
            format!("{}.{name}", dtype.domain.presentation()?)
        }
        _ => "значение".into(),
    })
}

/// One selected table that stores the target or a part of it.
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
    term: crate::recoverability::Term,
    domain: Option<crate::semantic_plan::Type>,
    result: crate::semantic_plan::Type,
    projection: Option<Vec<String>>,
}

struct PartDerived {
    population: CellId,
    fields: Vec<std::result::Result<(FieldDerivation, CellId), String>>,
}

impl PartDerived {
    /// Every property, or all the missing premises together.
    fn complete(self) -> Result<(CellId, Vec<(FieldDerivation, CellId)>)> {
        let mut fields = Vec::new();
        let mut errors = Vec::new();
        for field in self.fields {
            match field {
                Ok(field) => fields.push(field),
                Err(error) => errors.push(error),
            }
        }
        if !errors.is_empty() {
            return Err(errors.join("\n").into());
        }
        Ok((self.population, fields))
    }
}

/// The message of a property no column of a table stores.
const NO_COLUMN: &str =
    "ни одна колонка выбранных таблиц не хранит это свойство; добавьте колонку с его формулой";

impl Graph {
    /// Derives every promised property of `target` from the tables of its
    /// `from` (`sources`: `namespace.name` to binding key). Errors name the
    /// property and the missing premise; they are reported together.
    /// `identity` names the identifying fields: every table of the set
    /// stores them.
    ///
    /// `from` lists only tables of the target or of its parts. Tables of the
    /// whole target are joined by identity; a table of a filtered part is
    /// joined to them on the left. Without a table of the whole target the
    /// parts assemble it (rule 7): their stored sets must be proven pairwise
    /// disjoint and covering. The choice is never made by order.
    pub(super) fn derive_recovery(
        &self,
        target: &CellId,
        target_fields: &[(String, CellId)],
        identity: &[String],
        sources: &BTreeMap<String, String>,
    ) -> Result<Derived> {
        let store = &crate::context::current().store;
        let StaticType::Set(target_type) = store.require_result(target)?.r#type else {
            return Err("from target must be a dimension".into());
        };
        let target_name = target_type.presentation()?;
        let target_domain = store
            .cell_dimension_domain(target)?
            .ok_or("from target must be a dimension")?;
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
            if part.source.optional && !target_domain.equivalent(&candidate)? {
                // A table of the whole set whose row a fact may lack
                // contradicts a table of a subset: outside it there is no
                // property (semantics §5.3).
                return Err(format!(
                    "{name}: optional = true — таблица всего {target_name}, в которой у факта может не быть строки; у таблицы над подмножеством вне него свойства нет, это противоречит optional"
                )
                .into());
            }
            if target_domain.equivalent(&candidate)? && part.source.optional {
                optional.push(part);
            } else if target_domain.equivalent(&candidate)? {
                whole.push(part);
            } else if target_domain.covers(&candidate)? {
                parts.push(part);
                domains.push(candidate);
            } else {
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
        let names = |parts: &[Part]| {
            parts
                .iter()
                .map(|part| part.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        // An optional table does not list the facts: some table must.
        if whole.is_empty() && !optional.is_empty() {
            return Err(format!(
                "{target_name}: таблица optional ({}) не перечисляет факты {target_name}; from нужна таблица, хранящая всё {target_name}",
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
                    term: term(cell, &mut read_fetch)?,
                    domain,
                    result,
                    projection,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        if !whole.is_empty() {
            return self.derive_joined(
                &target_name,
                &target_domain,
                target_fields,
                &promised,
                identity,
                whole,
                parts,
                optional,
            );
        }
        // Rule 7 only proves a partition from filters of the target itself.
        let mut tests = Vec::new();
        for part in &parts {
            let mut proof = None;
            if let Some((receiver, test)) =
                crate::semantic_plan::evaluation::Evaluator::filter_test(
                    part.domain,
                    &mut read_fetch,
                )?
            {
                if receiver == *target
                    || store
                        .cell_dimension_domain(&receiver)?
                        .map(|receiver| target_domain.equivalent(&receiver))
                        .transpose()?
                        .unwrap_or(false)
                {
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
                use crate::recoverability::Term;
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
        let mut derived = Vec::new();
        let mut errors = Vec::new();
        for part in &parts {
            match self
                .derive_part(&target_name, &promised, part, None)
                .and_then(PartDerived::complete)
            {
                Ok(part) => derived.push(part),
                Err(error) => errors.push(error.to_string()),
            }
        }
        if !errors.is_empty() {
            return Err(errors.join("\n").into());
        }
        let population = complete(CellFormula {
            operation: Operation::OneOf,
            inputs: derived
                .iter()
                .map(|(population, _)| CellInput::Cell(*population))
                .collect(),
        })?;
        let mut fields = Vec::new();
        for (index, (name, _)) in target_fields.iter().enumerate() {
            let mut inputs = vec![CellInput::Cell(population)];
            let mut explanation = FieldDerivation {
                field: name.clone(),
                subject: format!("{target_name}.{name}"),
                rule: "parts".into(),
                source: Some(names(&parts)),
                columns: vec![],
                premises: vec![premise.clone()],
                keys: vec![],
                cell: None,
            };
            for (part_population, part_fields) in &derived {
                let (field, implementation) = &part_fields[index];
                let condition = complete(CellFormula {
                    operation: Operation::Call {
                        method: crate::storage::cell_operation::Method::Is,
                        arguments: vec![crate::storage::cell_operation::Argument::Dimension(1)],
                    },
                    inputs: vec![
                        CellInput::Cell(population),
                        CellInput::Cell(*part_population),
                    ],
                })?;
                inputs.push(CellInput::Cell(condition));
                inputs.push(CellInput::Cell(*implementation));
                let source = field.source.clone().unwrap_or_default();
                for column in &field.columns {
                    let column = format!("{source}.{column}");
                    if !explanation.columns.contains(&column) {
                        explanation.columns.push(column);
                    }
                }
                explanation
                    .premises
                    .push(format!("{source}: {}", field.rule));
                for premise in &field.premises {
                    if !explanation.premises.contains(premise) {
                        explanation.premises.push(premise.clone());
                    }
                }
                for key in &field.keys {
                    if !explanation.keys.contains(key) {
                        explanation.keys.push(key.clone());
                    }
                }
            }
            let null = RecipeBuild {
                graph: self,
                read: population,
                selection: population,
                row: None,
                slots: BTreeMap::new(),
                substituted: BTreeMap::new(),
                present: None,
            }
            .null()?;
            inputs.push(CellInput::Cell(null));
            let implementation = complete(CellFormula {
                operation: Operation::Case,
                inputs,
            })?;
            fields.push((explanation, implementation));
        }
        Ok(Derived {
            population,
            fields,
            joins: vec![],
            discriminator,
            parts: parts
                .into_iter()
                .zip(derived)
                .zip(literals)
                .zip(tests)
                .map(|(((part, (population, _)), literal), test)| DerivedPart {
                    population,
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

    /// Tables of the whole target joined by identity, and tables of its
    /// filtered parts joined on the left. Every table stores the identity;
    /// any other property is stored by exactly one table. Outside a part
    /// the value of its property must follow from the part's filter.
    #[allow(clippy::too_many_arguments)]
    fn derive_joined(
        &self,
        target_name: &str,
        target_domain: &crate::semantic_plan::domains::Domain,
        target_fields: &[(String, CellId)],
        promised: &[PromisedProperty],
        identity: &[String],
        whole: Vec<Part>,
        parts: Vec<Part>,
        optional: Vec<Part>,
    ) -> Result<Derived> {
        let tables = whole.iter().chain(&parts).chain(&optional).collect::<Vec<_>>();
        // A part table (D:filter) has no row outside its subset: its slots are
        // read where its row is present. An optional table has a row of NULL
        // columns where it is absent: its equations hold on it, no guard.
        let part_range = whole.len()..whole.len() + parts.len();
        let single = tables.len() == 1;
        let mut derived = Vec::new();
        for (index, table) in tables.iter().enumerate() {
            // A table of a part is joined on the left: its row may be absent.
            derived.push(self.derive_part(target_name, promised, table, part_range.contains(&index).then_some(identity))?);
        }
        if single {
            let (population, fields) = derived.pop().expect("one table").complete()?;
            return Ok(Derived {
                population,
                fields,
                joins: vec![],
                parts: vec![],
                discriminator: None,
            });
        }
        let mut errors = Vec::new();
        // The table that stores each property.
        let mut holder = vec![0usize; target_fields.len()];
        for (index, (name, cell)) in target_fields.iter().enumerate() {
            let subject = format!("{target_name}.{name}");
            let found = derived
                .iter()
                .enumerate()
                .filter(|(_, part)| part.fields[index].is_ok())
                .map(|(table, _)| table)
                .collect::<Vec<_>>();
            if identity.contains(name) {
                for (table, part) in tables.iter().zip(&derived) {
                    if part.fields[index].is_err() {
                        errors.push(format!(
                            "{subject}: таблица {} не хранит идентичность {target_name}",
                            table.name
                        ));
                    }
                }
                continue;
            }
            match found.as_slice() {
                [] => {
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
                [table] => {
                    let table = *table;
                    holder[index] = table;
                    if part_range.contains(&table) {
                        let part = tables[table];
                        if !self.null_outside(target_domain, part, cell)? {
                            let condition = self.part_condition(part)?;
                            errors.push(format!(
                                "{subject}: таблица {} хранит только факты {target_name}, где {condition}; для остальных фактов значение не следует из фильтра",
                                part.name
                            ));
                        }
                    }
                }
                many => {
                    let mut labels = many
                        .iter()
                        .map(|table| tables[*table].name.as_str())
                        .collect::<Vec<_>>();
                    labels.sort();
                    errors.push(format!(
                        "{subject}: свойство хранится в нескольких таблицах ({}); оставьте его в одной",
                        labels.join(", ")
                    ));
                }
            }
        }
        if !errors.is_empty() {
            return Err(errors.join("\n").into());
        }
        let primary = tables[0].name.clone();
        let mut assembled: Vec<(CellId, Vec<(FieldDerivation, CellId)>)> = Vec::new();
        for (table, part) in derived.into_iter().enumerate() {
            let mut fields = Vec::new();
            for (index, field) in part.fields.into_iter().enumerate() {
                let (name, _) = &target_fields[index];
                if !(identity.contains(name) || holder[index] == table) {
                    continue;
                }
                let (mut field, implementation) = field.map_err(CoreError::from)?;
                if table > 0 && !identity.contains(name) {
                    field.premises.push(if table < whole.len() {
                        format!(
                            "{}: соединение с {primary} по идентичности {target_name}",
                            tables[table].name
                        )
                    } else if !part_range.contains(&table) {
                        format!(
                            "{}: левое соединение; строки может не быть (optional), её колонки — NULL",
                            tables[table].name
                        )
                    } else {
                        format!(
                            "{}: левое соединение; вне части {} = null по фильтру",
                            tables[table].name, field.subject
                        )
                    });
                }
                fields.push((field, implementation));
            }
            assembled.push((part.population, fields));
        }
        let mut assembled = assembled.into_iter();
        let (population, fields) = assembled.next().expect("a table of the whole target");
        let mut joins = Vec::new();
        for (index, (population, fields)) in assembled.enumerate() {
            let table = tables[index + 1];
            if fields
                .iter()
                .all(|(field, _)| identity.contains(&field.field))
            {
                continue;
            }
            joins.push(DerivedJoin {
                source: table.name.clone(),
                binding: table.binding.clone(),
                inner: index + 1 < whole.len(),
                population,
                fields,
            });
        }
        Ok(Derived {
            population,
            fields,
            joins,
            parts: vec![],
            discriminator: None,
        })
    }

    /// Whether the filter of a part gives its property `null` outside it:
    /// the part is `target:filter(property:is_not(nil))`.
    fn null_outside(
        &self,
        target_domain: &crate::semantic_plan::domains::Domain,
        part: &Part,
        property: &CellId,
    ) -> Result<bool> {
        let store = &crate::context::current().store;
        let mut read_fetch = store.fetch();
        let Some((receiver, predicate)) = filter_of(store, &part.domain)? else {
            return Ok(false);
        };
        let Some(receiver) = store.cell_dimension_domain(&receiver)? else {
            return Ok(false);
        };
        if !target_domain.equivalent(&receiver)? {
            return Ok(false);
        }
        let wanted = term(property, &mut read_fetch)?;
        Ok(matches!(
            term(&predicate, &mut read_fetch)?,
            crate::recoverability::Term::Presence { value, absent: false } if *value == wanted
        ))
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
        joined_left: Option<&[String]>,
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
        let mut stored = Vec::new();
        for (name, cell) in &members {
            stored.push(StoredColumn {
                name: name.clone(),
                physical: name.clone(),
                term: term(cell, &mut read_fetch)?,
            });
        }
        // Of several slots storing one formula the first is read: a column
        // before an expression, then by name or label (semantics §5.4.1,
        // rule 1), never by declaration order.
        let mut expression = BTreeSet::new();
        for (label, cell) in &slots {
            if !matches!(store.formula(cell)?.map(|formula| formula.operation), Some(Operation::RowColumn(_))) {
                expression.insert(label.clone());
            }
        }
        stored.sort_by(|a, b| (expression.contains(&a.name), &a.name).cmp(&(expression.contains(&b.name), &b.name)));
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
        let mut build = RecipeBuild {
            graph: self,
            read,
            selection,
            row,
            slots,
            substituted: BTreeMap::new(),
            present: None,
        };
        // Rule 7: the condition on rows, explicit or derived from the filters
        // of the stored set over its stored columns; a chain of filters is
        // their conjunction.
        let (conditions, explicit) = match part.source.row_inverse.as_slice() {
            [] => (filter_chain(store, &part.domain)?, false),
            conditions => (
                conditions
                    .iter()
                    .map(|condition| condition.cell(store))
                    .collect::<Result<Vec<_>>>()?,
                true,
            ),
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
                None => {}
            }
        }
        // A part joined on the left may have no row for a fact: there a
        // slot whose expression computes a value without its columns
        // (`coalesce`) would still give one. Every other field of the part is
        // read where the recovered identity of the part is present, the
        // value the join itself matches; the identity's own slots are not.
        if let Some(identity) = joined_left {
            let mut witnesses = Vec::new();
            let mut exempt = BTreeSet::new();
            for property in promised.iter().filter(|property| identity.contains(&property.name)) {
                let mut deriver = Deriver { columns: &stored, fetch: &mut read_fetch, names: &mut names };
                if let Ok((recipe, _)) = deriver.derive(&subject(&property.name), &property.term, &property.result, &determined)? {
                    let implementation = crate::recoverability::implementation(&recipe, &mut build, &mut read_fetch)?;
                    let mut used = Vec::new();
                    recipe.columns(&mut used);
                    exempt.extend(used);
                    witnesses.push(implementation);
                }
            }
            if let Some(witness) = witnesses.first() {
                use crate::storage::cell_operation::{Argument, Method};
                let present = complete(CellFormula {
                    operation: Operation::Call { method: Method::IsNot, arguments: vec![Argument::Scalar(Datum::Null)] },
                    inputs: vec![CellInput::Cell(*witness)],
                })?;
                build.present = Some((present, exempt));
            }
        }
        let mut fields = Vec::new();
        let mut evaluator = cell_evaluator()?;
        let constraints = evaluator.filter_constraints(&part.domain, &mut read_fetch)?;
        let null =
            crate::semantic_plan::Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
        for property in promised {
            let PromisedProperty {
                name,
                term: requested,
                domain,
                result,
                projection,
            } = property;
            let result =
                evaluator.apply_filter_constraints(requested, result.clone(), &constraints)?;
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
            let derivation = match role {
                Some(column) => Ok((crate::recoverability::Recipe::Column { column }, vec![])),
                None => deriver.derive(&subject(name), requested, &result, &determined)?,
            };
            match derivation {
                Ok((recipe, mut premises)) => {
                    let implementation = crate::recoverability::implementation(
                        &recipe,
                        &mut build,
                        &mut read_fetch,
                    )?;
                    let mut used = Vec::new();
                    recipe.columns(&mut used);
                    let mut keys = Vec::new();
                    recipe.keys(&mut keys);
                    if let Some(premise) = &row_premise {
                        premises.push(premise.clone());
                    }
                    fields.push(Ok((
                        FieldDerivation {
                            field: name.clone(),
                            subject: subject(name),
                            rule: recipe.rule().into(),
                            source: Some(source_name.clone()),
                            columns: used,
                            premises,
                            keys: keys
                                .iter()
                                .map(|key| metric_name(store, key))
                                .collect::<Result<_>>()?,
                            cell: None,
                        },
                        implementation,
                    )));
                }
                Err(error) => fields.push(Err(error)),
            }
        }
        Ok(PartDerived { population, fields })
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
    /// The `row.COL` cells of `t:row`.
    row: Option<CellId>,
    /// The expressions of the full bindings by slot label.
    slots: BTreeMap<String, CellId>,
    /// Cells of those expressions over the read, by expression cell.
    substituted: BTreeMap<CellId, CellId>,
    /// For a part joined on the left: the condition that its row is present
    /// and the slots it does not guard (those of the identity).
    present: Option<(CellId, BTreeSet<String>)>,
}

impl RecipeBuild<'_> {
    fn null(&mut self) -> Result<CellId> {
        crate::recoverability::Build::literal(self, &Datum::Null)
    }

    /// The expression of a full binding over the read: each `row.COL` is the
    /// read column `COL`; the rest of the expression is kept (a slot is read
    /// as the value of its expression on the row).
    fn over_read(&mut self, cell: CellId) -> Result<CellId> {
        if let Some(known) = self.substituted.get(&cell) {
            return Ok(*known);
        }
        let store = &crate::context::current().store;
        let formula = store
            .formula(&cell)?
            .ok_or_else(|| CoreError::Internal("expression cell without a formula".into()))?;
        let result = match &formula.operation {
            Operation::RowColumn(name) => self.graph.read_column(self.read, self.selection, self.row, name)?,
            _ => {
                let mut inputs = Vec::with_capacity(formula.inputs.len());
                for (index, input) in formula.inputs.iter().enumerate() {
                    // The receiver of a `case` over the facts of the table is
                    // the read population.
                    if index == 0 && matches!(formula.operation, Operation::Case) {
                        inputs.push(CellInput::Cell(self.read));
                        continue;
                    }
                    inputs.push(match input {
                        CellInput::Cell(input) => CellInput::Cell(self.over_read(*input)?),
                        name => name.clone(),
                    });
                }
                complete(CellFormula { operation: formula.operation.clone(), inputs })?
            }
        };
        self.substituted.insert(cell, result);
        Ok(result)
    }
}

/// The predicates of the chain `D:filter(a):filter(b)` of a stored set,
/// innermost first.
fn filter_chain(store: &crate::storage::Store, cell: &CellId) -> Result<Vec<CellId>> {
    let mut predicates = Vec::new();
    let mut cell = *cell;
    while let Some((receiver, predicate)) = filter_of(store, &cell)? {
        predicates.push(predicate);
        cell = receiver;
    }
    predicates.reverse();
    Ok(predicates)
}

impl crate::recoverability::Build for RecipeBuild<'_> {
    fn complete(&mut self, formula: CellFormula) -> Result<CellId> {
        complete(formula)
    }

    fn column(&mut self, column: &str) -> Result<CellId> {
        // One path for every slot (semantics §5.3): its expression over the
        // read, guarded where the row may be absent, typed by its formula.
        let Some(expression) = self.slots.get(column).copied() else {
            return self.graph.read_column(self.read, self.selection, self.row, column);
        };
        let store = &crate::context::current().store;
        let untyped_column = store
            .formula(&expression)?
            .is_some_and(|formula| matches!(formula.operation, Operation::RowColumn(_)) && formula.inputs.len() == 1);
        let mut value = self.over_read(expression)?;
        // A column the short form names without `t:row` has the formula's
        // type already; otherwise the slot types the value by its formula.
        if !untyped_column {
            value = complete(CellFormula {
                operation: Operation::ImplementationSlot(column.into()),
                inputs: [self.read, self.selection, value].into_iter().map(CellInput::Cell).collect(),
            })?;
        }
        // The formula's promise is of facts of the part: outside its present
        // row the guard gives NULL whatever the promise says.
        if let Some((present, _)) = self.present.clone().filter(|(_, exempt)| !exempt.contains(column)) {
            let null = self.null()?;
            value = complete(CellFormula {
                operation: Operation::Case,
                inputs: [self.read, present, value, null].into_iter().map(CellInput::Cell).collect(),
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

/// The parent and predicate used to assemble recovery operations.
fn filter_of(store: &crate::storage::Store, cell: &CellId) -> Result<Option<(CellId, CellId)>> {
    let mut fetch = store.fetch();
    let formula = fetch.cell(cell)?.formula.clone();
    crate::semantic_plan::evaluation::Evaluator::filter_inputs(formula, &mut fetch)
}
