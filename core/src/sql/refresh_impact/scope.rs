//! Transfer normalized journal keys to a pointwise observation population.
//! Traversal uses the selected applications in the immutable value DAG.
//! It never walks the name candidates discarded during resolution.
use super::*;
use crate::semantic_plan::{source::ResolvedSource, subject};
use crate::storage::bindings;

#[derive(Default)]
struct Paths {
    references: BTreeSet<(CellId, CellId)>,
    domains: BTreeSet<CellId>,
    widen: Option<&'static str>,
}

fn base(mut population: &ResolvedSource) -> &ResolvedSource {
    while let Some((parent, _)) = population.filter() {
        population = parent;
    }
    population
}

impl Paths {
    fn inspect(&mut self, expr: &Expr, fetch: &mut CellOverlay<'_>) -> Result<()> {
        match expr {
            Expr::Apply { receiver, function } => {
                if matches!(fetch.cell(receiver)?.result.value, Value::Metric(_)) {
                    self.references.insert((*receiver, *function));
                }
            }
            Expr::Lookup { .. } | Expr::ImplementationChoice(_) => {
                self.widen = Some("inverse or alternative read has no direct journal key");
            }
            Expr::Node(node) => {
                match node.kind {
                    ExpressionKind::Window { .. } | ExpressionKind::Top { .. } => {
                        self.widen = Some("window needs complete old and new partitions")
                    }
                    ExpressionKind::InQuery { .. } => {
                        self.widen = Some("membership lookup needs both complete candidate sets")
                    }
                    ExpressionKind::Aggregate { .. } => {
                        self.widen = Some("nested group needs its complete input")
                    }
                    _ => {}
                }
                node.visit_refs(
                    &mut |v| self.inspect(v, fetch),
                    &mut |_| Ok(()),
                    &mut |_| Ok(()),
                )?;
            }
            Expr::Input(_) => {}
        }
        Ok(())
    }

    fn collect(
        root: CellId,
        columns: &[Column],
        stored: &[subject::Term],
        fetch: &mut CellOverlay<'_>,
    ) -> Result<Self> {
        let mut paths = Self::default();
        let mut pending = vec![root];
        pending.extend(columns.iter().map(|(_, id, _)| *id));
        let mut seen = BTreeSet::new();
        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            crate::interrupt::check()?;
            let cell = fetch.cell(&id)?;
            // A complete equation on these facts already carries this
            // application in its journal. In particular Paid.buyer.id
            // can be a single column of Deal even with no User scan.
            if matches!(cell.result.value, Value::Metric(_))
                && stored.contains(&subject::term(&id, fetch)?)
            {
                continue;
            }
            if let Some(source) = source::cell_source(&cell, fetch)? {
                let origin = base(&source);
                if origin.nominal_domain().is_some() {
                    paths.domains.insert(origin.id());
                } else if !origin.is_unit() {
                    paths.widen = Some("set, tuple or cube requires comparison after membership and role resolution");
                }
            }
            match &cell.result.value {
                Value::Metric(plan) => paths.inspect(&plan.expression, fetch)?,
                Value::Literal { expression } => paths.inspect(expression, fetch)?,
                Value::Set {
                    source: Some(Source::Filter { predicate, .. }),
                    ..
                } => paths.inspect(predicate, fetch)?,
                _ => {}
            }
            cell.result.value.visit_inputs(&mut |input| {
                pending.push(*input);
                Ok(())
            })?;
        }
        Ok(paths)
    }
}

/// A journal key is usable only through its published equation. A shared
/// column spelling, a static type or an arbitrary unique metric cannot prove
/// that the same logical facts were identified on the two sides.
struct Journal {
    address: String,
    changes: Candidates,
    fields: Vec<CellId>,
}

impl Request<'_> {
    fn journals(&self, domain: CellId) -> Result<Option<Vec<Journal>>> {
        let mut journals = Vec::new();
        for (address, table) in &self.tables {
            let root = table.domain.cell(self.store)?;
            let population = source::for_cell(&root, &mut self.fetch())?;
            if base(&population).id() != domain {
                continue;
            }
            let Some(changes) = self.changed.get(address) else {
                if self.sides[0].pins.get(address) == self.sides[1].pins.get(address) {
                    continue;
                }
                return Ok(None);
            };
            let slots = bindings::columns(self.store, &table.selection.cell(self.store)?)?;
            let fields = changes
                .keys
                .iter()
                .map(|key| {
                    slots
                        .iter()
                        .find(|(name, _)| name == key)
                        .map(|(_, cell)| *cell)
                })
                .collect::<Option<Vec<_>>>();
            let Some(fields) = fields else {
                return Ok(None);
            };
            journals.push(Journal {
                address: address.clone(),
                changes: changes.clone(),
                fields,
            });
        }
        Ok((!journals.is_empty()).then_some(journals))
    }

    fn wider(&mut self, reason: &str) -> Option<Candidates> {
        self.reasons.insert(format!(
            "compare this expression across both complete pinned populations: {reason}"
        ));
        None
    }

    /// Build X before evaluating the expression on either side. An unknown
    /// path widens *this projection*, never any independently planned slot.
    pub(super) fn scope(
        &mut self,
        root: CellId,
        identity: &Key,
        columns: &[Column],
    ) -> Result<Option<Candidates>> {
        let population = source::for_cell(&root, &mut self.fetch())?;
        let mut stored = Vec::new();
        for (address, table) in &self.tables {
            if !self.changed.contains_key(address) || table.optional {
                continue;
            }
            let source = source::for_cell(&table.domain.cell(self.store)?, &mut self.fetch())?;
            if source.nominal_domain().is_none() || !population.filters_from(&source)? {
                continue;
            }
            for (_, equation) in bindings::columns(self.store, &table.selection.cell(self.store)?)?
            {
                stored.push(subject::term(&equation, &mut self.fetch())?);
            }
        }
        let paths = Paths::collect(root, columns, &stored, &mut self.fetch())?;
        if let Some(reason) = paths.widen {
            return Ok(self.wider(reason));
        }
        let domain = base(&population).id();
        let Some(journals) = self.journals(domain)? else {
            return Ok(self.wider("no complete key journal for this population"));
        };
        let mut parts = Vec::new();
        let mut covered = BTreeSet::from([domain]);
        for journal in journals {
            if journal.fields.len() != identity.0.len() {
                return Ok(self.wider("journal and observation identities have different arity"));
            }
            let mut columns = Vec::new();
            for (_, id, _) in &identity.0 {
                let term = subject::term(id, &mut self.fetch())?;
                let mut matched = None;
                for (field, name) in journal.fields.iter().zip(&journal.changes.keys) {
                    if subject::term(field, &mut self.fetch())? == term {
                        matched = Some(name.clone());
                        break;
                    }
                }
                let Some(column) = matched else {
                    return Ok(
                        self.wider("journal identity is not the selected observation identity")
                    );
                };
                columns.push(column);
            }
            self.reasons.insert(format!(
                "{}: restrict both reads to normalized journal keys",
                journal.address
            ));
            parts.push(identity.rename(&Candidates {
                relation: journal.changes.relation,
                keys: columns,
            }));
        }
        for (receiver, function) in paths.references {
            let parent = source::for_cell(&receiver, &mut self.fetch())?;
            let target = source::for_cell(&function, &mut self.fetch())?;
            // A second hop, a partial application or a guarded expression
            // needs its own intermediate population. Never evaluate that
            // receiver outside its original guards to guess a preimage.
            let origin = values::metric_behind(receiver, &mut self.fetch())?;
            if !population.filters_from(&parent)?
                || !matches!(
                    self.fetch().cell(&origin)?.formula.operation,
                    Operation::SourceField { .. }
                )
            {
                return Ok(self.wider("non-local or guarded reference path"));
            }
            let Some(targets) = self.journals(base(&target).id())? else {
                return Ok(self.wider("reference target has no complete journal"));
            };
            covered.insert(base(&target).id());
            for journal in targets {
                let [key] = journal.fields.as_slice() else {
                    return Ok(self.wider("reference has a composite journal identity"));
                };
                let metric = values::metric_behind(*key, &mut self.fetch())?;
                if !matches!(&self.fetch().cell(&metric)?.result.value,
                    Value::Metric(plan) if plan.unique && !plan.properties.nullable)
                {
                    return Ok(self.wider("reference journal has no total injective scalar metric"));
                }
                let Some(kind) = self.scalar(metric)? else {
                    return Ok(self.wider("reference key is not a scalar identity"));
                };
                let Some(applied) = self.apply(receiver, metric)? else {
                    return Ok(self.wider("journal key cannot be applied to this reference"));
                };
                let reference = Key(vec![("__reference".to_owned(), applied, kind)]);
                let mut projection = identity.0.clone();
                projection.extend_from_slice(&reference.0);
                for side in self.project_both(root, &projection, None)? {
                    parts.push(identity.preimage(&side, &reference, &journal.changes));
                }
                self.reasons.insert(format!(
                    "{}: old and new preimages of changed reference keys",
                    journal.address
                ));
            }
        }
        if !paths.domains.is_subset(&covered) {
            return Ok(self.wider("unmapped membership or lookup dependency"));
        }
        Ok(Some(identity.union(self.ctes, parts)))
    }
}
