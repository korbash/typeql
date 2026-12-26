//! A history projection is one selected metric, even when its alternatives
//! have different types. Restrict its possible tags before joining the
//! alternatives. No combinations of unrelated field conditions are needed.
use super::{super::premises::Known, *};
use crate::history::{self, Domain, Kind};
use crate::semantic_plan::subject::cells;

type Fields = BTreeMap<String, CellId>;

impl Evaluator {
    /// Initial type of version or a payload projection. Filters below
    /// current() already constrain the chosen state at this point.
    pub(crate) fn history_field_type(
        &mut self,
        domain: &Domain,
        name: &str,
        fetch: &mut Fetch<'_>,
    ) -> Result<Type> {
        self.history_type_under(domain, name, |_| Ok((None, None)), fetch)
    }

    pub(super) fn history_bound(
        &mut self,
        id: CellId,
        known: impl Fn(&Term) -> Result<Known>,
        fetch: &mut Fetch<'_>,
    ) -> Result<Option<Type>> {
        let Some((domain, path)) = history::projection(id, fetch)? else {
            return Ok(None);
        };
        let [name] = path.as_slice() else {
            return Ok(None);
        };
        if !matches!(domain.kind, Kind::History | Kind::Filtered | Kind::Current)
            || (name != "version"
                && !domain
                    .branches
                    .values()
                    .any(|fields| fields.contains_key(name)))
        {
            return Ok(None);
        }
        self.history_type_under(&domain, name, known, fetch)
            .map(Some)
    }

    /// A state belongs to exactly one branch, and a projection has on it the
    /// value of that branch's field (§4.4). A receiver proven to lie in some
    /// of the branches reads only their alternatives: its membership is a
    /// premise on the version tag (§3.2, rules 2 and 7).
    pub(in crate::semantic_plan::evaluation) fn history_receiver_bound(
        &mut self,
        selected: CellId,
        receiver: &Type,
        fetch: &mut Fetch<'_>,
    ) -> Result<Option<Type>> {
        let Some((domain, path)) = history::projection(selected, fetch)? else {
            return Ok(None);
        };
        if !matches!(domain.kind, Kind::History | Kind::Filtered) || path.len() != 1 {
            return Ok(None);
        }
        let null = self.builtins.require("Null")?.clone();
        let integer = self.builtins.require("Integer")?.clone();
        let mut tags = Vec::new();
        for (label, branch) in &domain.variants {
            let states = super::super::declarations::set_type(&fetch.cell(branch)?.result)?;
            if receiver.disjoint(&states)? {
                continue;
            }
            tags.push(match label {
                Some(version) => integer.literal(&(*version).into())?,
                None => null.clone(),
            });
        }
        if tags.is_empty() || tags.len() == domain.variants.len() {
            return Ok(None);
        }
        let tag = Type::join_parts(tags)?;
        let version = *domain.fields.get("version").ok_or("history requires version")?;
        self.history_bound(
            selected,
            |term| {
                Ok(match term {
                    Term::Leaf(id) if *id == version => (Some(tag.clone()), None),
                    _ => Known::default(),
                })
            },
            fetch,
        )
    }

    fn history_type_under(
        &mut self,
        domain: &Domain,
        name: &str,
        known: impl Fn(&Term) -> Result<Known>,
        fetch: &mut Fetch<'_>,
    ) -> Result<Type> {
        // Only the chosen state has both sets of constraints. Transport
        // them locally between its two projection schemas, never between
        // unrelated slices of the same family.
        let input = match domain.kind {
            Kind::Current => {
                let current = fetch.source_cell(&domain.cell)?;
                let set = *cells(&current.formula)
                    .first()
                    .ok_or("current requires a history")?;
                let facts = self.set_premises(set, fetch)?;
                if facts.is_empty() {
                    None
                } else {
                    let source =
                        history::domain(set, fetch)?.ok_or("current requires a history")?;
                    Some((source.fields, facts))
                }
            }
            Kind::Filtered => Some((
                domain.fields.clone(),
                self.set_premises(domain.cell, fetch)?,
            )),
            _ => None,
        };
        let projected = |subject: &Term, fields: &Fields| -> Result<Known> {
            let outer = projected_term(subject, fields, &domain.fields)
                .map(|term| known(&term))
                .transpose()?
                .unwrap_or_default();
            let Some((inputs, facts)) = &input else {
                return Ok(outer);
            };
            let Some(inner) = projected_term(subject, fields, inputs) else {
                return Ok(outer);
            };
            intersect(outer, facts.known(&inner)?)
        };
        let version = domain
            .fields
            .get("version")
            .ok_or("history requires version")?;
        let mut tag = known(&Term::Leaf(*version))?;
        if let Some((fields, facts)) = &input {
            let version = fields.get("version").ok_or("history requires version")?;
            tag = intersect(tag, facts.known(&Term::Leaf(*version))?)?;
        }
        let mut result = self.history_alternatives(
            name,
            &domain.branches,
            domain.contract.is_none() && matches!(domain.kind, Kind::History | Kind::Filtered),
            tag,
            projected,
            fetch,
        )?;
        // A comparison with this very projection is also a premise (§3.2,
        // rule 3: a true comparison excludes NULL from its operand).
        let mut field = domain
            .fields
            .get(name)
            .map(|id| known(&Term::Leaf(*id)))
            .transpose()?
            .unwrap_or_default();
        if let Some((fields, facts)) = &input {
            if let Some(id) = fields.get(name) {
                field = intersect(field, facts.known(&Term::Leaf(*id))?)?;
            }
        }
        if let Some(bound) = field.0 {
            result = result.restrict(&bound)?;
        }
        Ok(result)
    }

    fn history_alternatives(
        &mut self,
        name: &str,
        branches: &BTreeMap<i64, Fields>,
        deleted: bool,
        (bound, range): Known,
        known: impl Fn(&Term, &Fields) -> Result<Known>,
        fetch: &mut Fetch<'_>,
    ) -> Result<Type> {
        let null = self.builtins.require("Null")?.clone();
        let integer = self.builtins.require("Integer")?.clone();
        let admitted = |value: &Type| -> Result<bool> {
            Ok(match &bound {
                Some(bound) => !value.disjoint(bound)?,
                None => true,
            })
        };
        let mut parts = Vec::new();
        // Ordered tests never select NULL. On the history, Deleted
        // contributes NULL both to version and to every payload field.
        if deleted && range.is_none() && admitted(&null)? {
            parts.push(null.clone());
        }
        for (&version, fields) in branches {
            crate::interrupt::check()?;
            let literal = integer.literal(&version.into())?;
            if !admitted(&literal)?
                || range.as_ref().and_then(|r| r.contains(&literal)) == Some(false)
            {
                continue;
            }
            if name == "version" {
                parts.push(literal);
            } else if let Some(id) = fields.get(name) {
                let field = fetch.source_cell(id)?;
                let bound =
                    self.declaration_bound(&field.formula, |term| known(term, fields), fetch)?;
                parts.push(match bound {
                    Some(dtype) => dtype,
                    None => value_type(&field.result)?.clone(),
                });
            } else {
                parts.push(null.clone());
            }
        }
        Type::join_parts(parts)
    }
}

/// A when predicate can only read unconditional fields of this branch.
/// The two operands of a field comparison are matched by the ordinary
/// filter proof using the operation and both selected fields.
fn projected_term(subject: &Term, source: &Fields, target: &Fields) -> Option<Term> {
    let project = |term: &Term| {
        let Term::Leaf(id) = term else { return None };
        let (name, _) = source.iter().find(|(_, field)| *field == id)?;
        target.get(name).copied().map(Term::Leaf)
    };
    match subject {
        Term::Other { cell, kind, parts } if parts.len() == 2 => Some(Term::Other {
            cell: *cell,
            kind: kind.clone(),
            parts: vec![Arc::new(project(&parts[0])?), Arc::new(project(&parts[1])?)],
        }),
        _ => project(subject),
    }
}

fn intersect((left, a): Known, (right, b): Known) -> Result<Known> {
    let bound = match (left, right) {
        (Some(left), Some(right)) => Some(left.restrict(&right)?),
        (left, right) => left.or(right),
    };
    let range = match (a, b) {
        (Some(a), Some(b)) => Some(a.intersect(&b)),
        (a, b) => a.or(b),
    };
    Ok((bound, range))
}
