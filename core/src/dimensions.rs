//! Coverage and domain specificity shared by all metric consumers.
use crate::semantic_plan::{domains::Domain, Type};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};

#[derive(Serialize)]
pub(crate) struct Declaration {
    pub(crate) id: usize,
    pub(crate) name: String,
    pub(crate) namespace: String,
    #[serde(skip)]
    pub(crate) result: Type,
    pub(crate) semantic_id: String,
    #[serde(skip)]
    pub(crate) canonical: bool,
}
#[derive(Serialize)]
pub(crate) struct Candidate {
    pub(crate) id: usize,
    pub(crate) path: Vec<String>,
    pub(crate) aliases: Vec<usize>,
}
fn selected_candidates(
    declarations: &[Declaration], receiver: &Domain, wanted: Option<&str>,
    domains: &HashMap<usize, &Domain>,
) -> Result<(Vec<Candidate>, bool), crate::CoreError> {
    // Alias identity is structural; independent equal-domain declarations compete.
    let mut unique: Vec<&Declaration> = Vec::new();
    let mut aliases: BTreeMap<usize,Vec<usize>> = BTreeMap::new();
    let mut ordered=declarations.iter().filter(|d|wanted.is_none_or(|name|d.name==name)).collect::<Vec<_>>();
    // Only identical aliases prefer the original object; independent declarations
    // receive no namespace or origin priority.
    ordered.sort_by_key(|declaration|!declaration.canonical);
    for declaration in ordered {
        if let Some(first)=unique.iter().find(|first| !declaration.semantic_id.is_empty() && first.semantic_id==declaration.semantic_id) {
            aliases.entry(first.id).or_default().push(declaration.id);
        } else {unique.push(declaration);}
    }
    let mut applicable=Vec::new();
    for declaration in unique {
        let domain = &domains[&declaration.id];
        if !domain.disjoint(receiver)? {
            applicable.push((declaration, domain.covers(receiver)?));
        }
    }
    let full=applicable.iter().any(|(_,full)|*full);
    if full {applicable.retain(|(_,full)|*full);}
    let candidate = |d: &Declaration| Candidate { id: d.id, path: Vec::new(),
        aliases: aliases.get(&d.id).cloned().unwrap_or_default() };
    let mut best=Vec::new();
    for (declaration,_) in &applicable {
        let mut most_specific=true;
        for (other,_) in &applicable {
            most_specific &= domains[&other.id].covers(domains[&declaration.id])?;
        }
        if most_specific {best.push(candidate(declaration));}
    }
    // No common minimum is an ambiguity, never an empty/missing name.
    if best.is_empty() {best=applicable.iter().map(|(d,_)|candidate(d)).collect();}
    Ok((best,full))
}
#[derive(Clone, Copy)]
pub(crate) enum RankMode {
    Resolve,
    Interface,
}

impl RankMode {
    pub(crate) fn from_method(method: &str) -> Self {
        match method {
            "interface" => Self::Interface,
            _ => Self::Resolve,
        }
    }
}

pub(crate) struct RankRequest<'a> {
    pub(crate) mode: RankMode,
    pub(crate) receiver_type: &'a Type,
    pub(crate) null: &'a Type,
    pub(crate) name: Option<&'a str>,
}

#[derive(Serialize)]
pub(crate) struct RankedEntry {
    pub(crate) best: Vec<Candidate>,
    pub(crate) full: bool,
    pub(crate) result: Option<Type>,
}

#[derive(Serialize)]
#[serde(untagged)]
pub(crate) enum Ranking {
    Lookup(Vec<Candidate>),
    Entries { names: Vec<String>, entries: BTreeMap<String, RankedEntry> },
}

impl Ranking {
    pub(crate) fn entries(&self) -> Option<&BTreeMap<String, RankedEntry>> {
        match self { Self::Entries { entries, .. } => Some(entries), _ => None }
    }
}

pub(crate) fn resolve_exact(
    request: RankRequest<'_>,
    declarations: &[Declaration],
    receiver: &Domain,
    domains: &[Domain],
) -> Result<Ranking, crate::CoreError> {
    let domains = declarations.iter().map(|declaration| declaration.id).zip(domains).collect::<HashMap<_, _>>();
    if matches!(request.mode, RankMode::Resolve) {
        let (candidates, _) = selected_candidates(declarations, receiver, request.name, &domains)?;
        return Ok(Ranking::Lookup(candidates));
    }
    let by_id: HashMap<_, _> = declarations.iter().map(|declaration| (declaration.id, declaration)).collect();
    let names = declarations.iter().map(|declaration| declaration.name.clone()).collect::<std::collections::BTreeSet<_>>();
    let mut entries = BTreeMap::new();
    for name in &names {
        let (best, full) = selected_candidates(declarations, receiver, Some(name), &domains)?;
        let mut entry = RankedEntry { best, full, result: None };
        if entry.best.len() == 1 {
            let declaration = by_id[&entry.best[0].id];
            if declaration.result != Type::Absent {
                let mut result = declaration.result.clone();
                if !full || !request.receiver_type.disjoint(request.null)? {
                    result = result.union(request.null)?;
                }
                entry.result = Some(result);
            }
        }
        entries.insert(name.clone(), entry);
    }
    Ok(Ranking::Entries { names: names.into_iter().collect(), entries })
}

