//! A template for one immutable publication. It contains neither source versions
//! nor access information. Those belong to the consumer's particular run.
use super::{fingerprint, DataTest, Representation, Result, Store};
use crate::statistics::*;
use crate::storage::bindings::{BindingKind, Contract};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(crate) struct Batch {
    model: String,
    pub(crate) checks: Vec<Check>,
    pub(crate) jobs: Vec<Job>,
    pub(crate) subsets: Vec<Subset>,
    pub(crate) ids: BTreeMap<String, String>,
    physical: BTreeSet<(String, String)>,
    // Publication identities, not physical addresses or the target of an N.
    // A summary may also count several further filters of this population.
    summaries: BTreeMap<String, usize>,
    proofs: BTreeMap<String, Proof>,
    coverage: Vec<Coverage>,
    direct_subsets: BTreeMap<BTreeMap<String, String>, (usize, usize)>,
}

struct Proof {
    population: (String, String, String),
    checks: Vec<String>,
    missing: Option<String>,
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
    let contract = fingerprint(&(
        binding,
        &r.storage,
        r.optional,
        r.max_lag,
        r.domain.cell(store)?,
        r.selection.cell(store)?,
        r.row.as_ref().map(|c| c.cell(store)).transpose()?,
        r.slots.as_ref().map(|c| c.cell(store)).transpose()?,
        r.row_inverse
            .iter()
            .map(|c| c.cell(store))
            .collect::<Result<Vec<_>>>()?,
    ))?;
    Ok(BTreeMap::from([(address(database, table), contract)]))
}

impl Batch {
    pub(crate) fn build(store: &Store) -> Result<Self> {
        let mut batch = Self {
            model: store.saved_revision()?.to_string(),
            ..Default::default()
        };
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
        super::derived::append(store, &mut batch)?;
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
            dialect: "snowflake".into(),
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
    pub(crate) fn add_job(&mut self, job: Job) {
        self.jobs.push(job);
    }

    pub(crate) fn add_summary(&mut self, binding: &str, job: Job) {
        self.summaries.insert(binding.into(), self.jobs.len());
        self.add_job(job);
    }

    pub(super) fn coverage(
        &mut self,
        store: &Store,
        rows: &super::TestRelation<'_>,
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
                    checks: vec![],
                    missing: None,
                })
            }
        };
        if matches!(evidence, Evidence::Sql { .. }) {
            proof.checks.push(id.into());
        } else {
            proof.missing = Some(id.into());
        }
        Ok(())
    }

    fn finish_coverage(&mut self) {
        self.direct_subsets.clear();
        let mut populations = BTreeMap::<_, BTreeSet<String>>::new();
        for (binding, mut proof) in std::mem::take(&mut self.proofs) {
            // No independent comparison is required of a lone nominal
            // source. A derived copy needs a witness. Every executable
            // comparison can refute it, even when another one passed.
            if proof.checks.is_empty() {
                proof.checks.extend(proof.missing);
            }
            populations
                .entry(proof.population)
                .or_default()
                .extend(proof.checks.iter().cloned());
            let Some(&summary) = self.summaries.get(&binding) else {
                continue;
            };
            // The job fingerprint includes the final prerequisites. A run
            // from before a new obligation cannot supply N via --statistics.
            for counter in &mut self.jobs[summary].columns {
                if let CounterSource::Observation {
                    key: ObservationKey::Logical { .. },
                    prerequisites,
                    ..
                } = &mut counter.source
                {
                    prerequisites.extend(proof.checks.iter().cloned());
                    prerequisites.sort();
                    prerequisites.dedup();
                }
            }
        }
        self.summaries.clear();
        for ((database, table, population), checks) in populations {
            self.coverage.push(Coverage {
                database,
                table,
                population,
                prerequisites: checks.into_iter().collect(),
            });
        }
    }

    /// Only for a direct, non-optional subset over a nominal base. The
    /// resolved input contracts include both bindings and their domains,
    /// so the direction of the comparison is unambiguous.
    pub(super) fn direct_subset(&mut self, inputs: &BTreeMap<String, String>) {
        self.direct_subsets
            .insert(inputs.clone(), (self.jobs.len(), self.checks.len()));
    }

    pub(super) fn share_subset(
        &mut self,
        inputs: &BTreeMap<String, String>,
        id: &str,
    ) -> Option<Evidence> {
        let &(job, check) = self.direct_subsets.get(inputs)?;
        let [Counter {
            source: CounterSource::Violations { checks },
            ..
        }] = self.jobs[job].columns.as_mut_slice()
        else {
            return None;
        };
        checks.push(id.into());
        Some(self.checks[check].evidence.clone())
    }

    pub(super) fn test(
        &mut self,
        test: DataTest,
        parameters: Vec<crate::sql::Parameter>,
    ) -> Result<()> {
        let (kind, unit) = match test.check.as_str() {
            "row_key" => (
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
        for (binding, checks) in [
            ("paid", vec!["cross".into(), "derived".into()]),
            ("other", vec![]),
        ] {
            batch.proofs.insert(
                binding.into(),
                Proof {
                    population: ("db".into(), binding.into(), "paid".into()),
                    checks,
                    missing: Some("missing".into()),
                },
            );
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
