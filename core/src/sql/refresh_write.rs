//! Reconcile independently computed rows with the last published target.
//!
//! Candidate jobs run first. The adapter materializes their keys in transaction-
//! local relations, so the patch can reuse them without repeating impact analysis.
//! Only the comparison and preservation of untouched slots may read the old target.

use super::planner::refresh_reads::{self, Candidates, RefreshReads};
pub(crate) use super::relation::Dialect;
use super::relation::{self, Clause, From, JoinClause, JoinKey, Query, RelationRef, Select, Sql};
use super::{refresh_impact, refresh_input, typed_null, PhysicalType, Result};
use crate::storage::{CellId, LocalCells, Store};
use crate::CoreError;
use std::collections::{BTreeMap, BTreeSet};
use typeql_protocol::refresh::{Action, Address, Definition, Job, JobRole, Stage};

type Column = (String, CellId, PhysicalType);
type Ctes = Vec<(String, Query)>;

pub(crate) struct Context<'a> {
    pub(crate) old: Option<&'a RefreshReads>,
    pub(crate) new: &'a RefreshReads,
    pub(crate) breaking: &'a BTreeSet<String>,
    pub(crate) changed_keys: &'a BTreeMap<String, (&'a Address, Vec<String>)>,
    pub(crate) dialect: Dialect,
    pub(crate) previous: Option<&'a Definition>,
    pub(crate) action: Action,
    pub(crate) backfill: &'a BTreeSet<String>,
    pub(crate) reevaluate_domain: bool,
    pub(crate) numeric_choices: &'a BTreeSet<String>,
    pub(crate) prove_order: bool,
}

#[derive(Default)]
pub(crate) struct Jobs {
    pub(crate) order_independent: bool,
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
        let dialect = context.dialect;
        let full = match context.action {
            Action::Initial | Action::Full => true,
            Action::Incremental | Action::Verify => false,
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
        let sensitive =
            |name: &String| dialect == Dialect::Sqlite && context.numeric_choices.contains(name);
        let project = |slots: &[Column], candidates: Option<&Candidates>, ctes: &mut Ctes| {
            // Both a narrower recovery and a candidate join can change
            // input order. Plan sensitive values as in a full calculation,
            // then retain just this scope's columns in Target::marked.
            let (slots, candidates) = if slots.iter().any(|slot| sensitive(&slot.0)) {
                (columns, None)
            } else {
                (slots, candidates)
            };
            refresh_reads::project(store, temporary, root, slots, context.new, candidates, ctes)
        };
        let mut jobs = Jobs::default();
        let all_new = context.reevaluate_domain
            && target
                .slots()
                .all(|slot| context.backfill.contains(&slot.0) || target.added.contains(&slot.0));
        // A logical journal cannot reconstruct scan order. Even an update of
        // an unrelated field can change which of 1 and 1.0 names a group.
        let numeric_image = key.iter().any(sensitive);
        let verify = context.action == Action::Verify;
        let scopes = if verify {
            jobs.diagnostics.push(
                "An ordinary SQLite snapshot does not pin scan order. Verify the current result against the stored rows before confirming the existing version.".into(),
            );
            Vec::new()
        } else if !full && !key.is_empty() && (all_new || numeric_image) {
            // A redefined intermediate may no longer implement the old
            // equations. Compare the stored target to the new domain without
            // evaluating today's formulas against yesterday's input layout.
            let mut ctes = Vec::new();
            let fields = if numeric_image { columns } else { &target.keys };
            let fresh = project(fields, None, &mut ctes)?;
            let domain = target.union_keys(&mut ctes, vec![old_target(dialect), fresh.clone()]);
            let slots = target
                .slots()
                .map(|slot| {
                    let keys =
                        if context.backfill.contains(&slot.0) || target.added.contains(&slot.0) {
                            &fresh
                        } else {
                            &domain
                        };
                    (slot, keys.clone())
                })
                .collect();
            let scopes = jobs.candidates(&target, &ctes, dialect, domain, slots)?;
            if numeric_image {
                jobs.diagnostics.push(
                    "SQLite may select a different numeric group key or extremum after input reordering. Compare the stored and current domains with all their slots.".into(),
                );
                // Staged keys report the coverage. Compute the current rows
                // together, without introducing a join that can change order.
                Vec::new()
            } else {
                jobs.diagnostics.push(
                    "Recheck the stored and current domains and backfill all current slots.".into(),
                );
                scopes
            }
        } else if !full && !key.is_empty() {
            let old = context.old.ok_or_else(|| {
                CoreError::Invalid(
                    "full_required: incremental refresh requires an old input cut".into(),
                )
            })?;
            let changed = context
                .changed_keys
                .iter()
                .map(|(scan, (address, keys))| {
                    let name = dialect.stage(Stage::Changed(address));
                    (
                        scan.clone(),
                        Candidates {
                            relation: RelationRef::Table(name),
                            keys: keys.clone(),
                        },
                    )
                })
                .collect();
            let backfill = context
                .backfill
                .union(&target.added)
                .filter(|name| !key.contains(name))
                .cloned()
                .collect::<BTreeSet<_>>();
            let mut complete_slots = backfill.clone();
            complete_slots.extend(
                target
                    .slots()
                    .filter(|s| sensitive(&s.0))
                    .map(|s| s.0.clone()),
            );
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
                &complete_slots,
                &mut ctes,
            )?;
            jobs.diagnostics.extend(impact.reasons);
            let mut fresh_keys = None::<RelationRef>;
            let mut current_keys = |ctes: &mut Ctes| -> Result<RelationRef> {
                if let Some(keys) = &fresh_keys {
                    return Ok(keys.clone());
                }
                let keys = project(&target.keys, None, ctes)?;
                fresh_keys = Some(keys.clone());
                Ok(keys)
            };
            let union = if context.reevaluate_domain || complete_slots != backfill {
                let new_keys = current_keys(&mut ctes)?;
                Some(target.union_keys(&mut ctes, vec![old_target(dialect), new_keys]))
            } else {
                None
            };
            let domain = if context.reevaluate_domain {
                union
                    .clone()
                    .expect("membership recheck needs both domains")
            } else {
                impact.domain.relation
            };
            let mut slots = Vec::new();
            for slot in target.slots() {
                let name = &slot.0;
                let keys = if backfill.contains(name) {
                    jobs.diagnostics
                        .push(format!("{name}: backfill over the complete new domain"));
                    current_keys(&mut ctes)?
                } else if sensitive(name) {
                    jobs.diagnostics.push(format!(
                        "SQLite input order can change the numeric result of {name}. Compare this slot on the complete domain."
                    ));
                    union
                        .clone()
                        .expect("numeric comparisons need both domains")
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
                slots.push((slot, keys));
            }
            jobs.diagnostics.push(
                "Compute each measure from all current observations of its candidate groups."
                    .into(),
            );
            jobs.candidates(&target, &ctes, dialect, domain, slots)?
        } else {
            // Unit has a single possible key. Its aggregate always needs the
            // entire current input, even when the last observation disappears.
            if !full {
                jobs.diagnostics.push(
                    "Unit: recompute the single result and compare it with its predecessor.".into(),
                );
            }
            Vec::new()
        };
        let mut ctes = Vec::new();
        let patch = target.patch(&mut ctes, dialect, full, &scopes, project)?;
        // Narrow projections can choose other implementations than the
        // complete projection inspected at discovery. Certify the actual
        // computations used to populate this publication.
        jobs.order_independent = context.prove_order && refresh_reads::order_independent(&ctes);
        let (id, role, query) = if verify {
            // The same comparison predicate witnesses a mismatch. Neither
            // values nor a writable patch cross the verification boundary.
            let check = patch.map_selects(&mut |mut select| {
                select.projection =
                    vec![Sql::text("stored result differs, use --full").aliased("violation")];
                select.clauses.push(Clause::Limit(1));
                select
            });
            ("verify_snapshot", JobRole::Check, check)
        } else {
            ("patch", JobRole::Patch { batch: None }, patch)
        };
        jobs.jobs.push(Job {
            id: id.into(),
            role,
            sql: relation::print_for(&ctes, &query, dialect)?,
        });
        Ok(jobs)
    })
}

/// The first scope is the membership check. Each additional scope is a
/// different candidate set. All columns in one scope use the same new rows.
struct Scope {
    keys: RelationRef,
    columns: Vec<Column>,
}

fn candidate_table(dialect: Dialect, slot: Option<&str>) -> RelationRef {
    RelationRef::Table(dialect.stage(Stage::Candidates(slot)))
}

impl Jobs {
    fn candidates(
        &mut self,
        target: &Target<'_>,
        ctes: &[(String, Query)],
        dialect: Dialect,
        domain: RelationRef,
        slots: Vec<(&Column, RelationRef)>,
    ) -> Result<Vec<Scope>> {
        // Keep per-slot reporting. Only the first reader executes the
        // impact query. Further readers use its staged keys, and the patch
        // projects their measures together. Equality here is identity of
        // a key relation on this request, never text or estimated counts.
        let mut staged = BTreeMap::<RelationRef, usize>::new();
        let mut scopes = Vec::<Scope>::new();
        let readers = std::iter::once((None, domain))
            .chain(slots.into_iter().map(|(slot, keys)| (Some(slot), keys)));
        for (column, source) in readers {
            let slot = column.map(|c| c.0.clone());
            let (index, sql) = if let Some(&index) = staged.get(&source) {
                let query = target.read_keys(scopes[index].keys.clone()).query();
                (index, relation::print_for(&[], &query, dialect)?)
            } else {
                let index = scopes.len();
                staged.insert(source.clone(), index);
                scopes.push(Scope {
                    keys: candidate_table(dialect, slot.as_deref()),
                    columns: target.keys.clone(),
                });
                let query = target.read_keys(source).query();
                (index, relation::print_for(ctes, &query, dialect)?)
            };
            if let Some(column) = column {
                scopes[index].columns.push(column.clone());
            }
            self.jobs.push(Job {
                id: slot
                    .as_ref()
                    .map_or_else(|| "domain".into(), |s| format!("slot:{s}")),
                role: JobRole::Candidates { slot },
                sql,
            });
        }
        Ok(scopes)
    }
}

fn old_target(dialect: Dialect) -> RelationRef {
    RelationRef::Table(dialect.stage(Stage::Old))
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
        dialect: Dialect,
        full: bool,
        scopes: &[Scope],
        project: impl Fn(&[Column], Option<&Candidates>, &mut Ctes) -> Result<RelationRef>,
    ) -> Result<Query> {
        let old = self.marked(
            ctes,
            old_target(dialect),
            self.columns.iter().filter(|c| !self.added.contains(&c.0)),
        );
        let mut select = Select::new(Vec::new());
        let mut computed = BTreeMap::new();
        // A complete comparison still writes only differences unless the
        // caller explicitly requested a full physical rewrite.
        let complete = full || self.keys.is_empty() || scopes.is_empty();
        let (was, is) = if complete {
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
            let (membership, measures) = scopes.split_first().ok_or_else(|| {
                CoreError::Internal("missing refresh membership candidates".into())
            })?;
            let domain = candidates(membership.keys.clone());
            let keys = if measures.is_empty() {
                domain.relation.clone()
            } else {
                self.union_keys(ctes, scopes.iter().map(|s| s.keys.clone()).collect())
            };
            select.from = Some(From::aliased(keys, "k"));

            let current = project(&membership.columns, Some(&domain), ctes)?;
            let fresh = self.marked(ctes, current, &membership.columns);
            let was = self.join(&mut select, old.clone(), "prior");
            let present = self.join(&mut select, fresh.clone(), "fresh");
            // Grouping the candidate union may retain either representation
            // of a numeric key. Only the current projection can supply the
            // new value. Outside the membership candidates it is unchanged.
            for (name, _, ty) in &self.keys {
                if ty.has_numeric_classes() {
                    computed.insert(
                        name.clone(),
                        (present.clone(), Sql::column("fresh", name, *ty, true)),
                    );
                }
            }
            let mut record = |scope: &Scope, evaluated: &Sql, alias: &str| {
                for (name, _, ty) in &scope.columns[self.keys.len()..] {
                    computed.insert(
                        name.clone(),
                        (evaluated.clone(), Sql::column(alias, name, *ty, true)),
                    );
                }
            };
            record(membership, &present, "fresh");
            // Outside A(D) membership cannot have changed. Such keys may
            // nevertheless need a new measure.
            if measures.is_empty() {
                (was, present)
            } else {
                let tested = self.marked(ctes, domain.relation, &self.keys);
                let on_domain = self.join(&mut select, tested, "tested");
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
                for (index, scope) in measures.iter().enumerate() {
                    let evaluate = candidates(
                        self.union_keys(ctes, vec![scope.keys.clone(), inserted.clone()]),
                    );
                    let current = project(&scope.columns, Some(&evaluate), ctes)?;
                    let values = self.marked(ctes, current, &scope.columns);
                    let alias = format!("measure_{index}");
                    let evaluated = self.join(&mut select, values, &alias);
                    record(scope, &evaluated, &alias);
                }
                (was, is)
            }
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
                None if complete => Sql::column("fresh", name, *ty, true),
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
