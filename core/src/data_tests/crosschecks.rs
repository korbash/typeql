//! Evidence involving more than one physical publication. Match logical
//! terms, domains and key roles before asking for a pinned physical read.
//! Versions and external lineage are supplied by the consumer per input.
use super::{
    batch::{self, Batch},
    *,
};
use crate::recoverability::{term, Term};
use crate::semantic_plan::domains::Domain;
use crate::sql::data_tests::crosschecks::{self as sql, Comparison};
use crate::statistics::{Check, CheckKind, Counter, CounterSource, Evidence, Job, Unit};
use crate::storage::bindings::{columns, row_slots};

struct Slot {
    name: String,
    label: String,
    term: Term,
    cell: CellId,
}

struct Table<'a> {
    rows: TestRelation<'a>,
    domain: CellId,
    // A chain of filters over this exact population, never just a type.
    base: CellId,
    filters: Vec<CellId>,
    key: Vec<(Vec<String>, Term)>,
    slots: Vec<Slot>,
    inputs: BTreeMap<String, String>,
}

fn population(store: &Store, cell: &CellId) -> Result<CellId> {
    Domain::dimension_cell(cell, &mut store.fetch())?
        .ok_or("missing table domain")?
        .key()
}

impl<'a> Table<'a> {
    fn new(store: &Store, binding: &'a str, rep: &'a Representation) -> Result<Self> {
        let rows = TestRelation::new(store, binding, rep)?;
        let mut cell = rep.domain.cell(store)?;
        let domain = population(store, &cell)?;
        let mut filters = Vec::new();
        let mut fetch = store.fetch();
        while let Some((parent, predicate)) =
            crate::semantic_plan::evaluation::Evaluator::filter_inputs(
                store
                    .formula(&cell)?
                    .ok_or("missing table domain formula")?,
                &mut fetch,
            )?
        {
            filters.push(predicate);
            cell = parent;
        }
        filters.reverse();
        let base = population(store, &cell)?;
        let key = store
            .row_key(binding)?
            .ok_or("missing row key")?
            .parts
            .into_iter()
            .map(|part| Ok((part.role, term(&part.metric, &mut fetch)?)))
            .collect::<Result<Vec<_>>>()?;
        let expressions = row_slots(store, rep)?
            .into_iter()
            .collect::<BTreeMap<_, _>>();
        let mut slots = Vec::new();
        for (name, cell) in columns(store, &rep.selection.cell(store)?)? {
            let label = match expressions.get(&name) {
                Some(expr) => match store.formula(expr)?.map(|f| f.operation) {
                    Some(Operation::RowColumn(column)) => column,
                    _ => name.clone(),
                },
                None => name.clone(),
            };
            slots.push(Slot {
                name,
                label,
                term: term(&cell, &mut fetch)?,
                cell,
            });
        }
        slots.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(Self {
            rows,
            domain,
            base,
            filters,
            key,
            slots,
            inputs: batch::inputs(store, binding, rep)?,
        })
    }

    fn rank(&self) -> (bool, bool, &str) {
        (
            self.rows.representation.optional,
            !self.rows.representation.row_inverse.is_empty(),
            self.rows.binding,
        )
    }

    fn independent(&self, other: &Self) -> bool {
        self.rows.representation.storage.table() != other.rows.representation.storage.table()
    }

    fn name(&self) -> &str {
        &self.rows.representation.name
    }

    fn slot(&self, wanted: &Term) -> Option<&Slot> {
        self.slots.iter().find(|s| &s.term == wanted)
    }

    fn can_compare(&self, other: &Self) -> bool {
        !other.rows.representation.optional
            && self.independent(other)
            && self.key == other.key
            && self
                .key
                .iter()
                .all(|(_, term)| self.slot(term).is_some() && other.slot(term).is_some())
            && (self.domain == other.domain || self.base == other.domain)
    }
}

struct Claim<'a> {
    kind: CheckKind,
    actual: &'a Table<'a>,
    slot: Option<&'a Slot>,
    purpose: &'static str,
}

impl Claim<'_> {
    fn record(
        &self,
        store: &Store,
        batch: &mut Batch,
        partners: &[&Table<'_>],
        query: Result<(String, String)>,
    ) -> Result<()> {
        let mut declarations = Vec::new();
        let mut inputs = BTreeMap::new();
        let mut bindings = Vec::new();
        for table in std::iter::once(self.actual).chain(partners.iter().copied()) {
            bindings.push(table.rows.binding);
            inputs.extend(table.inputs.clone());
            if let Some(place) = origin(store, table.rows.binding)? {
                declarations.push(crate::lua_boundary::DeclarationLocation {
                    path: place.path,
                    line: place.line,
                });
            }
        }
        let subject = self.slot.map(|s| (&s.name, s.cell));
        let id = fingerprint(&("cross", self.kind, &bindings, subject, &inputs))?;
        let guarantee = format!(
            "{}{} — {}{}",
            self.actual.name(),
            self.slot
                .map(|s| format!(".{}", s.label))
                .unwrap_or_default(),
            self.purpose,
            partners
                .iter()
                .map(|t| format!(" / {}", t.name()))
                .collect::<String>()
        );
        let evidence = match query {
            Ok((sql, summary)) => {
                batch.add_job(Job {
                    id: format!("cross-{id}"),
                    sql: summary,
                    parameters: vec![],
                    inputs,
                    columns: vec![Counter {
                        column: "C0".into(),
                        source: CounterSource::Violations {
                            checks: vec![id.clone()],
                        },
                    }],
                });
                Evidence::Sql {
                    sql,
                    parameters: vec![],
                }
            }
            Err(error) if error.invalidates_command() => return Err(error),
            Err(CoreError::UnavailableReference(reason)) => Evidence::NoEvidence { reason },
            Err(error) => Evidence::NoEvidence {
                reason: error.to_string(),
            },
        };
        let unit = match self.kind {
            CheckKind::Reference => Unit::Rows,
            CheckKind::StoredFormula => Unit::Facts,
            _ => Unit::Keys,
        };
        batch.add_check(Check {
            id,
            kind: self.kind,
            declarations,
            guarantee,
            prerequisites: vec![],
            unit,
            evidence,
        });
        Ok(())
    }

    fn missing(&self, store: &Store, batch: &mut Batch, reason: &str) -> Result<()> {
        self.record(
            store,
            batch,
            &[],
            Err(CoreError::UnavailableReference(reason.into())),
        )
    }
}

fn references(
    store: &Store,
    batch: &mut Batch,
    actual: &Table<'_>,
    tables: &[Table<'_>],
) -> Result<()> {
    for slot in &actual.slots {
        let Term::Apply {
            function,
            selected,
            domain,
            ..
        } = &slot.term
        else {
            continue;
        };
        if store.invertibility(selected)?.is_none() {
            continue;
        }
        let check = Claim {
            actual,
            slot: Some(slot),
            kind: CheckKind::Reference,
            purpose: "непустая ссылка принадлежит образу выбранного ключа",
        };
        let mut found = false;
        for target in tables {
            if Some(target.domain) != *domain
                || target.rows.representation.optional
                || !actual.independent(target)
            {
                continue;
            }
            let Some(key) = target.slot(function) else {
                continue;
            };
            let query = sql::compile(
                store,
                &actual.rows,
                &target.rows,
                &[],
                Comparison::Reference {
                    probe: &slot.name,
                    target_key: &key.name,
                },
            );
            check.record(store, batch, &[target], query)?;
            found = true;
        }
        if !found {
            check.missing(
                store,
                batch,
                "нет независимого полного перечисления образа выбранного ключа",
            )?;
        }
    }
    Ok(())
}

fn compare(
    store: &Store,
    batch: &mut Batch,
    actual: &Table<'_>,
    tables: &[Table<'_>],
) -> Result<()> {
    let optional = actual.rows.representation.optional;
    let coverage = Claim {
        actual,
        slot: None,
        kind: if optional || actual.domain != actual.base {
            CheckKind::Subset
        } else {
            CheckKind::Coverage
        },
        purpose: if optional {
            "строки принадлежат множеству, повторов нет, пропуски допустимы"
        } else {
            "совпадают состав и кратность ключей"
        },
    };
    let mut matched = false;
    let mut checked = std::collections::BTreeSet::new();
    for other in tables.iter().filter(|other| actual.can_compare(other)) {
        matched = true;
        let same = actual.domain == other.domain;
        let filters = if same {
            &[][..]
        } else {
            actual.filters.as_slice()
        };
        // The symmetric obligations are generated once. A filtered or
        // optional copy is always on the observed side.
        let symmetric = same && !optional && actual.rank() < other.rank();
        if !symmetric {
            let query = sql::compile(
                store,
                &actual.rows,
                &other.rows,
                filters,
                Comparison::Coverage,
            );
            coverage.record(store, batch, &[other], query)?;
        }
        for slot in &actual.slots {
            if actual.key.iter().any(|(_, key)| key == &slot.term) {
                continue;
            }
            let claim = Claim {
                actual,
                slot: Some(slot),
                kind: CheckKind::StoredFormula,
                purpose: "значение совпадает с независимым вычислением",
            };
            if let Some(expected) = other.slot(&slot.term) {
                checked.insert(&slot.name);
                if !symmetric {
                    let query = sql::compile(
                        store,
                        &actual.rows,
                        &other.rows,
                        filters,
                        Comparison::Stored {
                            slot: &slot.name,
                            expected_slot: &expected.name,
                            lookup: None,
                        },
                    );
                    claim.record(store, batch, &[other], query)?;
                }
                continue;
            }
            let Term::Apply {
                function,
                receiver,
                domain,
                ..
            } = &slot.term
            else {
                continue;
            };
            for probe in &other.slots {
                let Term::Apply {
                    function: key,
                    selected,
                    receiver: input,
                    domain: target_domain,
                } = &probe.term
                else {
                    continue;
                };
                if input != receiver
                    || domain != target_domain
                    || store.invertibility(selected)?.is_none()
                {
                    continue;
                }
                for target in tables {
                    if Some(target.domain) != *target_domain
                        || target.rows.representation.optional
                        || !actual.independent(target)
                        || !other.independent(target)
                    {
                        continue;
                    }
                    let (Some(id), Some(value)) = (target.slot(key), target.slot(function)) else {
                        continue;
                    };
                    let query = sql::compile(
                        store,
                        &actual.rows,
                        &other.rows,
                        filters,
                        Comparison::Stored {
                            slot: &slot.name,
                            expected_slot: &probe.name,
                            lookup: Some((&target.rows, &id.name, &value.name)),
                        },
                    );
                    claim.record(store, batch, &[other, target], query)?;
                    checked.insert(&slot.name);
                    break;
                }
                if checked.contains(&slot.name) {
                    break;
                }
            }
        }
    }
    if !matched {
        coverage.missing(
            store,
            batch,
            "нет независимого перечисления с той же идентичностью и ролями ключа",
        )?;
    }
    for slot in &actual.slots {
        if checked.contains(&slot.name) || actual.key.iter().any(|(_, key)| key == &slot.term) {
            continue;
        }
        if let Term::Apply { selected, .. } = &slot.term {
            if store.invertibility(selected)?.is_none() {
                Claim {
                    actual,
                    slot: Some(slot),
                    kind: CheckKind::StoredFormula,
                    purpose: "композиция совпадает с независимым вычислением",
                }
                .missing(
                    store,
                    batch,
                    "нет независимой ссылки и полного источника выбранного значения",
                )?;
            }
        }
    }
    Ok(())
}

pub(super) fn append(store: &Store, batch: &mut Batch) -> Result<()> {
    let published = store.published_bindings(BindingKind::Table)?;
    let mut tables = Vec::new();
    for (binding, entry) in &published {
        if let Contract::Representation(rep) = &entry.contract {
            tables.push(Table::new(store, binding, rep)?);
        }
    }
    tables.sort_by(|a, b| a.rank().cmp(&b.rank()));
    for table in &tables {
        crate::interrupt::check()?;
        references(store, batch, table, &tables)?;
        compare(store, batch, table, &tables)?;
    }
    Ok(())
}
