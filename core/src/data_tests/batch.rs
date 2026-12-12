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
                Some(cause) if cause.invalidates_command() => return Err(cause),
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
