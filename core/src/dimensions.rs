//! The one rule that picks a metric function for a receiver.
use crate::{history::FamilyFunction, semantic_plan::domains::Domain};
use std::collections::{BTreeMap, HashMap, HashSet};

pub(crate) struct Declaration {
    pub(crate) id: usize,
    pub(crate) name: String,
    /// The object behind identity aliases; empty when it has none.
    pub(crate) semantic_id: String,
    pub(crate) canonical: bool,
    /// Carriers of one history property are one function.
    pub(crate) family: Option<FamilyFunction>,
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

/// The facts a name is read on. A `one_of` receiver also brings the claim that
/// its `branches` are pairwise disjoint.
pub(crate) struct Receiver<'a> {
    pub(crate) domain: &'a Domain,
    pub(crate) branches: &'a [Domain],
}

impl Receiver<'_> {
    /// The branches that can hold a fact of `domain`. When some branches
    /// cover the domain, the claim excludes every other.
    fn reached(&self, domain: &Domain) -> Result<Vec<bool>, crate::CoreError> {
        for (index, branch) in self.branches.iter().enumerate() {
            if branch.covers(domain)? {
                return Ok((0..self.branches.len()).map(|other| other == index).collect());
            }
        }
        let mut reached = self
            .branches
            .iter()
            .map(|branch| Ok(!branch.disjoint(domain)?))
            .collect::<Result<Vec<_>, crate::CoreError>>()?;
        // A nested union is covered by its own branches only.
        for index in 0..reached.len() {
            let rest = self
                .branches
                .iter()
                .zip(&reached)
                .enumerate()
                .filter(|(other, (_, kept))| *other != index && **kept)
                .map(|(_, (branch, _))| branch)
                .collect::<Vec<_>>();
            if reached[index] && !rest.is_empty() && Domain::union(&rest)?.covers(domain)? {
                reached[index] = false;
            }
        }
        Ok(reached)
    }

    /// Whether no fact of the receiver can belong to both domains.
    fn separates(&self, a: &Domain, b: &Domain) -> Result<bool, crate::CoreError> {
        if a.disjoint(b)? {
            return Ok(true);
        }
        if self.branches.is_empty() {
            return Ok(false);
        }
        let (a, b) = (self.reached(a)?, self.reached(b)?);
        Ok(!a.iter().zip(&b).any(|(a, b)| *a && *b))
    }
}

/// Definitions whose domains are provably disjoint from the receiver do not
/// apply. One remaining function is the answer. Several whose domains are
/// pairwise provably disjoint on the receiver are one function on the union
/// of the domains, whichever namespaces they came from. Anything else is
/// ambiguous: coverage and nesting give no priority.
fn selected_candidates(
    mut ordered: Vec<&Declaration>,
    claim: &Receiver,
    domains: &HashMap<usize, &Domain>,
) -> Result<RankedEntry, crate::CoreError> {
    let receiver = claim.domain;
    // Aliases of one object are that object; keep the original.
    ordered.sort_by_key(|declaration| !declaration.canonical);
    let mut seen = HashSet::new();
    let mut functions = Vec::<Vec<&Declaration>>::new();
    for declaration in ordered {
        if !declaration.semantic_id.is_empty() && !seen.insert(declaration.semantic_id.as_str()) {
            continue;
        }
        if domains[&declaration.id].disjoint(receiver)? {
            continue;
        }
        // A history property is declared on its branches and projected onto
        // the wider populations of the family. All these cells are one
        // function, however their domains lie relative to one another.
        let known = declaration.family.as_ref().and_then(|family| {
            functions
                .iter_mut()
                .find(|carriers| carriers[0].family.as_ref() == Some(family))
        });
        match known {
            Some(carriers) => carriers.push(declaration),
            None => functions.push(vec![declaration]),
        }
    }
    for carriers in &mut functions {
        if carriers.len() > 1 {
            *carriers = representatives(carriers, receiver, domains)?;
        }
    }
    if functions.len() > 1 && !pairwise_disjoint(&functions, claim, domains)? {
        return Ok(RankedEntry {
            best: functions
                .iter()
                .map(|carriers| Candidate::single(carriers[0].id))
                .collect(),
            full: false,
        });
    }
    let mut selected = functions.into_iter().flatten();
    let Some(first) = selected.next() else {
        return Ok(RankedEntry::default());
    };
    let rest = selected.collect::<Vec<_>>();
    let parts = std::iter::once(&first)
        .chain(&rest)
        .map(|declaration| domains[&declaration.id])
        .collect::<Vec<_>>();
    Ok(RankedEntry {
        full: match parts.as_slice() {
            [only] => only.covers(receiver)?,
            _ => Domain::union(&parts)?.covers(receiver)?,
        },
        best: vec![Candidate {
            id: first.id,
            parts: rest.iter().map(|declaration| declaration.id).collect(),
            path: vec![],
        }],
    })
}

/// The carriers that stand for one family function on this receiver. They
/// agree on every shared fact, so the choice never changes a value: the
/// narrowest carrier covering the receiver gives the most exact type.
/// Without one, the widest carriers together reach every fact of the others.
fn representatives<'a>(
    carriers: &[&'a Declaration],
    receiver: &Domain,
    domains: &HashMap<usize, &Domain>,
) -> Result<Vec<&'a Declaration>, crate::CoreError> {
    let mut covering = Vec::new();
    for carrier in carriers {
        if domains[&carrier.id].covers(receiver)? {
            covering.push(*carrier);
        }
    }
    if let Some((first, rest)) = covering.split_first() {
        let mut narrowest = *first;
        for carrier in rest {
            if domains[&narrowest.id].covers(domains[&carrier.id])?
                && !domains[&carrier.id].covers(domains[&narrowest.id])?
            {
                narrowest = *carrier;
            }
        }
        return Ok(vec![narrowest]);
    }
    let mut widest = Vec::<&Declaration>::new();
    for carrier in carriers {
        let mut covered = false;
        for kept in &widest {
            covered |= domains[&kept.id].covers(domains[&carrier.id])?;
        }
        if covered {
            continue;
        }
        let mut kept = Vec::new();
        for other in widest {
            if !domains[&carrier.id].covers(domains[&other.id])? {
                kept.push(other);
            }
        }
        kept.push(*carrier);
        widest = kept;
    }
    Ok(widest)
}

/// Whether no fact of the receiver can belong to the domains of two different
/// functions.
fn pairwise_disjoint(
    functions: &[Vec<&Declaration>],
    receiver: &Receiver,
    domains: &HashMap<usize, &Domain>,
) -> Result<bool, crate::CoreError> {
    // Independent roots are by far the most common large family.
    let mut roots = HashSet::new();
    if functions.iter().flatten().all(|declaration| {
        domains[&declaration.id]
            .declared_root()
            .is_some_and(|root| roots.insert(root))
    }) {
        return Ok(true);
    }
    for (index, function) in functions.iter().enumerate() {
        for other in functions[..index].iter().flatten() {
            for carrier in function {
                if !receiver.separates(domains[&carrier.id], domains[&other.id])? {
                    return Ok(false);
                }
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
    receiver: &Receiver,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic_plan::{
        identity::{BaseIdentity, BuiltinKind, NominalDeclKey},
        Type,
    };

    fn key(name: &str) -> NominalDeclKey {
        NominalDeclKey {
            namespace: "fixture".into(),
            name: name.into(),
        }
    }

    fn root(name: &str) -> Type {
        Type::Base(BaseIdentity::Declared(key(name)))
    }

    fn union(parts: &[&Type]) -> Domain {
        let (first, rest) = parts.split_first().unwrap();
        Domain::typed(rest.iter().fold((*first).clone(), |all, part| all.union(part).unwrap()))
    }

    /// The selected functions, each as the declaration indices it combines.
    fn pick(
        declarations: &[(Domain, Option<&FamilyFunction>)],
        receiver: &Domain,
    ) -> (Vec<Vec<usize>>, bool) {
        pick_in(declarations, receiver, &[])
    }

    fn pick_in(
        declarations: &[(Domain, Option<&FamilyFunction>)],
        receiver: &Domain,
        branches: &[Domain],
    ) -> (Vec<Vec<usize>>, bool) {
        let (domains, families): (Vec<_>, Vec<_>) = declarations.iter().cloned().unzip();
        let declarations = families
            .into_iter()
            .enumerate()
            .map(|(id, family)| Declaration {
                id,
                name: "name".into(),
                semantic_id: String::new(),
                canonical: true,
                family: family.cloned(),
            })
            .collect::<Vec<_>>();
        let Ranking::Lookup(entry) = resolve_exact(
            RankMode::Resolve,
            Some("name"),
            &declarations,
            &Receiver { domain: receiver, branches },
            &domains,
        )
        .unwrap() else {
            unreachable!()
        };
        (
            entry.best.iter().map(|c| c.ids().collect()).collect(),
            entry.full,
        )
    }

    #[test]
    fn interface_groups_keep_canonical_aliases_and_independent_ties_per_name() {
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
            semantic_id: semantic_id.into(),
            canonical,
            family: None,
        })
        .collect::<Vec<_>>();
        let receiver = Domain::typed(Type::builtin(BuiltinKind::Unit));
        let domains = vec![receiver.clone(); declarations.len()];
        let receiver = Receiver { domain: &receiver, branches: &[] };
        let rank =
            |mode, name| resolve_exact(mode, name, &declarations, &receiver, &domains).unwrap();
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

    #[test]
    fn disjoint_domains_are_one_function_and_any_possible_overlap_is_ambiguous() {
        let (user, bot) = (root("User"), root("Bot"));
        let vip = Type::subset(key("Vip"), user.clone());
        let on = |dtype: &Type| (Domain::typed(dtype.clone()), None);
        let both = union(&[&user, &bot]);

        // Independent roots combine whatever the receiver covers.
        assert_eq!(pick(&[on(&user), on(&bot)], &both), (vec![vec![0, 1]], true));
        assert_eq!(pick(&[on(&vip), on(&bot)], &both), (vec![vec![0, 1]], false));
        // A definition that cannot apply does not take part.
        assert_eq!(
            pick(&[on(&user), on(&bot)], &Domain::typed(user.clone())),
            (vec![vec![0]], true)
        );
        assert_eq!(
            pick(&[on(&bot)], &Domain::typed(user.clone())),
            (vec![], false)
        );
        // Neither full coverage nor the narrower domain breaks a tie.
        for receiver in [&vip, &user] {
            let (best, _) = pick(&[on(&user), on(&vip)], &Domain::typed(receiver.clone()));
            assert_eq!(best, [vec![0], vec![1]]);
        }
        let (best, _) = pick(&[on(&user), on(&vip), on(&bot)], &both);
        assert_eq!(best, [vec![0], vec![1], vec![2]]);
    }

    #[test]
    fn a_one_of_receiver_separates_definitions_of_different_branches() {
        let user = root("User");
        let (vip, staff) = (
            Type::subset(key("Vip"), user.clone()),
            Type::subset(key("Staff"), user.clone()),
        );
        let on = |dtype: &Type| (Domain::typed(dtype.clone()), None);
        let both = union(&[&vip, &staff]);
        let branches = [Domain::typed(vip.clone()), Domain::typed(staff.clone())];

        // Two subsets of one root may share a user: the plain union is ambiguous.
        let (best, _) = pick(&[on(&vip), on(&staff)], &both);
        assert_eq!(best, [vec![0], vec![1]]);
        // The declared claim makes them one function on the union.
        assert_eq!(
            pick_in(&[on(&vip), on(&staff)], &both, &branches),
            (vec![vec![0, 1]], true)
        );
        // A definition reaching both branches still competes with each of them.
        let (best, _) = pick_in(&[on(&user), on(&staff)], &both, &branches);
        assert_eq!(best, [vec![0], vec![1]]);

        // A definition on a nested union reaches the branches that cover it
        // and no other: it is one function with the field of a third branch.
        let guest = Type::subset(key("Guest"), user.clone());
        let all = union(&[&vip, &staff, &guest]);
        let leaves = [
            Domain::typed(vip.clone()),
            Domain::typed(staff.clone()),
            Domain::typed(guest.clone()),
        ];
        assert_eq!(
            pick_in(&[(both.clone(), None), on(&guest)], &all, &leaves),
            (vec![vec![0, 1]], true)
        );
        let (best, _) = pick_in(&[(both.clone(), None), on(&staff)], &all, &leaves);
        assert_eq!(best, [vec![0], vec![1]]);
    }

    #[test]
    fn carriers_of_one_history_property_never_compete() {
        let (first, second, third, other) =
            (root("First"), root("Second"), root("Third"), root("Other"));
        let family = FamilyFunction {
            family: crate::storage::CellId::fixture("family"),
            name: "amount".into(),
            namespace: Some("shop".into()),
            states: true,
        };
        let whole = union(&[&first, &second]);
        let carriers = [
            (whole.clone(), Some(&family)),
            (Domain::typed(first.clone()), Some(&family)),
            (Domain::typed(second.clone()), Some(&family)),
        ];
        // The narrowest carrier covering the receiver stands for the function.
        assert_eq!(pick(&carriers, &whole), (vec![vec![0]], true));
        assert_eq!(
            pick(&carriers, &Domain::typed(first.clone())),
            (vec![vec![1]], true)
        );
        // Without a covering carrier the widest one does.
        assert_eq!(
            pick(&carriers, &union(&[&first, &second, &other])),
            (vec![vec![0]], false)
        );
        assert_eq!(
            pick(&carriers[1..], &whole),
            (vec![vec![0, 1]], true),
            "branch declarations alone are disjoint parts"
        );

        // Carriers that overlap without nesting are still one function.
        let overlapping = [
            (whole.clone(), Some(&family)),
            (union(&[&second, &third]), Some(&family)),
        ];
        let all = union(&[&first, &second, &third]);
        assert_eq!(pick(&overlapping, &all), (vec![vec![0, 1]], true));
        assert_eq!(
            pick(&overlapping, &union(&[&first, &second, &third, &other])),
            (vec![vec![0, 1]], false)
        );
        // Two incomparable carriers cover the shared branch: either one reads it.
        let (best, full) = pick(&overlapping, &Domain::typed(second.clone()));
        assert_eq!((best.len(), best[0].len(), full), (1, 1, true));

        // Another function on the same facts still competes with it.
        let mut competing = carriers.to_vec();
        competing.push((Domain::typed(first.clone()), None));
        let (best, _) = pick(&competing, &Domain::typed(first.clone()));
        assert_eq!(best, [vec![1], vec![3]]);
        // So does the stable identity of a key, and a property declared
        // under the same name in another namespace, even on an equal domain.
        let rivals = [
            FamilyFunction {
                states: false,
                ..family.clone()
            },
            FamilyFunction {
                namespace: Some("other".into()),
                ..family.clone()
            },
            FamilyFunction {
                namespace: None,
                ..family.clone()
            },
        ];
        for rival in &rivals {
            competing[3].1 = Some(rival);
            let (best, _) = pick(&competing, &whole);
            assert_eq!(best, [vec![0], vec![3]]);
            let (best, _) = pick(&competing[1..], &Domain::typed(first.clone()));
            assert_eq!(best, [vec![0], vec![2]]);
        }
        // Provably disjoint functions of two families still combine.
        competing[3] = (Domain::typed(other.clone()), None);
        assert_eq!(
            pick(&competing, &union(&[&first, &second, &other])),
            (vec![vec![0, 3]], true)
        );
    }
}
