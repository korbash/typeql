//! Evidence involving more than one physical publication. Match logical
//! terms, domains and key roles before asking for a pinned physical read.
//! Versions and external lineage are supplied by the consumer per input.
use super::{
    batch::{self, Batch},
    *,
};
use crate::semantic_plan::subject::Term;
use crate::sql::data_tests::crosschecks::{self as sql, Comparison};
use crate::statistics::{Check, CheckKind, Evidence, Unit};
use crate::storage::bindings::{
    constraints::ReadConstraint,
    equations::{Equation, KeySubjects},
};

mod optional;
mod references;
pub(super) use optional::optional_conditions;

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
            !self.rows.representation.row_conditions().is_empty(),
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

#[derive(Clone, Copy)]
enum Subject<'a> {
    Population,
    Field(&'a Equation),
    Membership(&'a Equation, CellId),
    Keys(&'a [&'a Equation]),
}

struct Claim<'a> {
    kind: CheckKind,
    actual: &'a Table<'a>,
    subject: Subject<'a>,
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
        fn field(s: &Equation) -> (&String, CellId) {
            (&s.label, s.target)
        }
        // Keep the original Option<(label, cell)> wire identity for existing checks.
        // A missing membership witness must not collide with a missing key image.
        let (id, suffix) = match self.subject {
            Subject::Population => (
                fingerprint(&(
                    "cross",
                    self.kind,
                    &bindings,
                    None::<(&String, CellId)>,
                    &inputs,
                ))?,
                String::new(),
            ),
            Subject::Field(slot) => (
                fingerprint(&("cross", self.kind, &bindings, Some(field(slot)), &inputs))?,
                format!(".{}", slot.display_name()),
            ),
            Subject::Membership(slot, domain) => (
                fingerprint(&(
                    "membership",
                    self.kind,
                    &bindings,
                    field(slot),
                    domain,
                    &inputs,
                ))?,
                format!(".{}", slot.display_name()),
            ),
            Subject::Keys(slots) => {
                let subjects = slots.iter().copied().map(field).collect::<Vec<_>>();
                let names = slots.iter().map(|s| s.display_name()).collect::<Vec<_>>();
                (
                    fingerprint(&("cross", self.kind, &bindings, subjects, &inputs))?,
                    format!(".{}", names.join(", ")),
                )
            }
        };
        let guarantee = format!(
            "{}{} — {}{}",
            self.actual.name(),
            suffix,
            self.purpose,
            partners
                .iter()
                .map(|t| format!(" / {}", t.name()))
                .collect::<String>()
        );
        let (evidence, summary) = match query {
            Ok((sql, summary)) => (
                Evidence::Sql {
                    sql,
                    parameters: vec![],
                },
                Some(summary),
            ),
            Err(error) => (
                Evidence::NoEvidence {
                    reason: error.data_test_reason()?,
                },
                None,
            ),
        };
        let unit = match self.kind {
            CheckKind::Reference | CheckKind::ReferenceConsistency => Unit::Rows,
            CheckKind::StoredFormula => Unit::Facts,
            _ => Unit::Keys,
        };
        let mut direct_subset = None;
        if matches!(self.subject, Subject::Population)
            && !self.actual.rows.representation.optional
            && summary.is_some()
        {
            if let [other] = partners {
                let same = self.actual.domain == other.domain;
                // Pair selection established matching keys, roles and base.
                // Only an explicit predicate over independent base facts
                // can establish completeness, never another copy.
                let role = if self.kind == CheckKind::Subset
                    && !same
                    && !self.actual.filters.is_empty()
                    && other.direct_properties(store)
                    && crate::semantic_plan::source::for_cell(
                        &other.rows.representation.domain.cell(store)?,
                        &mut store.fetch(),
                    )?
                    .nominal_domain()
                    .is_some()
                {
                    direct_subset = Some(self.actual.rows.binding);
                    batch::Role::Definition
                } else {
                    batch::Role::Agreement
                };
                batch.coverage(store, &self.actual.rows, role, &id, &evidence)?;
                if same {
                    batch.coverage(store, &other.rows, batch::Role::Agreement, &id, &evidence)?;
                }
            }
        }
        let equation = match self.subject {
            Subject::Field(slot)
                if self.kind == CheckKind::StoredFormula
                && summary.is_some() && matches!(slot.term, Term::Case { .. })
                // Agreement with another stored copy cannot prove the
                // equation. Require a witness that rebuilds the expression.
                && !partners.iter().any(|t| t.rows.equations.iter().any(|s| s.term == slot.term)) =>
            {
                Some(
                    slot.check(store, &self.actual.rows, CheckKind::Equation, "")?
                        .id,
                )
            }
            _ => None,
        };
        batch.comparison(
            batch::Plan::Pinned,
            direct_subset,
            inputs,
            summary,
            Check {
                id: id.clone(),
                kind: self.kind,
                declarations,
                guarantee,
                prerequisites: vec![],
                unit,
                evidence,
            },
        )?;
        if let Some(equation) = equation {
            batch.prove_equation(&id, &equation);
        }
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

// Built once in rank order. Only complete enumerators can supply a link.
#[derive(Default)]
struct Catalog<'a> {
    by_domain: BTreeMap<CellId, Vec<&'a Table<'a>>>,
    by_binding: BTreeMap<&'a str, &'a Table<'a>>,
}

impl<'a> Catalog<'a> {
    fn full(&self, domain: CellId) -> impl Iterator<Item = &'a Table<'a>> + '_ {
        self.by_domain.get(&domain).into_iter().flatten().copied()
    }

    // Merge the already ranked lists without scanning unrelated domains.
    fn candidates(&self, domain: CellId, base: CellId) -> impl Iterator<Item = &'a Table<'a>> + '_ {
        let mut same = self.full(domain).peekable();
        let mut wider = (domain != base)
            .then(|| self.full(base))
            .into_iter()
            .flatten()
            .peekable();
        std::iter::from_fn(move || match (same.peek(), wider.peek()) {
            (Some(a), Some(b)) if a.rank() <= b.rank() => same.next(),
            (_, Some(_)) => wider.next(),
            _ => same.next(),
        })
    }

    fn table(&self, name: &str) -> Result<&'a Table<'a>> {
        self.by_binding
            .get(name)
            .copied()
            .ok_or_else(|| CoreError::Internal(format!("unknown comparison binding {name}")))
    }
}

fn compare(
    store: &Store,
    batch: &mut Batch,
    actual: &Table<'_>,
    catalog: &Catalog<'_>,
) -> Result<()> {
    let optional = actual.rows.representation.optional;
    let coverage = Claim {
        actual,
        subject: Subject::Population,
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
    for other in catalog
        .candidates(actual.domain, actual.base)
        .filter(|other| {
            actual.key.is_some() && actual.key == other.key && actual.independent(other)
        })
    {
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
                &batch.previous,
            );
            coverage.record(store, batch, &[other], query)?;
        }
        for slot in &actual.rows.equations {
            if actual.is_key(slot) {
                continue;
            }
            let claim = Claim {
                actual,
                subject: Subject::Field(slot),
                kind: CheckKind::StoredFormula,
                purpose: "значение совпадает с независимым вычислением",
            };
            if symmetric && other.rows.equations.iter().any(|eq| eq.term == slot.term) {
                checked.insert(&slot.label);
                continue;
            }
            // Only the observed publication and its physical aliases are
            // forbidden. The witness may read one source in distinct roles.
            let allowed = |domain| {
                catalog
                    .full(domain)
                    .filter(|target| actual.independent(target))
                    .map(|target| &target.rows)
                    .collect::<Vec<_>>()
            };
            let plans = sql::independent(
                store,
                &actual.rows,
                &other.rows,
                filters,
                slot,
                &allowed,
                &batch.previous,
            );
            match plans {
                Ok(plans) => {
                    for (participants, plan) in plans {
                        let mut partners = participants
                            .iter()
                            .map(|name| catalog.table(name))
                            .collect::<Result<Vec<_>>>()?;
                        partners.sort_by(|a, b| a.rank().cmp(&b.rank()));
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
    if !matched && !batch.pinned.contains_key(actual.rows.binding) {
        coverage.missing(
            store,
            batch,
            "нет независимого перечисления с той же идентичностью и ролями ключа",
        )?;
    }
    for slot in &actual.rows.equations {
        if checked.contains(&slot.label)
            || actual.is_key(slot)
            || batch.history_compares(actual.rows.binding, &slot.label)
        {
            continue;
        }
        if !matches!(slot.term, Term::Leaf(_)) && slot.reference_key(store)?.is_none() {
            Claim {
                actual,
                subject: Subject::Field(slot),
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
    let mut catalog = Catalog::default();
    for table in &tables {
        catalog.by_binding.insert(table.rows.binding, table);
        if !table.rows.representation.optional {
            catalog
                .by_domain
                .entry(table.domain)
                .or_default()
                .push(table);
        }
    }
    for table in &tables {
        crate::interrupt::check()?;
        references::append(store, batch, table, &catalog)?;
        compare(store, batch, table, &catalog)?;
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
            subject: Subject::Population,
            purpose: "coverage",
        }
        .record(store, batch, &[], Err(error))
    })
}
