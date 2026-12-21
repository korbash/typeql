//! What can change on an interval, assuming the *accepted* input contracts.
use super::Fill;
use crate::{
    formula::{Expression, ExpressionKind as Kind},
    semantic_plan::{
        evaluation::when_fields,
        source::{self, ResolvedSource},
        subject::{self, Term},
        values::{Source, Value},
        Expr,
    },
    storage::{
        bindings::{fact, Representation},
        CellId, CellOverlay, LocalCells, ReadCells, Store,
    },
};
use std::collections::{BTreeMap, BTreeSet};
use typeql_protocol::refresh::SchemaProfile;

type Result<T> = std::result::Result<T, crate::CoreError>;
type Reasons = BTreeSet<Reason>;

/// Membership changes belong to the requested domain. `changed` applies
/// only to the same fact present at both ends, including null transitions.
#[derive(Clone, Debug)]
pub struct Proof {
    pub formula: CellId,
    pub domain: CellId,
    pub added: bool,
    pub removed: bool,
    pub changed: bool,
    pub reasons: Reasons,
}

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Reason {
    History {
        table: String,
    },
    Column {
        table: String,
        column: String,
        rule: &'static str,
    },
    Rule(&'static str),
    Unknown(&'static str),
}

impl std::fmt::Display for Reason {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::History { table } => write!(
                out,
                "{table} adds immutable (ID, revision) states, including late arrivals and Deleted"
            ),
            Self::Column {
                table,
                column,
                rule,
            } => write!(out, "{table}.{column} {rule}"),
            Self::Rule(rule) => out.write_str(rule),
            Self::Unknown(why) => write!(out, "allow all changes because {why}"),
        }
    }
}

struct Input {
    domain: ResolvedSource,
    reason: Reason,
    removal: bool,
    columns: Vec<Column>,
}

struct Column {
    reason: Reason,
    term: Term,
}

#[derive(Clone, Default)]
struct Membership {
    added: bool,
    removed: bool,
    reasons: Reasons,
}

#[derive(Clone, Default)]
struct Scalar {
    changed: bool,
    reasons: Reasons,
}

impl Scalar {
    fn unknown(reason: &'static str) -> Self {
        Self {
            changed: true,
            reasons: BTreeSet::from([Reason::Unknown(reason)]),
        }
    }
}

/// One published snapshot and one interval. The input list contains only
/// selected sources; an intermediate derived copy contributes no assumptions.
/// Neither cache outlives these fixed contracts and their breaking flags.
pub(crate) struct Analysis<'a> {
    cells: CellOverlay<'a>,
    inputs: Vec<Input>,
    domains: BTreeMap<CellId, Membership>,
    values: BTreeMap<(CellId, CellId), Scalar>,
}

impl<'a> Analysis<'a> {
    pub(crate) fn for_profile<'r>(
        store: &'a Store,
        inputs: impl IntoIterator<Item = (&'r Representation, bool)>,
        _profile: SchemaProfile,
    ) -> Result<Self> {
        static EMPTY: LocalCells = LocalCells::new();
        let mut analysis = Self {
            cells: CellOverlay {
                store,
                local: &EMPTY,
            },
            inputs: Vec::new(),
            domains: BTreeMap::new(),
            values: BTreeMap::new(),
        };
        for (rep, _) in inputs {
            if !matches!(rep.fill, Fill::Changes(_)) {
                continue;
            }
            let domain = rep.domain.cell(store)?;
            let equations = rep.equations(store)?;
            // This journal grows by accepted pairs. Neither the order of
            // deliveries nor a breaking marker constrains the transition
            // between *different* revisions of the same primary fact.
            analysis.inputs.push(Input {
                domain: source::for_cell(&domain, &mut analysis.cells)?,
                reason: Reason::History {
                    table: rep.name.clone(),
                },
                removal: false,
                columns: equations
                    .into_iter()
                    .map(|slot| Column {
                        reason: Reason::Column {
                            table: rep.name.clone(),
                            column: slot.display_name().into(),
                            rule: "is fixed on a common (ID, revision)",
                        },
                        term: slot.term,
                    })
                    .collect(),
            });
        }
        Ok(analysis)
    }

    pub(crate) fn with_local(mut self, local: &'a LocalCells) -> Self {
        self.cells.local = local;
        self.domains.clear();
        self.values.clear();
        self
    }

    pub(crate) fn prove(&mut self, formula: CellId, domain: CellId) -> Result<Proof> {
        let population = source::for_cell(&domain, &mut self.cells)?;
        let mut membership = self.membership(&population)?;
        if let Some(state) = super::states::population(domain, &mut self.cells)? {
            use crate::history::Kind;
            match state.kind {
                Kind::Current => {
                    membership.added = true;
                    membership.removed = true;
                    membership.reasons.insert(Reason::Rule(
                        "compare both latest revisions per ID before filtering Deleted, allowing version changes and returns",
                    ));
                }
                Kind::Identity => {
                    // This proof applies only to the whole image of a
                    // pinned append-only source, never to a filtered image.
                    if population.observed_key().is_some_and(|(input, _)| {
                        self.inputs.iter().any(|i| {
                            i.domain.id() == input.id()
                                && matches!(i.reason, Reason::History { .. })
                        })
                    }) {
                        membership.removed = false;
                        membership.reasons.clear();
                        membership.reasons.insert(Reason::Rule(
                            "only first observations add known IDs, including an initial Deleted",
                        ));
                    }
                }
                _ => {}
            }
        }
        let scalar = self.value(formula, &population)?;
        let mut reasons = membership.reasons;
        reasons.extend(scalar.reasons);
        Ok(Proof {
            formula,
            domain,
            added: membership.added,
            removed: membership.removed,
            changed: scalar.changed,
            reasons,
        })
    }

    fn membership(&mut self, domain: &ResolvedSource) -> Result<Membership> {
        crate::interrupt::check()?;
        if let Some(result) = self.domains.get(&domain.id()) {
            return Ok(result.clone());
        }
        let mut result =
            if domain.is_unit() || (domain.is_group() && domain.observed_key().is_none()) {
                Membership::default()
            } else if let Some((parent, predicate)) = domain.filter() {
                let mut entry = self.membership(parent)?;
                let test = self.expression(predicate, parent)?;
                entry.added |= test.changed;
                entry.removed |= test.changed;
                entry.reasons.extend(test.reasons);
                entry
            } else if let Some((parent, key)) = domain.observed_key() {
                let mut entry = self.membership(parent)?;
                let output = self.expression(key, parent)?;
                entry.added |= output.changed;
                entry.removed |= output.changed;
                entry.reasons.extend(output.reasons);
                entry.reasons.insert(Reason::Rule(
                    "group membership follows observations and key changes",
                ));
                entry
            } else if let Some(parts) = domain.union_members() {
                self.parts(parts)?
            } else if let Some(parts) = domain.product_parts() {
                self.parts(parts.iter().map(|(part, _)| part))?
            } else {
                Membership {
                    added: true,
                    removed: true,
                    ..Membership::default()
                }
            };
        for input in &self.inputs {
            if input.domain.id() == domain.id() {
                result.reasons.insert(input.reason.clone());
                result.removed &= input.removal;
            }
        }
        if result.added && result.removed && result.reasons.is_empty() {
            result
                .reasons
                .insert(Reason::Unknown("no input covers this population"));
        }
        self.domains.insert(domain.id(), result.clone());
        Ok(result)
    }

    fn parts<'b>(&mut self, parts: impl Iterator<Item = &'b ResolvedSource>) -> Result<Membership> {
        let mut result = Membership::default();
        for part in parts {
            let entry = self.membership(part)?;
            result.added |= entry.added;
            result.removed |= entry.removed;
            result.reasons.extend(entry.reasons);
        }
        Ok(result)
    }

    fn value(&mut self, id: CellId, domain: &ResolvedSource) -> Result<Scalar> {
        crate::interrupt::check()?;
        let key = (id, domain.id());
        if let Some(value) = self.values.get(&key) {
            return Ok(value.clone());
        }
        let cell = self.cells.cell(&id)?;
        let result = match &cell.result.value {
            Value::Set { .. } => {
                let source = source::for_cell(&id, &mut self.cells)?;
                if domain.filters_from(&source)? {
                    Scalar::default() // fact identity on common rows
                } else {
                    Scalar::unknown("the set does not cover the evaluation domain")
                }
            }
            Value::Literal { expression } => self.expression(expression, domain)?,
            Value::Metric(plan) => {
                let declared = source::for_cell(&id, &mut self.cells)?;
                if !domain.filters_from(&declared)? && !declared.is_unit() {
                    // A change in applicability may introduce or remove a
                    // null even when the value on the intersection is fixed.
                    let mut scalar = self.value(id, &declared)?;
                    let population = self.membership(&declared)?;
                    scalar.changed |= population.added || population.removed;
                    scalar.reasons.extend(population.reasons);
                    scalar.reasons.insert(Reason::Rule(
                        "applicability outside the declaration may change",
                    ));
                    scalar
                } else if let Some(mut value) = self.stored(id, domain)? {
                    self.applicability(id, domain, &mut value)?;
                    value
                } else if let Some((owner, path)) = crate::history::projection(id, &mut self.cells)?
                {
                    // A stored state equation is stable on the pair, but
                    // the very same field on a *current* key can change
                    // whenever another revision wins. A composed property
                    // may also be affected solely by the referenced fact.
                    let mut scalar = Scalar::unknown(
                        "history projections depend on the selected state and any related facts",
                    );
                    if matches!(owner.kind, crate::history::Kind::Current) {
                        scalar.reasons.insert(Reason::Rule(
                            "versions, references and payload can change in either direction",
                        ));
                    }
                    // A current ID applied on all known keys becomes NULL
                    // when the key is deleted and returns on restoration.
                    if path.first().is_some_and(|role| role == "id") && !plan.properties.nullable {
                        if let crate::semantic_plan::values::StaticType::Metric(ty) =
                            &cell.result.r#type
                        {
                            let (_, storage) = ty.result.scalar_storage()?;
                            if !matches!(
                                storage,
                                crate::storage_kind::StorageKind::Record
                                    | crate::storage_kind::StorageKind::Unknown
                            ) && !crate::model::PhysicalType::logical(&ty.result)?
                                .has_numeric_classes()
                            {
                                scalar = Scalar {
                                    reasons: BTreeSet::from([Reason::Rule(
                                        "stable primary ID on common facts",
                                    )]),
                                    ..Scalar::default()
                                };
                            }
                        }
                    }
                    scalar
                } else {
                    self.expression(&plan.expression, domain)?
                }
            }
            _ => Scalar::unknown("the cell has no scalar plan"),
        };
        self.values.insert(key, result.clone());
        Ok(result)
    }

    // A stored value can stay NULL while entering or leaving the set of
    // applicable facts. Include the individual arguments even when the
    // predicate result does not change, e.g. version 2 -> 3 for >= 2.
    fn applicability(
        &mut self,
        id: CellId,
        domain: &ResolvedSource,
        value: &mut Scalar,
    ) -> Result<()> {
        let related;
        let (field, population) = if let Some(field) = fact::conditional_field(id, &mut self.cells)?
        {
            // Both a direct scalar and the encoded key of a conditional
            // relation depend on the condition on this fact.
            (field, domain)
        } else if let Term::Apply { selected, .. } = subject::term(&id, &mut self.cells)? {
            let Some(field) = fact::conditional_field(selected, &mut self.cells)? else {
                return Ok(());
            };
            related = source::for_cell(&selected, &mut self.cells)?;
            (field, &related)
        } else {
            return Ok(());
        };
        let Some(condition) = self.cells.cell(&field)?.formula.source_when() else {
            return Ok(());
        };
        value.reasons.insert(Reason::Rule(
            "applicability depends on the condition arguments",
        ));
        for argument in when_fields(condition, &mut self.cells)? {
            let dependency = self.value(argument, population)?;
            value.changed |= dependency.changed;
            value.reasons.extend(dependency.reasons);
        }
        Ok(())
    }

    fn stored(&mut self, id: CellId, domain: &ResolvedSource) -> Result<Option<Scalar>> {
        let term = subject::term(&id, &mut self.cells)?;
        for input in &self.inputs {
            if !domain.filters_from(&input.domain)? {
                continue;
            }
            for column in &input.columns {
                if column.term == term {
                    return Ok(Some(Scalar {
                        changed: false,
                        reasons: BTreeSet::from([input.reason.clone(), column.reason.clone()]),
                    }));
                }
            }
        }
        Ok(None)
    }

    fn expression(&mut self, expr: &Expr, domain: &ResolvedSource) -> Result<Scalar> {
        match expr {
            Expr::Input(id) => self.value(*id, domain),
            Expr::Apply { receiver, function } => {
                if matches!(self.cells.cell(receiver)?.result.value, Value::Set { .. }) {
                    return self.value(*function, domain);
                }
                let mut value = self.value(*receiver, domain)?;
                // A related value is read on a different fact. Never apply
                // the originating row's state bounds to the related row.
                let related = source::for_cell(function, &mut self.cells)?;
                let target = self.value(*function, &related)?;
                value.changed |= target.changed;
                let applicability = self.membership(&related)?;
                value.changed |= applicability.removed || applicability.added;
                value.reasons.extend(applicability.reasons);
                value.reasons.extend(target.reasons);
                value.reasons.insert(Reason::Rule(
                    "both the reference and the related metric matter",
                ));
                Ok(value)
            }
            Expr::Node(node) => self.node(node, domain),
            Expr::Lookup { .. } | Expr::ImplementationChoice(_) => {
                Ok(Scalar::unknown("lookup changes are not bounded"))
            }
        }
    }

    fn node(
        &mut self,
        node: &Expression<Expr, Source, Source>,
        domain: &ResolvedSource,
    ) -> Result<Scalar> {
        // Stages evaluate their operands on their own populations. In
        // particular a filter on the output must not restrict the input.
        let stage = match &node.kind {
            Kind::Aggregate { metric_source, .. } => metric_source.as_ref(),
            Kind::First { metric_source, .. } => Some(metric_source),
            Kind::Window { .. } => node.meta.source_type.as_ref(),
            Kind::Top { input_source, .. } => input_source.as_ref(),
            Kind::Field { .. } => return Ok(Scalar::unknown("the field has no selected contract")),
            Kind::Call { name, .. }
                if crate::operations::SqlCall::from_name(name).is_none()
                    && node.meta.product_field.is_none() =>
            {
                return Ok(Scalar::unknown("the call has no transition rule"))
            }
            Kind::InQuery { .. } | Kind::Parameter { .. } => {
                return Ok(Scalar::unknown(
                    "the operation depends on another population",
                ))
            }
            _ => None,
        };
        let mut result = Scalar::default();
        let evaluation = match stage {
            Some(Source::Input(id)) => {
                let input = source::for_cell(id, &mut self.cells)?;
                let facts = self.membership(&input)?;
                result.changed = facts.added || facts.removed;
                result.reasons.extend(facts.reasons);
                result.reasons.insert(Reason::Rule(
                    "the stage depends on input membership and all operands",
                ));
                input
            }
            None if !matches!(
                node.kind,
                Kind::Window { .. } | Kind::Aggregate { .. } | Kind::First { .. } | Kind::Top { .. }
            ) =>
            {
                domain.clone()
            }
            _ => {
                return Ok(Scalar::unknown(
                    "the stage has no resolved input population",
                ))
            }
        };
        let mut children = Vec::new();
        let mut populations = Vec::new();
        let mut plans = Vec::new();
        node.visit_refs(
            &mut |e| {
                children.push(e);
                Ok(())
            },
            &mut |p| {
                plans.push(p);
                Ok(())
            },
            &mut |s| {
                populations.push(s);
                Ok(())
            },
        )?;
        for child in children {
            let input = self.expression(child, &evaluation)?;
            result.changed |= input.changed;
            result.reasons.extend(input.reasons);
        }
        for population in plans.into_iter().chain(populations) {
            if stage.is_some_and(|s| std::ptr::eq(s, population)) {
                continue;
            }
            if let Source::Input(id) = population {
                let source = source::for_cell(id, &mut self.cells)?;
                let facts = self.membership(&source)?;
                result.changed |= facts.added || facts.removed;
                result.reasons.extend(facts.reasons);
            } else {
                result.changed = true;
                result.reasons.insert(Reason::Unknown(
                    "a source dependency has no transition rule",
                ));
            }
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests;
