//! A template for one immutable publication. It contains neither source versions
//! nor access information. Those belong to the consumer's particular run.
use super::{fingerprint, DataTest, Representation, Result, Store};
use crate::statistics::*;
use crate::storage::bindings::{BindingKind, Contract};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(crate) struct Batch {
    /// Only populated on an uncached verification request.
    pub(crate) previous: crate::sql::data_tests::scope::Previous,
    model: String,
    pub(crate) checks: Vec<Check>,
    pub(crate) jobs: Vec<Job>,
    pub(crate) subsets: Vec<Subset>,
    pub(crate) ids: BTreeMap<String, String>,
    physical: BTreeSet<(String, String)>,
    // Publication identities, not physical addresses or the target of an N.
    // A summary may also count several further filters of this population.
    summaries: BTreeMap<String, Job>,
    proofs: BTreeMap<String, Proof>,
    coverage: Vec<Coverage>,
    comparisons: BTreeMap<String, Comparison>,
    // Independent membership and direct projection checks generated from a
    // verified supplier prefix. Scoped to one manifest and one publication.
    pub(super) pinned: BTreeMap<String, Pinned>,
}

#[derive(Default)]
pub(super) struct Pinned {
    pub(super) slots: BTreeSet<String>,
    pub(super) references: BTreeMap<String, super::CellId>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Role {
    Definition,
    Agreement,
}

#[derive(Default)]
struct Proof {
    population: (String, String, String),
    checks: BTreeSet<String>,
    has_definition: bool,
    missing_definitions: BTreeSet<String>,
}

impl Proof {
    fn record(&mut self, role: Role, id: &str, executable: bool) {
        if executable {
            // Every executable comparison can refute the claim.
            self.checks.insert(id.into());
            self.has_definition |= role == Role::Definition;
        } else if role == Role::Definition {
            self.missing_definitions.insert(id.into());
        }
    }

    fn prerequisites(mut self) -> BTreeSet<String> {
        // Even unanimously agreeing copies can omit the same fact.
        if !self.has_definition {
            self.checks.append(&mut self.missing_definitions);
        }
        self.checks
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Plan {
    Pinned,
    Recomputed,
}

struct Comparison {
    plan: Plan,
    inputs: BTreeMap<String, String>,
    summary: String,
    diagnostics: Vec<Check>,
}

/// Separate database and table components even when a name contains a dot.
pub(crate) fn address(database: &str, table: &str) -> String {
    let quote = |s: &str| s.replace('\\', "\\\\").replace('.', "\\.");
    format!("{}.{}", quote(database), quote(table))
}

pub(crate) fn inputs(
    store: &Store,
    binding: &str,
    r: &Representation,
) -> Result<BTreeMap<String, String>> {
    let (database, table) = r.storage.table().ok_or("physical table expected")?;
    let contract = input_contract(store, binding, r)?;
    Ok(BTreeMap::from([(address(database, table), contract)]))
}

pub(super) fn input_contract(store: &Store, binding: &str, r: &Representation) -> Result<String> {
    fingerprint(&(
        binding,
        &r.storage,
        r.optional,
        r.max_lag,
        r.domain.cell(store)?,
        r.selection.cell(store)?,
        r.row.as_ref().map(|c| c.cell(store)).transpose()?,
        r.slots.as_ref().map(|c| c.cell(store)).transpose()?,
        r.row_conditions()
            .iter()
            .map(|c| c.cell(store))
            .collect::<Result<Vec<_>>>()?,
    ))
}

impl Batch {
    pub(crate) fn build(store: &Store) -> Result<Self> {
        Self::build_with(store, Default::default())
    }

    pub(super) fn build_with(
        store: &Store,
        previous: crate::sql::data_tests::scope::Previous,
    ) -> Result<Self> {
        Self::build_pinned(store, previous, None)
    }

    pub(super) fn build_pinned(
        store: &Store,
        previous: crate::sql::data_tests::scope::Previous,
        history: Option<&super::history::Inputs<'_>>,
    ) -> Result<Self> {
        let mut batch = Self {
            previous,
            model: store.saved_revision()?.to_string(),
            ..Default::default()
        };
        super::history::append(store, &mut batch, history)?;
        super::derived::append(store, &mut batch)?;
        let mut physical = BTreeSet::new();
        for (binding, entry, cause) in store.bindings_with_causes(BindingKind::Table)? {
            let Contract::Representation(r) = entry.contract else {
                continue;
            };
            if let Some((database, table)) = r.storage.table() {
                physical.insert((database.to_owned(), table.to_owned()));
            }
            match cause {
                None => super::table_tests(store, &binding, &r, &mut Vec::new(), Some(&mut batch))?,
                Some(cause) if cause.invalidates_data_test() => return Err(cause),
                Some(cause) => {
                    batch.test(super::invalid_table(store, &binding, &r, cause)?, vec![])?
                }
            }
        }
        // Prefer a complete unfiltered scan already needed by a test, even
        // when an earlier publication of that same address has a row inverse.
        for (database, table) in physical {
            if let Some(source) = batch.full_count(&database, &table)? {
                let key = address(&database, &table);
                let id = fingerprint(&("physical_rows", &database, &table))?;
                batch.add_job(Job {
                    id: id.clone(),
                    sql: crate::sql::data_tests::full_count(&database, &table)?,
                    parameters: vec![],
                    inputs: BTreeMap::from([(key, id)]),
                    columns: vec![Counter {
                        column: "C0".into(),
                        source,
                    }],
                });
            }
        }
        super::crosschecks::append(store, &mut batch)?;
        batch.pinned.clear();
        batch.finish_comparisons();
        batch.finish_coverage();
        super::evidence::append(store, &mut batch)?;
        batch.checks.sort_by(|a, b| a.id.cmp(&b.id));
        batch.jobs.sort_by(|a, b| a.id.cmp(&b.id));
        batch.ids.clear();
        batch.physical.clear();
        Ok(batch)
    }

    pub(crate) fn manifest(&self, scope: AccessScope, slice: Option<String>) -> StatisticsManifest {
        StatisticsManifest {
            version: FORMAT_VERSION,
            compiler: crate::ENGINE_HASH.into(),
            model: self.model.clone(),
            dialect: typeql_protocol::refresh::SchemaProfile::Snowflake
                .as_str()
                .into(),
            scope,
            slice,
            checks: self.checks.clone(),
            jobs: self.jobs.clone(),
            subsets: self.subsets.clone(),
            coverage: self.coverage.clone(),
        }
    }

    pub(crate) fn full_count(
        &mut self,
        database: &str,
        table: &str,
    ) -> Result<Option<CounterSource>> {
        if !self.physical.insert((database.into(), table.into())) {
            return Ok(None);
        }
        let key = ObservationKey::Physical {
            database: database.into(),
            table: table.into(),
        };
        Ok(Some(CounterSource::Observation {
            fingerprint: fingerprint(&key)?,
            key,
            prerequisites: vec![],
            origin: Origin::FullCount,
        }))
    }

    pub(crate) fn add_check(&mut self, check: Check) {
        self.checks.push(check);
    }

    pub(crate) fn history_compares(&self, binding: &str, label: &str) -> bool {
        self.pinned
            .get(binding)
            .is_some_and(|checks| checks.slots.contains(label))
    }

    // A physical name alone cannot identify a checked equation. In
    // particular two full bindings may read the same physical column.
    pub(super) fn pin_population(
        &mut self,
        rows: &super::TestRelation<'_>,
        columns: BTreeSet<String>,
    ) {
        let mut pinned = Pinned::default();
        for column in columns {
            let mut matching = rows
                .equations
                .iter()
                .filter(|slot| slot.column.as_ref() == Some(&column));
            if let (Some(slot), None) = (matching.next(), matching.next()) {
                pinned.slots.insert(slot.label.clone());
            }
        }
        self.pinned.insert(rows.binding.into(), pinned);
    }

    pub(crate) fn add_job(&mut self, job: Job) {
        self.jobs.push(job);
    }

    pub(crate) fn add_summary(&mut self, binding: &str, job: Job) {
        self.summaries.insert(binding.into(), job);
    }

    pub(super) fn coverage(
        &mut self,
        store: &Store,
        rows: &super::TestRelation<'_>,
        role: Role,
        id: &str,
        evidence: &Evidence,
    ) -> Result<()> {
        let r = rows.representation;
        if r.optional {
            return Ok(());
        }
        let proof = match self.proofs.entry(rows.binding.into()) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                let (database, table) = r.storage.table().ok_or("physical table expected")?;
                let domain = store
                    .cell_dimension_domain(&r.domain.cell(store)?)?
                    .ok_or("missing table domain")?;
                entry.insert(Proof {
                    population: (database.into(), table.into(), domain.key()?.to_string()),
                    ..Default::default()
                })
            }
        };
        proof.record(role, id, matches!(evidence, Evidence::Sql { .. }));
        Ok(())
    }

    fn finish_coverage(&mut self) {
        let mut populations = BTreeMap::<_, BTreeSet<String>>::new();
        for (binding, proof) in std::mem::take(&mut self.proofs) {
            let population = proof.population.clone();
            let checks = proof.prerequisites();
            if checks.is_empty() {
                continue;
            }
            populations
                .entry(population)
                .or_default()
                .extend(checks.iter().cloned());
            let Some(summary) = self.summaries.get_mut(&binding) else {
                continue;
            };
            // The job fingerprint includes the final prerequisites. A run
            // from before a new obligation cannot supply N via --statistics.
            for counter in &mut summary.columns {
                if let CounterSource::Observation {
                    key: ObservationKey::Logical { .. },
                    prerequisites,
                    ..
                } = &mut counter.source
                {
                    prerequisites.extend(checks.iter().cloned());
                    prerequisites.sort();
                    prerequisites.dedup();
                }
            }
        }
        self.jobs
            .extend(std::mem::take(&mut self.summaries).into_values());
        for ((database, table, population), checks) in populations {
            self.coverage.push(Coverage {
                database,
                table,
                population,
                prerequisites: checks.into_iter().collect(),
            });
        }
    }

    /// Only the two certified direct subset plans may share a counter.
    /// The observed binding fixes the direction. Each input contract fixes
    /// its domain, key, selection, row expressions and inverse.
    pub(super) fn comparison(
        &mut self,
        plan: Plan,
        direct_subset: Option<&str>,
        inputs: BTreeMap<String, String>,
        summary: Option<String>,
        check: Check,
    ) -> Result<()> {
        let Some(summary) = summary else {
            self.add_check(check);
            return Ok(());
        };
        let id = match direct_subset {
            Some(binding) => fingerprint(&("direct_subset", binding, &inputs))?,
            None if plan == Plan::Pinned => format!("cross-{}", check.id),
            None => format!("derived-{}", check.id),
        };
        match self.comparisons.entry(id) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(Comparison {
                    plan,
                    inputs,
                    summary,
                    diagnostics: vec![check],
                });
            }
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                let comparison = entry.get_mut();
                // Prefer the pinned read in either registration order.
                if plan < comparison.plan {
                    comparison.plan = plan;
                    comparison.summary = summary;
                    comparison.diagnostics.insert(0, check);
                } else {
                    comparison.diagnostics.push(check);
                }
            }
        }
        Ok(())
    }

    /// A keyed recomputation can also prove a scalar equation whose own
    /// row lacks the operands. Keep both check identities and execute the
    /// comparison once. Never replace an executable same-row comparison.
    pub(super) fn prove_equation(&mut self, witness: &str, equation: &str) {
        let Some(comparison) = self.comparisons.get_mut(&format!("cross-{witness}")) else {
            return;
        };
        let Some(index) = self.checks.iter().position(|c| {
            c.id == equation
                && c.kind == CheckKind::Equation
                && matches!(c.evidence, Evidence::NoEvidence { .. })
        }) else {
            return;
        };
        let mut check = self.checks.swap_remove(index);
        let source = &comparison.diagnostics[0];
        check.guarantee.clone_from(&source.guarantee);
        check.declarations.clone_from(&source.declarations);
        check.unit = source.unit;
        comparison.diagnostics.push(check);
    }

    fn finish_comparisons(&mut self) {
        for (id, mut comparison) in std::mem::take(&mut self.comparisons) {
            if let Some((first, rest)) = comparison.diagnostics.split_first_mut() {
                for check in rest {
                    check.evidence = first.evidence.clone();
                }
            }
            let checks = comparison
                .diagnostics
                .iter()
                .map(|c| c.id.clone())
                .collect();
            self.checks.extend(comparison.diagnostics);
            self.jobs.push(Job {
                id,
                sql: comparison.summary,
                parameters: vec![],
                inputs: comparison.inputs,
                columns: vec![Counter {
                    column: "C0".into(),
                    source: CounterSource::Violations { checks },
                }],
            });
        }
    }

    pub(super) fn test(
        &mut self,
        test: DataTest,
        parameters: Vec<crate::sql::Parameter>,
    ) -> Result<()> {
        let (kind, unit) = match test.check.as_str() {
            "row_key" | "unit_cardinality" => (
                CheckKind::RowKey,
                if test.columns.is_empty() {
                    Unit::Groups
                } else {
                    Unit::Keys
                },
            ),
            "fact_key" => (CheckKind::FactKey, Unit::Rows),
            "not_null" => (CheckKind::NotNull, Unit::Rows),
            "value_type" => (CheckKind::ValueType, Unit::Rows),
            "fact_version" => (CheckKind::FactVersion, Unit::Rows),
            "when" => (CheckKind::When, Unit::Rows),
            "unique" => (CheckKind::Unique, Unit::Values),
            _ => return Err("unknown table check".into()),
        };
        self.ids.insert(test.id, test.fingerprint.clone());
        let evidence = match test.sql {
            Some(sql) => Evidence::Sql { sql, parameters },
            None => Evidence::NoEvidence {
                reason: test.reason.or(test.error).ok_or("missing test evidence")?,
            },
        };
        self.add_check(Check {
            id: test.fingerprint,
            kind,
            unit,
            prerequisites: vec![],
            guarantee: test.description,
            evidence,
            declarations: test
                .origin
                .into_iter()
                .map(|o| crate::lua_boundary::DeclarationLocation {
                    path: o.path,
                    line: o.line,
                })
                .collect(),
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agreeing_copies_cannot_replace_the_definition() {
        for definition_first in [true, false] {
            let mut proof = Proof::default();
            if definition_first {
                proof.record(Role::Definition, "unavailable", false);
            }
            proof.record(Role::Agreement, "copies", true);
            if !definition_first {
                proof.record(Role::Definition, "unavailable", false);
            }
            assert_eq!(
                proof.prerequisites(),
                BTreeSet::from(["copies".into(), "unavailable".into()])
            );
        }
        let mut proof = Proof::default();
        proof.record(Role::Agreement, "copies", true);
        proof.record(Role::Definition, "base_a", true);
        proof.record(Role::Definition, "base_b", true);
        proof.record(Role::Definition, "unavailable", false);
        assert_eq!(
            proof.prerequisites(),
            BTreeSet::from(["base_a".into(), "base_b".into(), "copies".into()])
        );
        assert!(Proof::default().prerequisites().is_empty());
    }

    fn register(
        batch: &mut Batch,
        plan: Plan,
        observed: &str,
        source: &str,
        id: &str,
    ) -> Result<()> {
        let inputs = BTreeMap::from([
            ("db.paid".into(), "paid".into()),
            (format!("db.{source}"), source.into()),
        ]);
        batch.comparison(
            plan,
            Some(observed),
            inputs,
            Some(format!("summary {id}")),
            Check {
                id: id.into(),
                kind: CheckKind::Subset,
                unit: Unit::Keys,
                declarations: vec![],
                guarantee: id.into(),
                prerequisites: vec![],
                evidence: Evidence::Sql {
                    sql: format!("details {id}"),
                    parameters: vec![],
                },
            },
        )
    }

    #[test]
    fn shared_subset_is_independent_of_registration_order_and_intervening_jobs() -> Result<()> {
        let build = |first: Plan, second: Plan| -> Result<_> {
            let mut batch = Batch::default();
            let id = |plan| {
                if plan == Plan::Pinned {
                    "cross"
                } else {
                    "derived"
                }
            };
            register(&mut batch, first, "paid", "deals", id(first))?;
            register(&mut batch, Plan::Pinned, "paid", "other", "independent")?;
            register(&mut batch, Plan::Pinned, "deals", "deals", "reversed")?;
            let source = batch.full_count("db", "unrelated")?.unwrap();
            batch.add_job(Job {
                id: "unrelated".into(),
                sql: "SELECT COUNT(*) AS C0 FROM db.unrelated".into(),
                parameters: vec![],
                inputs: BTreeMap::from([("db.unrelated".into(), "unrelated".into())]),
                columns: vec![Counter {
                    column: "C0".into(),
                    source,
                }],
            });
            register(&mut batch, second, "paid", "deals", id(second))?;
            batch.finish_comparisons();
            assert_eq!(batch.jobs.len(), 4);
            assert_eq!(batch.checks.len(), 4);
            let job = batch
                .jobs
                .iter()
                .find(|job| job.sql == "summary cross")
                .unwrap();
            let CounterSource::Violations { checks } = &job.columns[0].source else {
                unreachable!()
            };
            assert_eq!(checks.as_slice(), ["cross", "derived"]);
            for check in &batch.checks {
                let expected = if checks.contains(&check.id) {
                    "cross"
                } else {
                    &check.id
                };
                assert!(
                    matches!(&check.evidence, Evidence::Sql {sql, ..} if sql == &format!("details {expected}"))
                );
            }
            Ok(batch.jobs.iter().map(Job::fingerprint).collect::<Vec<_>>())
        };
        assert_eq!(
            build(Plan::Pinned, Plan::Recomputed)?,
            build(Plan::Recomputed, Plan::Pinned)?
        );
        Ok(())
    }

    #[test]
    fn coverage_follows_the_scanned_publication_including_its_subfilters() {
        let mut batch = Batch::default();
        let logical = |population: &str| Counter {
            column: population.into(),
            source: CounterSource::Observation {
                key: ObservationKey::Logical {
                    population: population.into(),
                },
                prerequisites: vec!["key".into()],
                fingerprint: population.into(),
                origin: Origin::Summary,
            },
        };
        let full = Counter {
            column: "R".into(),
            source: batch.full_count("db", "paid").unwrap().unwrap(),
        };
        let job = Job {
            id: "summary".into(),
            sql: "summary".into(),
            parameters: vec![],
            inputs: BTreeMap::new(),
            columns: vec![full, logical("paid"), logical("large_paid")],
        };
        let old = job.fingerprint();
        batch.add_summary("paid", job);
        for binding in ["paid", "other"] {
            let mut proof = Proof {
                population: ("db".into(), binding.into(), "paid".into()),
                ..Default::default()
            };
            proof.record(Role::Definition, "missing", false);
            if binding == "paid" {
                proof.record(Role::Agreement, "cross", true);
                proof.record(Role::Definition, "derived", true);
            }
            batch.proofs.insert(binding.into(), proof);
        }
        batch.finish_coverage();
        assert_ne!(old, batch.jobs[0].fingerprint());
        for column in &batch.jobs[0].columns {
            let CounterSource::Observation { prerequisites, .. } = &column.source else {
                unreachable!()
            };
            if column.column == "R" {
                assert!(prerequisites.is_empty());
            } else {
                assert_eq!(prerequisites.as_slice(), ["cross", "derived", "key"]);
            }
        }
        // A missing witness still matters to the bound even in the
        // absence of an N counter for this other publication.
        assert_eq!(batch.coverage[0].table, "other");
        assert_eq!(batch.coverage[0].prerequisites, ["missing"]);
    }
}
