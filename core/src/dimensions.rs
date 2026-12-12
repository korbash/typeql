//! Coverage and domain specificity shared by all metric consumers.
use crate::semantic_plan::domains::Domain;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};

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
    declarations: &[Declaration],
    receiver: &Domain,
    wanted: Option<&str>,
    domains: &HashMap<usize, &Domain>,
) -> Result<RankedEntry, crate::CoreError> {
    // Alias identity is structural; independent equal-domain declarations compete.
    let mut unique: Vec<&Declaration> = Vec::new();
    let mut ordered = declarations
        .iter()
        .filter(|d| wanted.is_none_or(|name| d.name == name))
        .collect::<Vec<_>>();
    // Only identical aliases prefer the original object; independent declarations
    // receive no namespace or origin priority.
    ordered.sort_by_key(|declaration| !declaration.canonical);
    for declaration in ordered {
        if declaration.semantic_id.is_empty()
            || !unique
                .iter()
                .any(|first| first.semantic_id == declaration.semantic_id)
        {
            unique.push(declaration);
        }
    }
    let mut applicable = Vec::new();
    for declaration in unique {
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
        return selected_candidates(declarations, receiver, wanted, &domains).map(Ranking::Lookup);
    }
    let names = declarations
        .iter()
        .map(|declaration| declaration.name.clone())
        .collect::<std::collections::BTreeSet<_>>();
    let mut entries = BTreeMap::new();
    for name in names {
        let entry = selected_candidates(declarations, receiver, Some(&name), &domains)?;
        entries.insert(name, entry);
    }
    Ok(Ranking::Entries(entries))
}
