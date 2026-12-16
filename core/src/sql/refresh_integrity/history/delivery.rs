//! A protected prefix already satisfies the same checks. Appending a
//! revision can add an inverse value and can invalidate links to current().
//! Keep every observation of the requested IDs until after tip selection.
use super::*;
use crate::{operations::Evaluation, semantic_plan::subject};

#[cfg(test)]
mod tests;

fn project(rows: RelationRef, columns: &[Column]) -> Select {
    let mut select = Select::new(columns.iter().map(|c| read("r", c).aliased(&c.0)).collect());
    select.from = Some(From::aliased(rows, "r"));
    select
}

/// 'wanted' is grouped by the entire typed key. Matching that set must
/// neither multiply identical observations nor collapse distinct revisions.
fn matching(
    rows: &RelationRef,
    columns: &[Column],
    probes: &[Column],
    wanted: &str,
    null_safe: bool,
) -> Query {
    let mut select = project(rows.clone(), columns);
    select.joins.push(JoinClause::Equal {
        target: From::aliased(RelationRef::Cte(wanted.into()), "w"),
        keys: keys("r", probes)
            .into_iter()
            .map(|key| JoinKey { null_safe, ..key })
            .collect(),
        inner: true,
    });
    select.query()
}

pub(super) fn inverse_rows(
    ctes: &mut crosschecks::Ctes,
    sql: Dialect,
    archive: &Archive,
    columns: &[Column],
    tag: &Column,
    version: i64,
) -> RelationRef {
    // Only a new pair can collide with another state. Probe the complete
    // post-append population on its branch, including nullable tuple roles.
    let values = group_keys(
        RelationRef::Table(sql.stage(Stage::Changed(&archive.address))),
        columns,
        count().aliased("n"),
        Some(Sql::binary(
            Operator::Equal,
            read("s", tag),
            Sql::int(version),
            true,
        )),
    );
    ctes.push(("new_values".into(), values));
    let mut projection = columns.to_vec();
    projection.push(tag.clone());
    ctes.push((
        "matches".into(),
        matching(&archive.rows, &projection, columns, "new_values", true),
    ));
    RelationRef::Cte("matches".into())
}

pub(super) struct References<'a> {
    pub archive: &'a Archive,
    pub target: &'a Archive,
    pub target_key: &'a [Column],
    pub probe: &'a [Column],
    pub state: &'a [Column],
    pub kind: Kind,
}

impl References<'_> {
    fn reverse(&self, staged: &Address) -> bool {
        self.archive.address != *staged
            || self.target.address == *staged && self.kind == Kind::Current
    }

    /// Keep the executor's point reads aligned with restrict(). An incoming
    /// link may only name a changed target, so the complete set of changed
    /// keys also covers every matched row needed on the target side.
    pub(super) fn probes(
        &self,
        staged: &Address,
        probes: &mut BTreeSet<crate::refresh::HistoryProbe>,
    ) {
        let mut add = |archive: &Archive, columns: &[Column], local: &[Column], changed| {
            probes.insert(crate::refresh::HistoryProbe {
                address: archive.address.clone(),
                columns: columns.iter().map(|c| c.0.clone()).collect(),
                local_fields: local.iter().map(|c| c.0.clone()).collect(),
                changed,
                null_safe: false,
                version: None,
            });
        };
        if self.archive.address == *staged {
            add(self.target, self.target_key, self.probe, false);
        }
        if self.reverse(staged) {
            add(self.archive, self.probe, self.target_key, true);
            add(self.target, self.target_key, self.target_key, true);
        }
    }

    /// A current reference can be invalidated before either history catches
    /// up. An overlap is a temporary readiness failure. The external tail
    /// cannot establish membership, nor may we fold it to its final state.
    pub(super) fn pending(
        &self,
        sql: Dialect,
        staged: &Address,
        batch: u64,
        index: usize,
    ) -> Result<Option<Job>> {
        if self.kind != Kind::Current || self.target.address == self.archive.address {
            return Ok(None);
        }
        let (address, input, local_key, external_key) = if self.archive.address == *staged {
            (
                &self.target.address,
                Stage::Delivery(batch),
                self.probe,
                self.target_key,
            )
        } else {
            (
                &self.archive.address,
                Stage::Changed(staged),
                self.target_key,
                self.probe,
            )
        };
        let touched = group_keys(
            RelationRef::Table(sql.stage(input)),
            local_key,
            count().aliased("n"),
            None,
        );
        let mut overlap = Select::new(vec![Sql::int(1).aliased("pending")]);
        overlap.from = Some(From::aliased(
            RelationRef::Table(sql.stage(Stage::Before(address))),
            "tail",
        ));
        overlap.joins.push(JoinClause::Equal {
            target: From::aliased(RelationRef::Cte("touched".into()), "w"),
            keys: keys("tail", external_key),
            inner: true,
        });
        overlap.clauses.push(Clause::Limit(1));
        let id = format!("pending_reference_{}_{index}", address.stage_suffix());
        check(id, &vec![("touched".into(), touched)], overlap.query(), sql).map(Some)
    }

    pub(super) fn restrict(
        &self,
        ctes: &mut crosschecks::Ctes,
        sql: Dialect,
        staged: &Address,
        id: u64,
    ) -> (RelationRef, RelationRef) {
        let mut probes = Vec::new();
        let columns = [self.state, self.probe].concat();
        if self.archive.address == *staged {
            // Validate even an exact repeat and a late, losing revision.
            let raw = RelationRef::Table(sql.stage(Stage::Delivery(id)));
            probes.push(project(raw, &columns).query());
        }
        if self.reverse(staged) {
            // A previously valid reference on another row may be orphaned.
            // Self references need this side as well as the new observations.
            let changed = RelationRef::Table(sql.stage(Stage::Changed(staged)));
            ctes.push((
                "changed_keys".into(),
                group_keys(changed, self.target_key, count().aliased("n"), None),
            ));
            probes.push(matching(
                &self.archive.rows,
                &columns,
                self.probe,
                "changed_keys",
                false,
            ));
        }
        ctes.push(("referring".into(), Query::union(probes, true)));
        let referring = RelationRef::Cte("referring".into());
        ctes.push((
            "wanted".into(),
            group_keys(referring.clone(), self.probe, count().aliased("n"), None),
        ));
        ctes.push((
            "targets".into(),
            matching(
                &self.target.rows,
                &self.target.slots,
                self.target_key,
                "wanted",
                false,
            ),
        ));
        (referring, RelationRef::Cte("targets".into()))
    }
}

/// Restricting the input of a filter to the selected IDs is valid only
/// when its predicate is pointwise on the same history or current facts.
/// A lookup, group or window could make an untouched ID lose membership.
fn local_filters(store: &Store, mut node: CellId) -> Result<bool> {
    let mut fetch = store.fetch();
    while let Some((parent, predicate)) =
        Evaluator::filter_inputs(store.require_cell(&node)?.formula.clone(), &mut fetch)?
    {
        let root = unfiltered(store, parent)?;
        let population = history::unwrapped(parent, &mut fetch)?;
        let mut pending = vec![predicate];
        let mut seen = BTreeSet::new();
        while let Some(cell) = pending.pop() {
            crate::interrupt::check()?;
            let cell = history::unwrapped(cell, &mut fetch)?;
            if !seen.insert(cell) {
                continue;
            }
            let formula = &store.require_cell(&cell)?.formula;
            if let Some((domain, path)) = history::projection(cell, &mut fetch)? {
                if domain.cell != root {
                    return Ok(false);
                }
                if let Operation::Member(member) = &formula.operation {
                    if member.projection {
                        // Tuple roles are local if the entire tuple is local.
                        pending.extend(subject::cells(formula));
                        continue;
                    }
                    let batch_key = matches!(path.as_slice(), [name, field]
                        if name == "batch" && matches!(field.as_str(), "id" | "generation"));
                    if path.len() != 1 && !batch_key {
                        return Ok(false);
                    }
                    // projection() identifies the selected declaration. A
                    // different receiver can still restrict that metric by
                    // a nonlocal population, so inspect it independently.
                    let Some((receiver, _)) = subject::member_inputs(formula, &mut fetch)? else {
                        return Ok(false);
                    };
                    let receiver = history::unwrapped(receiver, &mut fetch)?;
                    if receiver != root && receiver != population {
                        pending.push(receiver);
                    }
                }
                continue;
            }
            match &formula.operation {
                Operation::Literal(_) | Operation::TypedLiteral { .. } | Operation::Unit => {}
                Operation::Binary { .. }
                | Operation::Unary(_)
                | Operation::Case
                | Operation::Refine(_)
                | Operation::Product { .. } => {
                    pending.extend(subject::cells(formula));
                }
                Operation::Call { method, .. }
                    if matches!(
                        method.evaluator(),
                        Evaluation::Basic(_) | Evaluation::Membership | Evaluation::Case
                    ) =>
                {
                    pending.extend(subject::cells(formula));
                }
                _ => return Ok(false),
            }
        }
        node = parent;
    }
    Ok(true)
}

pub(super) fn verify_filter(
    store: &Store,
    demand: &SourceDemand,
    target: &Archive,
    owner: &Domain,
    reference: &Domain,
) -> Result<()> {
    let scan = physical(&target.address);
    if demand.scans.len() != 1
        || !demand.scans.contains_key(&scan)
        || !local_filters(store, owner.cell)?
        || !local_filters(store, reference.cell)?
    {
        return Err(CoreError::UnavailableReference(format!(
            "{scan}: no_evidence: the reference filter may depend on other keys. \
             A wider check is required before this delivery can be published"
        )));
    }
    Ok(())
}
