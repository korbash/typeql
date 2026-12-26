//! Transfer normalized journal keys to a pointwise observation population.
//! Traversal uses the selected applications in the immutable value DAG.
//! It never walks the name candidates discarded during resolution.
use super::*;
use crate::semantic_plan::{source::ResolvedSource, subject};
use crate::storage::bindings;

mod history;

#[derive(Default)]
struct Paths {
    // Applications reached on ONE fact. A function applied to a metric
    // starts its own traversal, even if both domains are the same set.
    references: BTreeSet<(CellId, CellId)>,
    pending: Vec<CellId>,
    widen: Option<&'static str>,
}

fn base(mut population: &ResolvedSource) -> &ResolvedSource {
    while let Some((parent, _)) = population.filter() {
        population = parent;
    }
    population
}

impl Paths {
    fn source(&mut self, source: &Source, fetch: &mut CellOverlay<'_>) -> Result<()> {
        match source {
            Source::Input(id) => self.pending.push(*id),
            Source::Filter {
                input, predicate, ..
            } => {
                self.source(input, fetch)?;
                self.inspect(predicate, fetch)?;
            }
            Source::Unit | Source::Nominal { .. } => {}
            _ => self.widen = Some("non-pointwise source has no local journal mapping"),
        }
        Ok(())
    }

    fn inspect(&mut self, expr: &Expr, fetch: &mut CellOverlay<'_>) -> Result<()> {
        match expr {
            Expr::Apply { receiver, function } => {
                self.pending.push(*receiver);
                match fetch.cell(receiver)?.result.value {
                    Value::Metric(_) => {
                        self.references.insert((*receiver, *function));
                    }
                    Value::Set { .. } => self.pending.push(*function),
                    _ => self.widen = Some("application outside a journalled population"),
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
                    ExpressionKind::Aggregate { .. } | ExpressionKind::First { .. } => {
                        self.widen = Some("nested group needs its complete input")
                    }
                    _ => {}
                }
                let mut plans = Vec::new();
                let mut sources = Vec::new();
                node.visit_refs(
                    &mut |v| self.inspect(v, fetch),
                    &mut |plan| {
                        plans.push(plan);
                        Ok(())
                    },
                    &mut |source| {
                        sources.push(source);
                        Ok(())
                    },
                )?;
                for source in plans.into_iter().chain(sources) {
                    self.source(source, fetch)?;
                }
            }
            Expr::Input(id) => self.pending.push(*id),
        }
        Ok(())
    }

    fn collect(
        root: CellId,
        domain: CellId,
        inputs: &[CellId],
        stored: &[subject::Term],
        fetch: &mut CellOverlay<'_>,
    ) -> Result<Self> {
        let mut paths = Self::default();
        paths.pending.push(root);
        paths.pending.extend_from_slice(inputs);
        let mut seen = BTreeSet::new();
        while let Some(id) = paths.pending.pop() {
            if paths.widen.is_some() {
                break;
            }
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
                if origin.nominal_domain().is_none() && !origin.is_unit() {
                    paths.widen = Some("set, tuple or cube requires comparison after membership and role resolution");
                    break;
                }
                if origin.id() != domain && !origin.is_unit() {
                    paths.widen = Some("unmapped membership or lookup dependency");
                    break;
                }
            }
            match &cell.result.value {
                Value::Metric(plan) => {
                    paths.source(&plan.source, fetch)?;
                    paths.inspect(&plan.expression, fetch)?;
                }
                Value::Literal { expression } => paths.inspect(expression, fetch)?,
                Value::Set { plan, source } => {
                    if let values::SetPlan::Defined(id) = plan {
                        paths.pending.push(*id);
                    }
                    if let Some(source) = source {
                        paths.source(source, fetch)?;
                    }
                }
                _ => paths.widen = Some("no pointwise interpretation of the selected input"),
            }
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
    whole: bool,
}

/// One projection on a single pair of pins. A selected declaration fixes
/// the population on which its body must be analysed. Share its candidates
/// for a given scalar identity, retaining a distinct preimage per receiver.
#[derive(Default)]
struct Transfer {
    targets: BTreeMap<(CellId, CellId), Candidates>,
    reasons: BTreeSet<String>,
}

impl Journal {
    /// Full correspondence, up to a permutation. A repeated projection
    /// cannot silently take the place of another component.
    fn mapped(&self, identity: &Key, fetch: &mut CellOverlay<'_>) -> Result<Option<Vec<String>>> {
        if self.fields.len() != identity.0.len() {
            return Ok(None);
        }
        let mut available = self
            .fields
            .iter()
            .zip(&self.changes.keys)
            .map(|(field, name)| Ok((subject::term(field, fetch)?, name)))
            .collect::<Result<Vec<_>>>()?;
        let mut names = Vec::new();
        for (_, id, _) in &identity.0 {
            let term = subject::term(id, fetch)?;
            let Some(index) = available.iter().position(|(source, _)| source == &term) else {
                return Ok(None);
            };
            names.push(available.swap_remove(index).1.clone());
        }
        Ok(Some(names))
    }
}

impl Request<'_> {
    /// Stability on a common *fact* does not imply stability at a key that
    /// can be reassigned to another fact. A target uniqueness promise applies
    /// to one snapshot. Require a whole identity from a change journal or
    /// the complete typed image projection to elide slot comparisons.
    pub(super) fn fixed_identity(&self, root: CellId, identity: &Key) -> Result<bool> {
        if let Some(state) = crate::refresh::states::population(root, &mut self.fetch())? {
            return Ok(self.state_roles(&state, identity)?.is_some());
        }
        let population = source::for_cell(&root, &mut self.fetch())?;
        if population.is_image() {
            let mut roles = BTreeSet::new();
            for (_, id, _) in &identity.0 {
                let origin = self.body(*id)?;
                let cell = self.fetch().cell(&origin)?;
                let Operation::PreparedProjection(path) = &cell.formula.operation else {
                    return Ok(false);
                };
                if source::for_cell(&origin, &mut self.fetch())?.id() != population.id() {
                    return Ok(false);
                }
                match path.as_slice() {
                    [] => return Ok(identity.0.len() == 1),
                    [role] => {
                        roles.insert(role.clone());
                    }
                    _ => return Ok(false),
                }
            }
            let Some((_, Expr::Input(by))) = population.observed_key() else {
                return Ok(false);
            };
            let cell = self.fetch().cell(by)?;
            let Operation::Product { fields, .. } = &cell.formula.operation else {
                return Ok(false);
            };
            return Ok(roles.len() == fields.len()
                && fields.iter().enumerate().all(|(i, field)| {
                    roles.contains(&field.name.clone().unwrap_or_else(|| (i + 1).to_string()))
                }));
        }
        let Some(journals) = self.journals(base(&population).id())? else {
            return Ok(false);
        };
        for journal in journals {
            if journal.whole && journal.mapped(identity, &mut self.fetch())?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn journals(&self, domain: CellId) -> Result<Option<Vec<Journal>>> {
        let mut journals = Vec::new();
        for (address, aliases) in &self.tables {
            let [table] = aliases.as_slice() else {
                return Ok(None);
            };
            let root = table.domain.cell(self.store)?;
            let population = source::for_cell(&root, &mut self.fetch())?;
            if base(&population).id() != domain {
                continue;
            }
            let Some(changes) = self.changed.get(address) else {
                if self.sides[0].unchanged.contains(address) {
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
                whole: !table.optional
                    && population.id() == domain
                    && matches!(table.fill, crate::refresh::Fill::Changes(_)),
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
        let start = self.ctes.len();
        let mut transfer = Transfer::default();
        let inputs = columns.iter().map(|(_, id, _)| *id).collect::<Vec<_>>();
        let result = match self.transfer(root, identity, &inputs, &mut transfer) {
            Err(crate::CoreError::UnavailableReference(reason)) => {
                self.wider(&format!("reference preimage is unavailable: {reason}"))
            }
            other => other?,
        };
        if result.is_some() {
            self.reasons.extend(transfer.reasons);
        } else {
            // A stored expression may be readable even if one of its
            // intermediate projections is not. Drop the whole attempt.
            self.ctes.truncate(start);
        }
        Ok(result)
    }

    fn transfer(
        &mut self,
        root: CellId,
        identity: &Key,
        inputs: &[CellId],
        transfer: &mut Transfer,
    ) -> Result<Option<Candidates>> {
        if let Some(state) = crate::refresh::states::population(root, &mut self.fetch())? {
            return self.state_scope(root, &state, identity, inputs, transfer);
        }
        let population = source::for_cell(&root, &mut self.fetch())?;
        let mut stored = Vec::new();
        for (address, aliases) in &self.tables {
            let [table] = aliases.as_slice() else {
                let reason = format!("{address} has multiple published representations with ambiguous journal mapping");
                return Ok(self.wider(&reason));
            };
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
        let domain = base(&population).id();
        let paths = Paths::collect(root, domain, inputs, &stored, &mut self.fetch())?;
        if let Some(reason) = paths.widen {
            return Ok(self.wider(reason));
        }
        let Some(journals) = self.journals(domain)? else {
            return Ok(self.wider("no complete key journal for this population"));
        };
        let mut parts = Vec::new();
        for journal in journals {
            let Some(columns) = journal.mapped(identity, &mut self.fetch())? else {
                return Ok(self.wider("journal identity is not the selected observation identity"));
            };
            transfer.reasons.insert(format!(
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
            if !population.filters_from(&parent)? || !self.simple_reference(receiver)? {
                return Ok(self.wider("non-local or guarded reference path"));
            }
            let Some(targets) = self.journals(base(&target).id())? else {
                return Ok(self.wider("reference target has no complete journal"));
            };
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
                let Some(changes) =
                    self.reference_changes(function, metric, kind, &journal, transfer)?
                else {
                    return Ok(None);
                };
                let Some(applied) = self.apply(receiver, metric)? else {
                    return Ok(self.wider("journal key cannot be applied to this reference"));
                };
                let reference = Key(vec![("__reference".to_owned(), applied, kind)]);
                let mut projection = identity.0.clone();
                projection.extend_from_slice(&reference.0);
                for side in self.project_both(root, &projection, None)? {
                    parts.push(identity.preimage(&side, &reference, &changes));
                }
                transfer.reasons.insert(format!(
                    "{}: old and new preimages of changed reference keys",
                    journal.address
                ));
            }
        }
        Ok(Some(identity.union(self.ctes, parts)))
    }

    /// A(r.g) uses A(g), including any further applications inside g.
    /// Only a base property can go straight to its own table journals.
    /// Each recursive call follows a selected input in the immutable DAG,
    /// so a self-relation never entails traversal of a cycle in the data.
    fn reference_changes(
        &mut self,
        function: CellId,
        metric: CellId,
        kind: PhysicalType,
        journal: &Journal,
        transfer: &mut Transfer,
    ) -> Result<Option<Candidates>> {
        if matches!(
            self.fetch().cell(&function)?.formula.operation,
            Operation::SourceField { .. }
        ) {
            return Ok(Some(journal.changes.clone()));
        }
        if let Some(known) = transfer.targets.get(&(function, metric)) {
            return Ok(Some(known.clone()));
        }
        let Some((root, _)) = observation_root(&mut self.fetch(), function)? else {
            return Ok(self.wider("reference function has no pointwise population"));
        };
        let target = source::for_cell(&root, &mut self.fetch())?;
        let key_source = source::for_cell(&metric, &mut self.fetch())?;
        if !target.filters_from(&key_source)? {
            return Ok(self.wider("reference key does not cover the intermediate population"));
        }
        let identity = Key(vec![("__related".into(), metric, kind)]);
        let Some(changes) = self.transfer(root, &identity, &[function], transfer)? else {
            return Ok(None);
        };
        transfer.targets.insert((function, metric), changes.clone());
        Ok(Some(changes))
    }

    /// A preimage projects its receiver on every fact of this population.
    /// Only lift unguarded chains of fields out of their enclosing formula.
    fn simple_reference(&self, receiver: CellId) -> Result<bool> {
        let mut fetch = self.fetch();
        let mut pending = vec![receiver];
        let mut seen = BTreeSet::new();
        while let Some(id) = pending.pop() {
            let origin = values::metric_behind(id, &mut fetch)?;
            if !seen.insert(origin) {
                continue;
            }
            let cell = fetch.cell(&origin)?;
            if matches!(cell.formula.operation, Operation::SourceField { .. }) {
                continue;
            }
            let Value::Metric(plan) = &cell.result.value else {
                return Ok(false);
            };
            let Expr::Apply { receiver, function } = plan.expression else {
                return Ok(false);
            };
            if !matches!(fetch.cell(&receiver)?.result.value, Value::Metric(_)) {
                return Ok(false);
            }
            pending.extend([receiver, function]);
        }
        Ok(true)
    }
}

#[test]
fn shared_reference_edges_are_relative_to_the_receiving_fact() -> Result<()> {
    use crate::semantic_plan::identity::MetricDeclKey;
    refresh_reads::tests::model(|store, root, fields| {
        let mut local = LocalCells::new();
        let mut evaluator = crate::semantic_plan::evaluation::Evaluator::new(&store.sdk_types())?;
        let mut add = |formula| -> Result<CellId> {
            let (id, cell) = store.temporary_cell(&mut evaluator, &mut local, formula)?;
            assert!(
                matches!(cell.result.value, Value::Metric(_)),
                "{:?}",
                cell.result.value
            );
            Ok(id)
        };
        let parent = add(CellFormula {
            operation: Operation::SourceField {
                key: MetricDeclKey {
                    namespace: "shop".into(),
                    domain: root,
                    name: "parent".into(),
                },
                fixture_identity: false,
                unique: false,
            },
            inputs: vec![CellInput::Cell(root), CellInput::Cell(root)],
        })?;
        let status = fields["STATUS"];
        let inner = add(CellFormula::application(parent, status))?;
        let published = add(CellFormula {
            operation: Operation::Formula { unique: false },
            inputs: vec![CellInput::Cell(root), CellInput::Cell(inner)],
        })?;
        let outer = add(CellFormula::application(parent, published))?;
        let mut fetch = CellOverlay {
            store,
            local: &local,
        };
        let domain = source::for_cell(&root, &mut fetch)?.id();
        for (input, selected) in [(outer, published), (published, status)] {
            let paths = Paths::collect(root, domain, &[input], &[], &mut fetch)?;
            assert_eq!(paths.widen, None);
            assert_eq!(paths.references, BTreeSet::from([(parent, selected)]));
        }
        // A stored inner equation ends the walk at its own level only.
        let stored = [subject::term(&inner, &mut fetch)?];
        let first = Paths::collect(root, domain, &[outer], &stored, &mut fetch)?;
        assert_eq!(first.references, BTreeSet::from([(parent, published)]));
        let next = Paths::collect(root, domain, &[published], &stored, &mut fetch)?;
        assert!(next.references.is_empty());
        Ok(())
    })
}
