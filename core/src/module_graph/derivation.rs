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
    /// Every promised property in view order, with its implementation cell.
    pub fields: Vec<(FieldDerivation, CellId)>,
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

/// The promised properties derived from one part.
struct PartDerived {
    population: CellId,
    fields: Vec<(FieldDerivation, CellId)>,
}

impl Graph {
    /// Derives every promised property of `target` from the selected
    /// tables (`sources`: `namespace.name` to binding key). Errors name the
    /// property and the missing premise; they are reported together.
    ///
    /// The target is stored either by one table of exactly the target or by
    /// parts (rule 7): tables whose stored sets are proven pairwise disjoint
    /// subsets covering the target. The choice is never made by order.
    pub(super) fn derive_recovery(
        &self,
        target: &CellId,
        target_fields: &[(String, CellId)],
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
            }
        }
        let names = |parts: &[Part]| {
            parts
                .iter()
                .map(|part| part.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        match (whole.len(), parts.len()) {
            (1, 0) => {
                let part = whole.pop().expect("one representing table");
                let derived = self.derive_part(target, &target_name, target_fields, &part, &[])?;
                return Ok(Derived {
                    population: derived.population,
                    fields: derived.fields,
                });
            }
            (0, 0) => {
                return Err(format!(
                    "{target_name}: ни одна выбранная таблица не хранит {target_name}"
                )
                .into())
            }
            (0, _) => {}
            _ => {
                whole.append(&mut parts);
                return Err(format!(
                    "{target_name}: несколько выбранных таблиц хранят {target_name} ({})",
                    names(&whole)
                )
                .into());
            }
        }
        // Rule 7: parts must be proven pairwise disjoint and covering.
        let mut read_fetch = fetch(store);
        let mut literal = Vec::new();
        for part in &parts {
            literal.push(crate::recoverability::literal_part(
                &part.domain,
                &mut read_fetch,
            )?);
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
                            && a.literals.iter().all(|value| !b.literals.contains(value))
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
            match self.derive_part(target, &target_name, target_fields, part, &constants) {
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
                .map(|part| CellInput::Cell(part.population))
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
            for part in &derived {
                let (field, implementation) = &part.fields[index];
                let condition = complete(CellFormula {
                    operation: Operation::Call {
                        method: crate::storage::cell_operation::Method::Is,
                        arguments: vec![crate::storage::cell_operation::Argument::Dimension(1)],
                    },
                    inputs: vec![
                        CellInput::Cell(population),
                        CellInput::Cell(part.population),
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
        Ok(Derived { population, fields })
    }

    /// Derives every promised property from one table storing `part`: the
    /// target itself or a part of it. Its population is the read filtered by
    /// the row condition, derived from the stored set's filter or given by
    /// `t:with_inverse` (rule 7).
    fn derive_part(
        &self,
        target: &CellId,
        target_name: &str,
        target_fields: &[(String, CellId)],
        part: &Part,
        constants: &[(crate::recoverability::Term, Datum)],
    ) -> Result<PartDerived> {
        let store = &crate::context::current().store;
        let _ = target;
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
        // Rule 7: the condition on rows, explicit or derived from the filter
        // of the stored set over its stored columns.
        let (condition, explicit) = match &part.source.row_inverse {
            Some(inverse) => (
                Some(
                    filter_predicate(store, &inverse.cell(store)?)?.ok_or_else(|| {
                        format!("{source_name}: t:with_inverse должна вернуть rows:filter(...)")
                    })?,
                ),
                true,
            ),
            None => (filter_predicate(store, &part.domain)?, false),
        };
        let mut population = read;
        let mut row_premise = None;
        if let Some(condition) = condition {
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
                        inputs: vec![CellInput::Cell(read), CellInput::Cell(rewritten)],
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
        let mut errors = Vec::new();
        for (name, cell) in target_fields {
            let (_, value) = read_fetch(cell)?;
            let StaticType::Metric(dtype) = value.r#type else {
                return Err(format!("{}: поле должно быть метрикой", subject(name)).into());
            };
            let requested = term(cell, &mut read_fetch)?;
            let mut deriver = Deriver {
                columns: &stored,
                fetch: &mut read_fetch,
                names: &mut names,
                constants,
            };
            match deriver.derive(&subject(name), &requested, &dtype.result)? {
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
                    fields.push((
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
                    ));
                }
                Err(error) => errors.push(error),
            }
        }
        if !errors.is_empty() {
            return Err(errors.join("\n").into());
        }
        Ok(PartDerived { population, fields })
    }

    fn read_column(&self, read: CellId, selection: CellId, column: &str) -> Result<CellId> {
        let stored = complete(CellFormula {
            operation: Operation::ImplementationColumn(column.into()),
            inputs: vec![CellInput::Cell(read), CellInput::Cell(selection)],
        })?;
        // The same member a builder writes as `raw.column`.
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

/// The predicate of `D:filter(predicate)`, the stored set of a part or the
/// result of `rows:filter(...)`.
fn filter_predicate(store: &crate::storage::Store, cell: &CellId) -> Result<Option<CellId>> {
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
                [_, predicate],
            ) if arguments.as_slice() == [crate::storage::cell_operation::Argument::Input(1)] => {
                return Ok(Some(*predicate))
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
