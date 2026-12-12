//! Evidence involving more than one physical publication. Match logical
//! terms, domains and key roles before asking for a pinned physical read.
//! Versions and external lineage are supplied by the consumer per input.
use super::{
    batch::{self, Batch},
    *,
};
use crate::semantic_plan::subject::Term;
use crate::sql::data_tests::crosschecks::{self as sql, Comparison};
use crate::statistics::{Check, CheckKind, Counter, CounterSource, Evidence, Job, Unit};
use crate::storage::bindings::{
    constraints::ReadConstraint,
    equations::{Equation, KeySubjects},
};

struct Table<'a> {
    rows: TestRelation<'a>,
    domain: CellId,
    base: CellId,
    filters: Vec<CellId>,
    key: Option<KeySubjects>,
    reference: ReadConstraint,
    inputs: BTreeMap<String, String>,
}

impl<'a> Table<'a> {
    fn new(store: &Store, binding: &'a str, rep: &'a Representation) -> Result<Self> {
        let mut rows = TestRelation::new(store, binding, rep)?;
        rows.equations.sort_by(|a, b| a.label.cmp(&b.label));
        let domain = rep.domain.cell(store)?;
        let (base, filters) = crate::module_graph::derivation::filter_chain(store, &domain)?;
        let population = |cell| {
            store
                .cell_dimension_domain(cell)?
                .ok_or("missing table domain")?
                .key()
        };
        Ok(Self {
            key: rows.row_key.subjects(store, &rows.equations)?,
            rows,
            domain: population(&domain)?,
            base: population(&base)?,
            filters,
            reference: ReadConstraint::excluding(rep)?,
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
        self.reference.allows(other.rows.representation)
    }

    fn name(&self) -> &str {
        &self.rows.representation.name
    }

    fn slot(&self, wanted: &Term) -> Option<&Equation> {
        self.rows.equations.iter().find(|s| &s.term == wanted)
    }

    fn is_key(&self, slot: &Equation) -> bool {
        self.key
            .as_ref()
            .is_some_and(|key| key.contains(&slot.term))
    }

    fn can_compare(&self, other: &Self) -> bool {
        !other.rows.representation.optional
            && self.independent(other)
            && self.key.is_some()
            && self.key == other.key
            && (self.domain == other.domain || self.base == other.domain)
    }
}

struct Claim<'a> {
    kind: CheckKind,
    actual: &'a Table<'a>,
    slot: Option<&'a Equation>,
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
        let subject = self.slot.map(|s| (&s.label, s.target));
        let id = fingerprint(&("cross", self.kind, &bindings, subject, &inputs))?;
        let guarantee = format!(
            "{}{} — {}{}",
            self.actual.name(),
            self.slot
                .map(|s| format!(".{}", s.display_name()))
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
    for slot in &actual.rows.equations {
        let Some(reference) = slot.reference_key(store)? else {
            continue;
        };
        let check = Claim {
            actual,
            slot: Some(slot),
            kind: CheckKind::Reference,
            purpose: "непустая ссылка принадлежит образу выбранного ключа",
        };
        let mut found = false;
        for target in tables {
            if target.domain != reference.domain
                || target.rows.representation.optional
                || !actual.independent(target)
            {
                continue;
            }
            let Some(key) = target.slot(reference.key) else {
                continue;
            };
            let query = sql::compile(
                store,
                &actual.rows,
                &target.rows,
                &[],
                Comparison::Reference {
                    probe: &slot.label,
                    target_key: &key.label,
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
        for slot in &actual.rows.equations {
            if actual.is_key(slot) {
                continue;
            }
            let claim = Claim {
                actual,
                slot: Some(slot),
                kind: CheckKind::StoredFormula,
                purpose: "значение совпадает с независимым вычислением",
            };
            if let Some(expected) = other.slot(&slot.term) {
                checked.insert(&slot.label);
                if !symmetric {
                    let query = sql::compile(
                        store,
                        &actual.rows,
                        &other.rows,
                        filters,
                        Comparison::Stored {
                            slot: &slot.label,
                            expected_slot: &expected.label,
                            lookup: None,
                        },
                    );
                    claim.record(store, batch, &[other], query)?;
                }
                continue;
            }
            if !matches!(&slot.term, Term::Apply { .. }) {
                continue;
            }
            for probe in &other.rows.equations {
                let Some(reference) = probe.reference_key(store)? else {
                    continue;
                };
                let Some(function) = reference.projected(&slot.term) else {
                    continue;
                };
                for target in tables {
                    if target.domain != reference.domain
                        || target.rows.representation.optional
                        || !actual.independent(target)
                        || !other.independent(target)
                    {
                        continue;
                    }
                    let (Some(id), Some(value)) =
                        (target.slot(reference.key), target.slot(function))
                    else {
                        continue;
                    };
                    let query = sql::compile(
                        store,
                        &actual.rows,
                        &other.rows,
                        filters,
                        Comparison::Stored {
                            slot: &slot.label,
                            expected_slot: &probe.label,
                            lookup: Some((&target.rows, &id.label, &value.label)),
                        },
                    );
                    claim.record(store, batch, &[other, target], query)?;
                    checked.insert(&slot.label);
                    break;
                }
                if checked.contains(&slot.label) {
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
    for slot in &actual.rows.equations {
        if checked.contains(&slot.label) || actual.is_key(slot) {
            continue;
        }
        if matches!(&slot.term, Term::Apply { .. }) && slot.reference_key(store)?.is_none() {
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
