//! Coverage and domain specificity shared by all metric consumers.
use crate::semantic_plan::domains::Domain;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Serialize)]
pub(crate) struct Declaration {
    pub(crate) id: usize,
    pub(crate) name: String,
    pub(crate) namespace: crate::storage::NameNamespace,
    #[serde(skip)]
    pub(crate) original: Option<String>,
    pub(crate) semantic_id: String,
    #[serde(skip)]
    pub(crate) canonical: bool,
}
#[derive(Clone)]
pub(crate) struct Candidate {
    pub(crate) id: usize,
    pub(crate) parts: Vec<usize>,
    pub(crate) path: Vec<String>,
}
impl Candidate {
    fn single(id: usize) -> Self {
        Self {
            id,
            parts: Vec::new(),
            path: Vec::new(),
        }
    }

    pub(crate) fn ids(&self) -> impl Iterator<Item = usize> + '_ {
        std::iter::once(self.id).chain(self.parts.iter().copied())
    }
}
fn selected_candidates(
    mut ordered: Vec<&Declaration>,
    receiver: &Domain,
    domains: &HashMap<usize, &Domain>,
) -> Result<RankedEntry, crate::CoreError> {
    // The usual case needs no grouping, alias table or domain copy.
    if let [only] = ordered.as_slice() {
        let domain = domains[&only.id];
        return Ok(if domain.disjoint(receiver)? {
            RankedEntry::default()
        } else {
            RankedEntry {
                best: vec![Candidate::single(only.id)],
                full: domain.covers(receiver)?,
            }
        });
    }
    // Only identical aliases prefer the original object; independent declarations
    // receive no namespace or origin priority.
    ordered.sort_by_key(|declaration| !declaration.canonical);
    let mut seen = HashSet::new();
    let mut families = BTreeMap::new();
    let mut groups = Vec::<Vec<usize>>::new();
    for declaration in ordered {
        if !declaration.semantic_id.is_empty() && !seen.insert(declaration.semantic_id.as_str()) {
            continue;
        }
        if domains[&declaration.id].disjoint(receiver)? {
            continue;
        }
        // A rename changes visibility, never the identity of the function.
        // A prepared local field has no namespace family.
        let index = declaration
            .original
            .as_ref()
            .map_or(groups.len(), |original| {
                *families
                    .entry((&declaration.namespace, original))
                    .or_insert(groups.len())
            });
        if index == groups.len() {
            groups.push(Vec::new());
        }
        groups[index].push(declaration.id);
    }
    let mut applicable = Vec::new();
    for group in groups {
        let parts = group.iter().map(|id| domains[id]).collect::<Vec<_>>();
        // An automatically projected history role may also be visible on
        // the branch that provided it. Keep ordinary single-domain selection
        // there. Never combine competing definitions on a rejected family.
        if group.len() > 1 && pairwise_disjoint(&parts)? {
            let domain = Domain::union(&parts)?;
            let candidate = Candidate {
                id: group[0],
                parts: group[1..].to_vec(),
                path: vec![],
            };
            applicable.push((candidate, domain.covers(receiver)?, domain));
        } else {
            for id in group {
                let domain = domains[&id];
                applicable.push((
                    Candidate::single(id),
                    domain.covers(receiver)?,
                    domain.clone(),
                ));
            }
        }
    }
    let full = applicable.iter().any(|(_, full, _)| *full);
    if full {
        applicable.retain(|(_, full, _)| *full);
    }
    let mut best = Vec::new();
    for (candidate, _, domain) in &applicable {
        let mut most_specific = true;
        for (_, _, other) in &applicable {
            most_specific &= other.covers(domain)?;
        }
        if most_specific {
            best.push(candidate.clone());
        }
    }
    // No common minimum is an ambiguity, never an empty/missing name.
    if best.is_empty() {
        best = applicable
            .into_iter()
            .map(|(candidate, _, _)| candidate)
            .collect();
    }
    Ok(RankedEntry { best, full })
}

fn pairwise_disjoint(parts: &[&Domain]) -> Result<bool, crate::CoreError> {
    // Independent roots are by far the most common large family.
    let mut roots = HashSet::new();
    if parts.iter().all(|domain| {
        domain
            .declared_root()
            .is_some_and(|root| roots.insert(root))
    }) {
        return Ok(true);
    }
    for (i, a) in parts.iter().enumerate() {
        for b in &parts[..i] {
            if !a.disjoint(b)? {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum RankMode {
    Resolve,
    Interface,
}

/// Selection depends only on names and exact domains. Never infer the
/// result here or evaluate a losing candidate to discover its value.
#[derive(Default)]
pub(crate) struct RankedEntry {
    pub(crate) best: Vec<Candidate>,
    pub(crate) full: bool,
}

pub(crate) enum Ranking {
    Lookup(RankedEntry),
    Entries(BTreeMap<String, RankedEntry>),
}

impl Ranking {
    pub(crate) fn entries(&self) -> Option<&BTreeMap<String, RankedEntry>> {
        match self {
            Self::Entries(entries) => Some(entries),
            _ => None,
        }
    }
}

pub(crate) fn resolve_exact(
    mode: RankMode,
    wanted: Option<&str>,
    declarations: &[Declaration],
    receiver: &Domain,
    domains: &[Domain],
) -> Result<Ranking, crate::CoreError> {
    let domains = declarations
        .iter()
        .map(|declaration| declaration.id)
        .zip(domains)
        .collect::<HashMap<_, _>>();
    if mode == RankMode::Resolve {
        let candidates = declarations
            .iter()
            .filter(|d| wanted.is_none_or(|name| d.name == name))
            .collect();
        return selected_candidates(candidates, receiver, &domains).map(Ranking::Lookup);
    }
    // Keep diagnostics in lexical order and ties in declaration order. Each
    // interface name only ranks its own declarations.
    let mut groups = BTreeMap::<&str, Vec<_>>::new();
    for declaration in declarations {
        groups
            .entry(&declaration.name)
            .or_default()
            .push(declaration);
    }
    let mut entries = BTreeMap::new();
    for (name, candidates) in groups {
        let entry = selected_candidates(candidates, receiver, &domains)?;
        entries.insert(name.to_owned(), entry);
    }
    Ok(Ranking::Entries(entries))
}

#[test]
fn interface_groups_keep_canonical_aliases_and_independent_ties_per_name() {
    use crate::semantic_plan::{identity::BuiltinKind, Type};
    let declarations = [
        ("z", "same", false),
        ("a", "same", false),
        ("z", "same", true),
        ("a", "", true),
        ("a", "", true),
    ]
    .into_iter()
    .enumerate()
    .map(|(id, (name, semantic_id, canonical))| Declaration {
        id,
        name: name.into(),
        original: Some(name.into()),
        namespace: "fixture".into(),
        semantic_id: semantic_id.into(),
        canonical,
    })
    .collect::<Vec<_>>();
    let receiver = Domain::typed(Type::builtin(BuiltinKind::Unit));
    let domains = vec![receiver.clone(); declarations.len()];
    let rank = |mode, name| resolve_exact(mode, name, &declarations, &receiver, &domains).unwrap();
    let ranking = rank(RankMode::Interface, None);
    let entries = ranking.entries().unwrap();
    let ids = |entry: &RankedEntry| entry.best.iter().map(|c| c.id).collect::<Vec<_>>();
    assert_eq!(ids(&entries["z"]), [2]);
    assert_eq!(ids(&entries["a"]), [3, 4, 1]);
    for (name, entry) in entries {
        let Ranking::Lookup(single) = rank(RankMode::Resolve, Some(name.as_str())) else {
            unreachable!()
        };
        assert_eq!(ids(entry), ids(&single));
    }
}
