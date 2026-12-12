//! Search only extensions of an uncovered demand. Each branch selects
//! the first provider of that demand in the eventual cover, excluding
//! earlier siblings. A cover can therefore be reached only once.
use super::{
    planning_charge, search, BTreeSet, Core, Instant, Rejection, Requests, Want, MOST_REJECTED,
};
use crate::interrupt::{with_search_deadline, SEARCH_TIMEOUT};
use crate::CoreError;

pub(super) struct Problem<'a> {
    pub(super) requests: &'a Requests<'a>,
    pub(super) wanted: &'a [Want],
    pub(super) enumerators: &'a [usize],
    pub(super) mandatory: &'a BTreeSet<usize>,
}

#[derive(Default)]
pub(super) struct Covers {
    pub(super) sets: Vec<Vec<usize>>,
    pub(super) rejected: Vec<(Vec<usize>, Rejection)>,
    pub(super) approximate: bool,
}

struct Branch {
    providers: Vec<usize>,
    next: usize,
}

impl Problem<'_> {
    pub(super) fn missing(&self, set: &[usize]) -> Core<Option<Rejection>> {
        if !self.enumerators.iter().any(|id| set.contains(id)) {
            return Ok(Some(Rejection::Reason(
                "no table of the whole set enumerates the facts".into(),
            )));
        }
        let served = self.requests.served(self.wanted, set)?;
        Ok(self
            .wanted
            .iter()
            .find(|want| !served.get(want))
            .cloned()
            .map(Rejection::Missing))
    }

    // A missing scalar is either stored directly or computed. In the
    // latter case every missing input must be supplied, so following one
    // such input gives a necessary disjunction without expanding a product.
    fn providers(&self, set: &[usize], missing: &Rejection) -> Core<Vec<usize>> {
        let Rejection::Missing(want) = missing else {
            return Ok(self.enumerators.to_vec());
        };
        let served = self.requests.served([want], set)?;
        let mut providers = BTreeSet::new();
        let mut seen = BTreeSet::new();
        let mut current = want;
        while seen.insert(current) {
            planning_charge(1)?;
            providers.extend(self.requests.recipes[current].iter().copied());
            let Want::Cell(key) = current else { break };
            let Some(input) = self
                .requests
                .inputs
                .get(key)
                .into_iter()
                .flatten()
                .find(|input| !served.get(input))
            else {
                break;
            };
            current = input;
        }
        Ok(providers.into_iter().collect())
    }

    fn minimal(&self, set: &[usize]) -> Core<bool> {
        for &id in set {
            if !self.mandatory.contains(&id) {
                planning_charge(1)?;
                let smaller = set
                    .iter()
                    .copied()
                    .filter(|&read| read != id)
                    .collect::<Vec<_>>();
                if self.missing(&smaller)?.is_none() {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    pub(super) fn search(&self, every: bool, deadline: Instant) -> Core<Covers> {
        let mut result = Covers::default();
        match with_search_deadline(deadline, || self.visit(every, &mut result)) {
            Err(CoreError::Limit(message)) if message == SEARCH_TIMEOUT => {
                result.approximate = true
            }
            other => other?,
        }
        crate::interrupt::poll()?;
        let order = |a: &Vec<usize>, b: &Vec<usize>| a.len().cmp(&b.len()).then(a.cmp(b));
        if result.approximate {
            // A partial enumeration cannot give a complete radix for
            // forced choices. Keep only the best verified implementation.
            result.sets = result.sets.into_iter().min_by(order).into_iter().collect();
        } else {
            result.sets.sort_unstable_by(order);
        }
        Ok(result)
    }

    fn visit(&self, every: bool, result: &mut Covers) -> Core<()> {
        let mut selected = self.mandatory.clone();
        let mut excluded = BTreeSet::new();
        let mut stack = Vec::new();
        let mut retained = 0usize;
        let mut pending = 0usize;
        loop {
            planning_charge(1)?;
            let set = selected.iter().copied().collect::<Vec<_>>();
            let best = result.sets.first().map_or(usize::MAX, Vec::len);
            if let Some(reason) = self.missing(&set)? {
                if every || set.len() < best {
                    let mut providers = self.providers(&set, &reason)?;
                    providers.retain(|id| !excluded.contains(id) && !selected.contains(id));
                    if !providers.is_empty() {
                        pending = pending.saturating_add(
                            size_of::<Branch>() + providers.capacity() * size_of::<usize>(),
                        );
                        stack.push(Branch { providers, next: 0 });
                    }
                }
                if result.rejected.len() < MOST_REJECTED {
                    result.rejected.push((set, reason));
                }
            } else if (every || set.len() <= best) && self.minimal(&set)? {
                if !every && set.len() < best {
                    result.sets.clear();
                    retained = 0;
                }
                retained = retained
                    .saturating_add(size_of::<Vec<usize>>() + set.capacity() * size_of::<usize>());
                result.sets.push(set);
            }
            if pending.saturating_add(retained) > search::MAX_RETAINED_BYTES {
                result.approximate = true;
                return Ok(());
            }
            // Replace the last choice with its next sibling. Restore the
            // exclusions of a finished branch before leaving its parent.
            loop {
                let Some(branch) = stack.last_mut() else {
                    return Ok(());
                };
                if branch.next > 0 {
                    let previous = branch.providers[branch.next - 1];
                    selected.remove(&previous);
                    excluded.insert(previous);
                }
                if let Some(&read) = branch.providers.get(branch.next) {
                    branch.next += 1;
                    selected.insert(read);
                    break;
                }
                let done = stack.pop().unwrap();
                pending -= size_of::<Branch>() + done.providers.capacity() * size_of::<usize>();
                for id in done.providers {
                    excluded.remove(&id);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{CellId, Decision};
    use super::*;
    use std::collections::BTreeMap;

    fn deadline() -> Instant {
        search::deadline(Instant::now(), search::MAX_BUDGET_MS)
    }

    #[test]
    fn nine_independent_pairs_have_all_minimal_covers() -> Core<()> {
        // Enumerating subsets by size would visit thousands of incomplete
        // candidates before reaching a single cover of the nine fields.
        let recipes = (0..9)
            .map(|i| (Want::Field(i.to_string()), vec![2 * i + 1, 2 * i + 2]))
            .collect();
        let requests = Requests {
            recipes,
            inputs: &BTreeMap::new(),
        };
        let wanted = requests.recipes.keys().cloned().collect::<Vec<_>>();
        let problem = Problem {
            requests: &requests,
            wanted: &wanted,
            enumerators: &[0],
            mandatory: &BTreeSet::from([0]),
        };
        let all = problem.search(true, deadline())?;
        assert!(!all.approximate);
        assert_eq!(all.sets.len(), 1 << wanted.len());
        assert!(all.sets.windows(2).all(|pair| pair[0] < pair[1]));
        for set in &all.sets {
            assert_eq!(set.len(), 1 + wanted.len());
            assert!(problem.missing(set)?.is_none());
        }
        let stopped = problem.search(true, Instant::now())?;
        assert!(stopped.approximate && stopped.sets.is_empty());
        assert!(
            matches!(crate::interrupt::cancel_after(1, || problem.search(false, deadline())),
            Err(CoreError::Limit(m)) if m == crate::interrupt::CANCELLED)
        );
        Ok(())
    }

    #[test]
    fn overlapping_scalar_covers_match_exhaustive_subsets() -> Core<()> {
        let field = Want::Field("x".into());
        let y = Want::Field("y".into());
        let scalar = CellId::fixture("scalar");
        let computed = Want::Cell(scalar);
        let inputs = BTreeMap::from([(scalar, BTreeSet::from([field.clone(), y.clone()]))]);
        let wanted = [computed.clone(), field.clone()];
        let requests = Requests {
            recipes: BTreeMap::from([
                (computed, vec![1, 4]),
                (field, vec![0, 2, 4]),
                (y, vec![2, 3]),
            ]),
            inputs: &inputs,
        };
        let problem = Problem {
            requests: &requests,
            wanted: &wanted,
            enumerators: &[0, 1, 3],
            mandatory: &BTreeSet::new(),
        };
        let covers = |bits: usize| {
            let has = |i: usize| bits & (1usize << i) != 0usize;
            (has(0) || has(1) || has(3))
                && (has(0) || has(2) || has(4))
                && (has(1) || has(4) || has(2) || has(3))
        };
        let mut expected = (0usize..32)
            .filter(|&mask| {
                covers(mask) && (0..5).all(|i| mask & (1 << i) == 0 || !covers(mask ^ (1 << i)))
            })
            .map(|mask| {
                (0..5)
                    .filter(|&i| mask & (1usize << i) != 0)
                    .collect::<Vec<usize>>()
            })
            .collect::<Vec<_>>();
        expected.sort_by(|a, b| a.len().cmp(&b.len()).then(a.cmp(b)));
        assert_eq!(problem.search(true, deadline())?.sets, expected);
        assert_eq!(
            problem.search(false, deadline())?.sets.first(),
            expected.first()
        );
        Ok(())
    }

    #[test]
    fn deep_scalar_chains_terminate_on_a_leaf_or_a_cycle() -> Core<()> {
        let ids = (0..512)
            .map(|i| CellId::fixture(&i.to_string()))
            .collect::<Vec<_>>();
        let root = Want::Cell(ids[0]);
        let leaf = *ids.last().unwrap();
        let mut inputs = ids
            .windows(2)
            .map(|pair| (pair[0], BTreeSet::from([Want::Cell(pair[1])])))
            .collect::<BTreeMap<_, _>>();
        let mut recipes = ids
            .iter()
            .map(|&id| (Want::Cell(id), vec![]))
            .collect::<BTreeMap<_, _>>();
        recipes.insert(Want::Cell(leaf), vec![0]);
        let requests = Requests {
            recipes,
            inputs: &inputs,
        };
        assert!(requests.served([&root], &[0])?.get(&root));
        let mut decision = Decision {
            enumerator: 0,
            reads: vec![0],
            cells: BTreeMap::new(),
            fields: BTreeMap::new(),
            demand: BTreeSet::new(),
            stages: BTreeMap::new(),
        };
        requests.resolve(&root, &mut decision, &BTreeSet::new())?;
        assert_eq!(decision.cells.len(), ids.len());
        assert_eq!(decision.cells[&leaf], Some(0));
        let recipes = requests.recipes;
        inputs.insert(leaf, BTreeSet::from([root.clone()]));
        let cycle = Requests {
            recipes,
            inputs: &inputs,
        };
        assert!(!cycle.served([&root], &[])?.get(&root));
        assert!(cycle.served([&root], &[0])?.get(&root));
        Ok(())
    }
}
