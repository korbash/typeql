//! Evidence involving more than one physical publication. Match logical
//! terms, domains and key roles before asking for a pinned physical read.
//! Versions and external lineage are supplied by the consumer per input.
use super::{
    batch::{self, Batch},
    *,
};
use crate::semantic_plan::subject::Term;
use crate::sql::data_tests::crosschecks::{self as sql, Comparison};
use crate::sql::planner::QueryRecoveries;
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

    // A single unguarded column for each primitive property leaves only
    // one way to read a predicate and its key. A stored predicate, a
    // second implementation of a property or an inverse may disagree on
    // bad data, in which case retain both independent computations.
    fn direct_properties(&self, store: &Store) -> bool {
        if !self.rows.conditions.is_empty() || !self.filters.is_empty() {
            return false;
        }
        let mut properties = std::collections::BTreeSet::new();
        for equation in &self.rows.equations {
            let Term::Leaf(cell) = &equation.term else {
                return false;
            };
            if equation.column.is_none()
                || !properties.insert(*cell)
                || !store.cell(cell).is_some_and(|field| {
                    matches!(field.formula.operation, Operation::SourceField { .. })
                })
            {
                return false;
            }
        }
        true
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
                // can_compare established identity of the complete key
                // (including role paths) and of the filter's input domain.
                if let [other] = partners {
                    if self.slot.is_none()
                        && self.kind == CheckKind::Subset
                        && !self.actual.rows.representation.optional
                        && self.actual.domain != other.domain
                        && !self.actual.filters.is_empty()
                        && other.direct_properties(store)
                    {
                        batch.direct_subset(&inputs);
                    }
                }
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
            Err(error) => Evidence::NoEvidence {
                reason: error.data_test_reason()?,
            },
        };
        let unit = match self.kind {
            CheckKind::Reference => Unit::Rows,
            CheckKind::StoredFormula => Unit::Facts,
            _ => Unit::Keys,
        };
        if self.slot.is_none() && !self.actual.rows.representation.optional {
            if let [other] = partners {
                batch.coverage(store, &self.actual.rows, &id, &evidence)?;
                // Equal, complete populations are checked once for both
                // publications. A strict subset cannot disprove its base.
                if self.actual.domain == other.domain {
                    batch.coverage(store, &other.rows, &id, &evidence)?;
                }
            }
        }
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
        let mut unavailable = None;
        for target in tables {
            if target.domain != reference.domain
                || target.rows.representation.optional
                || !actual.independent(target)
            {
                continue;
            }

            let query = sql::compile(
                store,
                &actual.rows,
                &target.rows,
                &[],
                Comparison::Reference {
                    probe: &slot.label,
                    target_key: reference.key,
                },
            );
            match query {
                Ok(plan) => {
                    check.record(store, batch, &[target], Ok(plan))?;
                    found = true;
                }
                Err(error) if error.invalidates_data_test() => return Err(error),
                Err(error) => unavailable = Some(error),
            }
        }
        if !found {
            check.record(
                store,
                batch,
                &[],
                Err(unavailable.unwrap_or_else(|| {
                    CoreError::UnavailableReference(
                        "нет независимого полного перечисления образа выбранного ключа".into(),
                    )
                })),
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
    let mut unavailable = BTreeMap::new();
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
            if symmetric && other.rows.equations.iter().any(|eq| eq.term == slot.term) {
                checked.insert(&slot.label);
                continue;
            }
            let allowed = tables
                .iter()
                .filter(|target| {
                    !target.rows.representation.optional
                        && actual.independent(target)
                        && other.independent(target)
                })
                .map(|target| (target.domain, target));
            let plans = QueryRecoveries::reference_value(
                store,
                &other.rows.equations,
                slot,
                allowed,
                |probe, link| {
                    sql::compile(
                        store,
                        &actual.rows,
                        &other.rows,
                        filters,
                        Comparison::Stored {
                            slot,
                            expected_slot: probe.map(|eq| eq.label.as_str()),
                            lookup: link.map(|(target, key, value)| (&target.rows, key, value)),
                        },
                    )
                },
            );
            match plans {
                Ok(plans) => {
                    for (target, plan) in plans {
                        let partners = std::iter::once(other).chain(target).collect::<Vec<_>>();
                        claim.record(store, batch, &partners, Ok(plan))?;
                        checked.insert(&slot.label);
                    }
                }
                Err(error) if error.invalidates_data_test() => return Err(error),
                Err(error) => {
                    unavailable.insert(&slot.label, error);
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
        if unavailable.contains_key(&slot.label)
            || (!matched
                && matches!(&slot.term, Term::Apply { .. })
                && slot.reference_key(store)?.is_none())
        {
            Claim {
                actual,
                slot: Some(slot),
                kind: CheckKind::StoredFormula,
                purpose: "значение совпадает с независимым вычислением",
            }
            .record(
                store,
                batch,
                &[],
                Err(unavailable.remove(&slot.label).unwrap_or_else(|| {
                    CoreError::UnavailableReference(
                        "нет независимого перечисления для пересчёта выбранной формулы".into(),
                    )
                })),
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

#[test]
fn crosscheck_data_test_failures() -> Result<()> {
    super::failures::check_record(|store, rows, batch, error| {
        let domain = rows.representation.domain.cell(store)?;
        let table = Table {
            reference: ReadConstraint::excluding(rows.representation)?,
            rows,
            domain,
            base: domain,
            filters: vec![],
            key: None,
            inputs: BTreeMap::new(),
        };
        Claim {
            kind: CheckKind::Coverage,
            actual: &table,
            slot: None,
            purpose: "coverage",
        }
        .record(store, batch, &[], Err(error))
    })
}
