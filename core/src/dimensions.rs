//! Coverage and domain specificity shared by all metric consumers.
use crate::semantic_plan::domains::Domain;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Serialize)]
pub(crate) struct Declaration {
    pub(crate) id: usize,
    pub(crate) name: String,
    pub(crate) namespace: crate::storage::NameNamespace,
    pub(crate) semantic_id: String,
    #[serde(skip)]
    pub(crate) canonical: bool,
}
pub(crate) struct Candidate {
    pub(crate) id: usize,
    pub(crate) path: Vec<String>,
}
fn selected_candidates(
    mut ordered: Vec<&Declaration>,
    receiver: &Domain,
    domains: &HashMap<usize, &Domain>,
) -> Result<RankedEntry, crate::CoreError> {
    // Only identical aliases prefer the original object; independent declarations
    // receive no namespace or origin priority.
    ordered.sort_by_key(|declaration| !declaration.canonical);
    let may_have_aliases = ordered.len() > 1;
    let mut seen = HashSet::new();
    let mut applicable = Vec::new();
    for declaration in ordered {
        if may_have_aliases
            && !declaration.semantic_id.is_empty()
            && !seen.insert(declaration.semantic_id.as_str())
        {
            continue;
        }
        let domain = &domains[&declaration.id];
        if !domain.disjoint(receiver)? {
            applicable.push((declaration, domain.covers(receiver)?));
        }
    }
    let full = applicable.iter().any(|(_, full)| *full);
    if full {
        applicable.retain(|(_, full)| *full);
    }
    let candidate = |d: &Declaration| Candidate {
        id: d.id,
        path: Vec::new(),
    };
    let mut best = Vec::new();
    for (declaration, _) in &applicable {
        let mut most_specific = true;
        for (other, _) in &applicable {
            most_specific &= domains[&other.id].covers(domains[&declaration.id])?;
        }
        if most_specific {
            best.push(candidate(declaration));
        }
    }
    // No common minimum is an ambiguity, never an empty/missing name.
    if best.is_empty() {
        best = applicable.iter().map(|(d, _)| candidate(d)).collect();
    }
    Ok(RankedEntry { best, full })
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
