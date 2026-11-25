//! Derived recovery fields (semantics §5.4.1, architecture §3.10
//! `field_derivations`). Recipes become implementation cells over the read of
//! the selected source that represents the target; logical cells and types do
//! not change.
use super::*;
use crate::lua_boundary::ScalarSyntax;
use crate::recoverability::{term, Deriver, StoredColumn};
use crate::semantic_plan::values::StaticType;
use crate::storage::bindings::{columns, Contract, FieldDerivation};
use crate::storage::cell_operation::{Datum, Member};
use crate::storage::CellInput;

pub(super) struct Derived {
    /// The read of the selected table that represents the target.
    pub population: CellId,
    /// The promised properties read with the population, in view order,
    /// with their implementation cells.
    pub fields: Vec<(FieldDerivation, CellId)>,
    /// Other tables of the set joined by identity, each with the identity
    /// and the properties it alone stores.
    pub joins: Vec<DerivedJoin>,
}

/// A table of the set joined by identity (reverse-sources.md «Несколько
/// таблиц одного множества»).
pub(super) struct DerivedJoin {
    pub source: String,
    pub binding: String,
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

fn fetch(
    store: &crate::storage::Store,
) -> impl FnMut(&CellId) -> Result<(CellFormula, crate::semantic_plan::values::Completed)> + '_ {
    move |id: &CellId| {
        Ok((
            store
                .cell_formula(id)?
                .ok_or("missing recovered field formula")?,
            store.cell_result_required(id)?,
        ))
    }
}

/// `Base.metric` for a declared metric, the presentation for a dimension.
pub(crate) fn metric_name(store: &crate::storage::Store, cell: &CellId) -> Result<String> {
    let formula = store
        .cell_formula(cell)?
        .ok_or("missing metric formula for its name")?;
    let result = store.cell_result_required(cell)?;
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
        let StaticType::Set(target_type) = store.cell_result_required(target)?.r#type else {
            return Err("from target must be a dimension".into());
        };
        let target_name = target_type.presentation()?;
        let target_domain = store
            .cell_dimension_domain(target)?
            .ok_or("from target must be a dimension")?;
        let mut whole = Vec::new();
        let mut parts = Vec::new();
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
            if target_domain.equivalent(&candidate)? {
                whole.push(part);
            } else if target_domain.covers(&candidate)? {
                parts.push(part);
            } else {
                let stored = match store.cell_result_required(&part.domain)?.r#type {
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
        if whole.is_empty() && parts.is_empty() {
            return Err(format!(
                "{target_name}: ни одна выбранная таблица не хранит {target_name}"
            )
            .into());
        }
        if !whole.is_empty() {
            return self.derive_joined(
                &target_name,
                &target_domain,
                target_fields,
                identity,
                whole,
                parts,
            );
        }
        // Rule 7: parts must be proven pairwise disjoint and covering. A part
        // proves a literal partition only as a filter of the target itself.
        let mut read_fetch = fetch(store);
        let mut literal = Vec::new();
        for part in &parts {
            let found = crate::recoverability::literal_part(&part.domain, &mut read_fetch)?;
            let found = match found {
                Some(found) => store
                    .cell_dimension_domain(&found.receiver)?
                    .map(|receiver| target_domain.equivalent(&receiver))
                    .transpose()?
                    .unwrap_or(false)
                    .then_some(found),
                None => None,
            };
            literal.push(found);
        }
        let mut domains = Vec::new();
        for part in &parts {
            domains.push(
                store
                    .cell_dimension_domain(&part.domain)?
                    .ok_or("stored set must be a dimension")?,
            );
        }
        for left in 0..parts.len() {
            for right in left + 1..parts.len() {
                let by_literals = match (&literal[left], &literal[right]) {
                    (Some(a), Some(b)) => {
                        a.term == b.term
                            && a.literals.iter().all(|value| {
                                !b.literals
                                    .iter()
                                    .any(|other| crate::recoverability::same_literal(value, other))
                            })
                    }
                    _ => false,
                };
                if !by_literals && !domains[left].disjoint(&domains[right])? {
                    return Err(format!(
                        "{target_name}: не доказано, что части {} и {} не пересекаются",
                        parts[left].name, parts[right].name
                    )
                    .into());
                }
            }
        }
        let literal_parts = literal.iter().flatten().collect::<Vec<_>>();
        let partition = literal_parts.len() == parts.len()
            && literal_parts
                .iter()
                .all(|part| part.term == literal_parts[0].term)
            && crate::recoverability::literals_cover(&literal_parts, &mut read_fetch)?;
        let covered = partition || {
            // Parts typed by disjoint bases cover a union of those bases.
            let mut union = crate::semantic_plan::Type::empty();
            let mut nominal = true;
            for (part, domain) in parts.iter().zip(&domains) {
                match store.cell_result_required(&part.domain)?.r#type {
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
        let premise = match &literal_parts.first() {
            Some(first) if partition => {
                let metric = metric_name(store, &first.metric)?;
                format!(
                    "части {} разбивают {target_name} по литералам {metric}",
                    names(&parts)
                )
            }
            _ => format!("части {} разбивают {target_name} по типам", names(&parts)),
        };
        let mut derived = Vec::new();
        let mut errors = Vec::new();
        for (part, literal) in parts.iter().zip(&literal) {
            // Rule 7: a metric equal to a literal by the part's filter.
            let constants = match literal {
                Some(literal) if literal.literals.len() == 1 => {
                    vec![(literal.term.clone(), literal.literals[0].clone())]
                }
                _ => vec![],
            };
            match self
                .derive_part(&target_name, target_fields, part, &constants)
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
        identity: &[String],
        whole: Vec<Part>,
        parts: Vec<Part>,
    ) -> Result<Derived> {
        let tables = whole.iter().chain(&parts).collect::<Vec<_>>();
        let single = tables.len() == 1;
        // Rule 7: a metric equal to a literal by the filter of the target
        // itself is read from the filter, even from a single table.
        let store = &crate::context::current().store;
        let mut read_fetch = fetch(store);
        let constants =
            match crate::recoverability::literal_part(&tables[0].domain, &mut read_fetch)? {
                Some(literal) if literal.literals.len() == 1 => {
                    vec![(literal.term.clone(), literal.literals[0].clone())]
                }
                _ => vec![],
            };
        let mut derived = Vec::new();
        for (index, table) in tables.iter().enumerate() {
            let constants = if index == 0 { &constants[..] } else { &[] };
            derived.push(self.derive_part(target_name, target_fields, table, constants)?);
        }
        if single {
            let (population, fields) = derived.pop().expect("one table").complete()?;
            return Ok(Derived {
                population,
                fields,
                joins: vec![],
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
                    if table >= whole.len() {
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
        for (table, (population, fields)) in assembled.enumerate() {
            let table = tables[table + 1];
            if fields
                .iter()
                .all(|(field, _)| identity.contains(&field.field))
            {
                continue;
            }
            joins.push(DerivedJoin {
                source: table.name.clone(),
                binding: table.binding.clone(),
                population,
                fields,
            });
        }
        Ok(Derived {
            population,
            fields,
            joins,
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
        let mut read_fetch = fetch(store);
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
        let mut read_fetch = fetch(store);
        let mut names = |cell: &CellId| metric_name(store, cell);
        let mut conditions = Vec::new();
        let mut cell = part.domain;
        while let Some((receiver, predicate)) = filter_of(store, &cell)? {
            let predicate = term(&predicate, &mut read_fetch)?;
            let mut deriver = Deriver {
                columns: &[],
                fetch: &mut read_fetch,
                names: &mut names,
                constants: &[],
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
        target_fields: &[(String, CellId)],
        part: &Part,
        constants: &[(crate::recoverability::Term, Datum)],
    ) -> Result<PartDerived> {
        let store = &crate::context::current().store;
        let subject = |field: &str| format!("{target_name}.{field}");
        let source_name = &part.name;
        let selection = part.source.selection.cell(store)?;
        let members = columns(store, &selection)?;
        let mut read_fetch = fetch(store);
        let mut stored = Vec::new();
        for (name, cell) in &members {
            stored.push(StoredColumn {
                name: name.clone(),
                physical: name.clone(),
                term: term(cell, &mut read_fetch)?,
            });
        }
        let read = complete(CellFormula {
            operation: Operation::ImplementationRead(part.binding.clone()),
            inputs: vec![CellInput::Cell(part.domain)],
        })?;
        let mut names = |cell: &CellId| metric_name(store, cell);
        let mut build = RecipeBuild {
            graph: self,
            read,
            selection,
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
                constants: &[],
            };
            match deriver.rewrite(&condition, &mut build)? {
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
        let mut fields = Vec::new();
        for (name, cell) in target_fields {
            let (_, value) = read_fetch(cell)?;
            // The fact of a union of bases is recovered as a reference to
            // one of them (rules 4 and 6).
            let (domain, result) = match value.r#type {
                StaticType::Metric(dtype) => (Some(dtype.domain), dtype.result),
                StaticType::Set(dtype) => (None, dtype),
                _ => return Err(format!("{}: поле должно быть метрикой", subject(name)).into()),
            };
            let requested = term(cell, &mut read_fetch)?;
            // A role of a fact value is read from a column storing the same
            // role, as a published metric or as the projection of the fact
            // (rules 1 and 2): the row key infers it the same way.
            let null = crate::semantic_plan::Type::builtin(
                crate::semantic_plan::identity::BuiltinKind::Null,
            );
            let mut role = None;
            if let Some(path) = match &domain {
                Some(domain) => crate::storage::bindings::row_key::projection(
                    domain,
                    cell,
                    &null,
                    &mut read_fetch,
                )?,
                None => None,
            } {
                let domain = domain.as_ref().expect("a metric field");
                for (column, member) in &members {
                    if crate::storage::bindings::row_key::projection(
                        domain,
                        member,
                        &null,
                        &mut read_fetch,
                    )?
                    .is_some_and(|stored| stored == path)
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
                constants,
            };
            let derivation = match role {
                Some(column) => Ok((crate::recoverability::Recipe::Column { column }, vec![])),
                None => deriver.derive(&subject(name), &requested, &result)?,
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

    fn read_column(&self, read: CellId, selection: CellId, column: &str) -> Result<CellId> {
        let stored = complete(CellFormula {
            operation: Operation::ImplementationColumn(column.into()),
            inputs: vec![CellInput::Cell(read), CellInput::Cell(selection)],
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
}

impl RecipeBuild<'_> {
    fn null(&mut self) -> Result<CellId> {
        crate::recoverability::Build::literal(self, &Datum::Null)
    }
}

/// The predicates of the chain `D:filter(a):filter(b)` of a stored set,
/// innermost first.
fn filter_chain(store: &crate::storage::Store, cell: &CellId) -> Result<Vec<CellId>> {
    let mut predicates = Vec::new();
    let mut cell = *cell;
    while let Some((receiver, predicate)) = filter_of(store, &cell)? {
        predicates.insert(0, predicate);
        cell = receiver;
    }
    Ok(predicates)
}

/// `(receiver, predicate)` of `receiver:filter(predicate)`.
fn filter_of(store: &crate::storage::Store, cell: &CellId) -> Result<Option<(CellId, CellId)>> {
    let mut cell = *cell;
    loop {
        let formula = store
            .cell_formula(&cell)?
            .ok_or("missing stored set formula")?;
        let inputs = formula
            .inputs
            .iter()
            .filter_map(|input| match input {
                CellInput::Cell(cell) => Some(*cell),
                CellInput::Name(_) => None,
            })
            .collect::<Vec<_>>();
        match (&formula.operation, inputs.as_slice()) {
            (Operation::NamedValue { .. }, [selected]) => cell = *selected,
            (
                Operation::Call {
                    method: crate::storage::cell_operation::Method::Filter,
                    arguments,
                },
                [receiver, predicate],
            ) if arguments.as_slice() == [crate::storage::cell_operation::Argument::Input(1)] => {
                return Ok(Some((*receiver, *predicate)))
            }
            _ => return Ok(None),
        }
    }
}

impl crate::recoverability::Build for RecipeBuild<'_> {
    fn complete(&mut self, formula: CellFormula) -> Result<CellId> {
        complete(formula)
    }

    fn column(&mut self, column: &str) -> Result<CellId> {
        self.graph.read_column(self.read, self.selection, column)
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
        let name = match store
            .cell_formula(&declared)?
            .map(|formula| formula.operation)
        {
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
