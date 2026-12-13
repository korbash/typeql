//! Reconcile independently computed rows with the last published target.
//!
//! Candidate jobs run first. The adapter materializes their keys in transaction-
//! local relations, so the patch can reuse them without repeating impact analysis.
//! Only the comparison and preservation of untouched slots may read the old target.

use super::planner::refresh_reads::{self, Candidates, RefreshReads};
use super::relation::{
    self, Clause, Dialect, From, JoinClause, JoinKey, Query, RelationRef, Select, Sql,
};
use super::{refresh_impact, refresh_input, typed_null, PhysicalType, Result};
use crate::storage::{CellId, LocalCells, Store};
use crate::CoreError;
use std::collections::{BTreeMap, BTreeSet};
use typeql_protocol::refresh::{Action, Definition, Job, JobRole};

type Column = (String, CellId, PhysicalType);
type Ctes = Vec<(String, Query)>;

pub(crate) struct Context<'a> {
    pub(crate) old: Option<&'a RefreshReads>,
    pub(crate) new: &'a RefreshReads,
    pub(crate) breaking: &'a BTreeSet<String>,
    pub(crate) changed_keys: &'a BTreeMap<String, Vec<String>>,
    pub(crate) dialect: &'a str,
    pub(crate) previous: Option<&'a Definition>,
    pub(crate) action: Action,
    pub(crate) backfill: &'a BTreeSet<String>,
    pub(crate) reevaluate_domain: bool,
}

#[derive(Default)]
pub(crate) struct Jobs {
    pub(crate) jobs: Vec<Job>,
    pub(crate) diagnostics: Vec<String>,
}

pub(crate) fn build(
    store: &Store,
    temporary: &LocalCells,
    root: &CellId,
    columns: &[Column],
    key: &[String],
    context: Context<'_>,
) -> Result<Jobs> {
    relation::with_interning(|| {
        let dialect = match context.dialect {
            "sqlite" => Dialect::Sqlite,
            "snowflake" => Dialect::Snowflake,
            other => {
                return Err(CoreError::Invalid(format!(
                    "unsupported refresh dialect {other}"
                )))
            }
        };
        let full = match context.action {
            Action::Initial | Action::Full => true,
            Action::Incremental => false,
            action => {
                return Err(CoreError::Invalid(format!(
                    "cannot prepare writes for {action:?}"
                )))
            }
        };
        let added = columns
            .iter()
            .filter_map(|(name, _, _)| {
                context
                    .previous
                    .is_some_and(|d| !d.slots.iter().any(|slot| slot.name == *name))
                    .then(|| name.clone())
            })
            .collect();
        let target = Target::new(columns, key, added)?;
        let project = |slots: &[Column], candidates: Option<&Candidates>, ctes: &mut Ctes| {
            refresh_reads::project(store, temporary, root, slots, context.new, candidates, ctes)
        };
        let mut jobs = Jobs::default();
        if !full && !key.is_empty() {
            let old = context.old.ok_or_else(|| {
                CoreError::Invalid(
                    "full_required: incremental refresh requires an old input cut".into(),
                )
            })?;
            let changed = context
                .changed_keys
                .iter()
                .map(|(address, keys)| {
                    let name = format!("temp._tq_changed_{}", address.replace('.', "_"));
                    (
                        address.clone(),
                        Candidates {
                            relation: RelationRef::Table(name),
                            keys: keys.clone(),
                        },
                    )
                })
                .collect();
            let mut ctes = Vec::new();
            let impact = refresh_impact::plan(
                store,
                temporary,
                root,
                columns,
                key,
                old,
                context.new,
                context.breaking,
                &changed,
                &mut ctes,
            )?;
            jobs.diagnostics.extend(impact.reasons);
            let fresh_keys = if context.reevaluate_domain
                || !context.backfill.is_empty()
                || !target.added.is_empty()
            {
                Some(project(&target.keys, None, &mut ctes)?)
            } else {
                None
            };
            let domain = if context.reevaluate_domain {
                target.union_keys(&mut ctes, vec![old_target(), fresh_keys.clone().unwrap()])
            } else {
                impact.domain.relation
            };
            jobs.candidates(&target, &ctes, dialect, None, domain)?;
            for (name, _, _) in target.slots() {
                let keys = if context.backfill.contains(name) || target.added.contains(name) {
                    jobs.diagnostics
                        .push(format!("{name}: backfill over the complete new domain"));
                    fresh_keys.clone().unwrap()
                } else {
                    impact
                        .slots
                        .get(name)
                        .ok_or_else(|| {
                            CoreError::Internal(format!("missing refresh candidates for {name}"))
                        })?
                        .relation
                        .clone()
                };
                jobs.candidates(&target, &ctes, dialect, Some(name.clone()), keys)?;
            }
            jobs.diagnostics.push(
                "Compute each measure from all current observations of its candidate groups."
                    .into(),
            );
        } else if !full {
            // Unit has a single possible key. Its aggregate always needs the
            // entire current input, even when the last observation disappears.
            jobs.diagnostics.push(
                "Unit: recompute the single result and compare it with its predecessor.".into(),
            );
        }
        let mut ctes = Vec::new();
        let patch = target.patch(&mut ctes, full, project)?;
        jobs.jobs.push(Job {
            id: "patch".into(),
            role: JobRole::Patch { batch: None },
            sql: relation::print_for(&ctes, &patch, dialect)?,
        });
        Ok(jobs)
    })
}

impl Jobs {
    fn candidates(
        &mut self,
        target: &Target<'_>,
        ctes: &Ctes,
        dialect: Dialect,
        slot: Option<String>,
        source: RelationRef,
    ) -> Result<()> {
        let query = target.read_keys(source).query();
        self.jobs.push(Job {
            id: slot
                .as_ref()
                .map_or_else(|| "domain".into(), |s| format!("slot:{s}")),
            role: JobRole::Candidates { slot },
            sql: relation::print_for(ctes, &query, dialect)?,
        });
        Ok(())
    }
}

fn old_target() -> RelationRef {
    RelationRef::Table("temp._tq_old".into())
}

fn stage(ctes: &mut Ctes, query: Query) -> RelationRef {
    let name = format!("__typeql_refresh_write_{}", ctes.len());
    ctes.push((name.clone(), query));
    RelationRef::Cte(name)
}

struct Target<'a> {
    columns: &'a [Column],
    keys: Vec<Column>,
    added: BTreeSet<String>,
    marker: String,
}

impl<'a> Target<'a> {
    fn new(columns: &'a [Column], key: &[String], added: BTreeSet<String>) -> Result<Self> {
        let keys = key
            .iter()
            .map(|name| {
                columns
                    .iter()
                    .find(|c| &c.0 == name)
                    .cloned()
                    .ok_or_else(|| CoreError::Invalid(format!("unknown refresh key column {name}")))
            })
            .collect::<Result<_>>()?;
        let mut marker = "__typeql_present".to_owned();
        while columns.iter().any(|c| c.0.eq_ignore_ascii_case(&marker)) {
            marker.push('_');
        }
        Ok(Self {
            columns,
            keys,
            added,
            marker,
        })
    }

    fn slots(&self) -> impl Iterator<Item = &Column> {
        self.columns
            .iter()
            .filter(|col| !self.keys.iter().any(|k| k.0 == col.0))
    }

    fn read_keys(&self, source: RelationRef) -> Select {
        let mut select = Select::new(
            self.keys
                .iter()
                .map(|(name, _, ty)| Sql::column("k", name, *ty, true).aliased(name))
                .collect(),
        );
        select.from = Some(From::aliased(source, "k"));
        select
    }

    /// All sources here have at most one row per key. Deduplicate *keys*
    /// between sources, never observations contributing to an aggregate.
    fn union_keys(&self, ctes: &mut Ctes, sources: Vec<RelationRef>) -> RelationRef {
        let inputs = sources
            .into_iter()
            .map(|source| self.read_keys(source).query())
            .collect();
        let all = stage(ctes, Query::union(inputs, true));
        let mut select = self.read_keys(all);
        select.clauses.push(Clause::Group(
            self.keys
                .iter()
                .map(|(name, _, ty)| Sql::column("k", name, *ty, true))
                .collect(),
        ));
        stage(ctes, select.query())
    }

    fn marked<'b>(
        &self,
        ctes: &mut Ctes,
        source: RelationRef,
        columns: impl IntoIterator<Item = &'b Column>,
    ) -> RelationRef {
        let mut projection = columns
            .into_iter()
            .map(|(name, _, ty)| Sql::column("r", name, *ty, true).aliased(name))
            .collect::<Vec<_>>();
        projection.push(Sql::bool(true).aliased(&self.marker));
        let mut select = Select::new(projection);
        select.from = Some(From::aliased(source, "r"));
        stage(ctes, select.query())
    }

    /// A nullable tuple component, even one NULL in every row, is still
    /// part of the key. Presence always comes from a distinct join witness.
    fn join(&self, select: &mut Select, right: RelationRef, alias: &str) -> Sql {
        let keys = if self.keys.is_empty() {
            vec![JoinKey {
                probe: Sql::bool(true),
                column: self.marker.clone(),
                null_safe: false,
            }]
        } else {
            self.keys
                .iter()
                .map(|(name, _, ty)| JoinKey {
                    probe: Sql::column("k", name, *ty, true),
                    column: name.clone(),
                    null_safe: true,
                })
                .collect()
        };
        select.joins.push(JoinClause::keys(right, alias, keys));
        Sql::column(alias, &self.marker, PhysicalType::Bool, true).is_null(true)
    }

    fn patch(
        &self,
        ctes: &mut Ctes,
        full: bool,
        project: impl Fn(&[Column], Option<&Candidates>, &mut Ctes) -> Result<RelationRef>,
    ) -> Result<Query> {
        let old = self.marked(
            ctes,
            old_target(),
            self.columns.iter().filter(|c| !self.added.contains(&c.0)),
        );
        let mut select = Select::new(Vec::new());
        let mut computed = BTreeMap::new();
        let (was, is) = if full || self.keys.is_empty() {
            let current = project(self.columns, None, ctes)?;
            let fresh = self.marked(ctes, current, self.columns);
            if !self.keys.is_empty() {
                let keys = self.union_keys(ctes, vec![old.clone(), fresh.clone()]);
                select.from = Some(From::aliased(keys, "k"));
            } else {
                // One possible Unit, with independent presence on each side.
                let unit = stage(
                    ctes,
                    Select::new(vec![Sql::bool(true).aliased(&self.marker)]).query(),
                );
                select.from = Some(From::aliased(unit, "k"));
            }
            let was = self.join(&mut select, old, "prior");
            let is = self.join(&mut select, fresh, "fresh");
            (was, is)
        } else {
            let candidates = |relation| Candidates {
                relation,
                keys: self.keys.iter().map(|c| c.0.clone()).collect(),
            };
            let domain = candidates(RelationRef::Table("temp._tq_candidates".into()));
            let slots = self
                .slots()
                .map(|slot| {
                    (
                        slot,
                        RelationRef::Table(format!("temp._tq_candidates_{}", slot.0)),
                    )
                })
                .collect::<Vec<_>>();
            let mut scope = vec![domain.relation.clone()];
            scope.extend(slots.iter().map(|(_, keys)| keys.clone()));
            select.from = Some(From::aliased(self.union_keys(ctes, scope), "k"));

            let current = project(&self.keys, Some(&domain), ctes)?;
            let fresh = self.marked(ctes, current, &self.keys);
            let tested = self.marked(ctes, domain.relation, &self.keys);
            let was = self.join(&mut select, old.clone(), "prior");
            let on_domain = self.join(&mut select, tested, "tested");
            let present = self.join(&mut select, fresh.clone(), "fresh");
            // Outside A(D) membership cannot have changed. Such keys may
            // nevertheless need a new measure.
            let is = Sql::case([(on_domain, present)], was.clone());

            // Definition changes can add keys beyond the data-only impact
            // of a particular slot. Every insertion must compute every slot.
            let mut inserts = self.read_keys(fresh);
            let existed = self.join(&mut inserts, old, "prior");
            inserts.clauses.push(Clause::Where(vec![Sql::unary(
                relation::Unary::Not,
                existed,
                true,
            )]));
            let inserted = stage(ctes, inserts.query());
            for (index, (slot, keys)) in slots.into_iter().enumerate() {
                let evaluate = candidates(self.union_keys(ctes, vec![keys, inserted.clone()]));
                let mut columns = self.keys.clone();
                columns.push(slot.clone());
                let current = project(&columns, Some(&evaluate), ctes)?;
                let values = self.marked(ctes, current, &columns);
                let alias = format!("measure_{index}");
                let evaluated = self.join(&mut select, values, &alias);
                computed.insert(
                    &slot.0,
                    (evaluated, Sql::column(&alias, &slot.0, slot.2, true)),
                );
            }
            (was, is)
        };

        let values = self.columns.iter().map(|(name, _, ty)| {
            let added = self.added.contains(name);
            let old = if added {
                typed_null(*ty)
            } else {
                Sql::column("prior", name, *ty, true)
            };
            let new = match computed.get(name) {
                // Computation is witnessed by a joined *row*, never by a
                // non-null value. A newly computed NULL clears the old slot.
                Some((evaluated, value)) => {
                    Sql::case([(evaluated.clone(), value.clone())], old.clone())
                }
                None if full || self.keys.is_empty() => Sql::column("fresh", name, *ty, true),
                None => Sql::column("k", name, *ty, true),
            };
            (name.clone(), old, new, added)
        });
        let (projection, write) = refresh_input::patch(was, is, values, full);
        select.projection = projection;
        select.clauses.push(Clause::Where(vec![write]));
        Ok(select.query())
    }
}

#[cfg(test)]
mod tests;
