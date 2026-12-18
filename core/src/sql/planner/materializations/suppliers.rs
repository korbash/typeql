//! One path through the query search. Branch by the source of each want,
//! not by subsets of the tables. The union gives precisely the reads used,
//! including non-minimal covers and a shared read used by several wants.
use super::ChoiceKey;
use super::{planning_charge, BTreeMap, BTreeSet, Core, Decision, Demand, Requests, Want};

// Stable even when reference_keys expands demand and decides this record
// again. Try the enumerator first, then the remaining recipes in name order.
pub(super) fn supplier(
    binding: &str,
    enumerator: usize,
    want: &Want,
    recipes: &[usize],
    choose: &mut impl FnMut(ChoiceKey, &[usize]) -> Core<usize>,
) -> Core<usize> {
    let key = ChoiceKey::Supplier(binding.into(), want.clone());
    if let Ok(pos) = recipes.binary_search(&enumerator) {
        let mut ordered = recipes.to_vec();
        ordered[..=pos].rotate_right(1);
        Ok(ordered[choose(key, &ordered)?])
    } else {
        Ok(recipes[choose(key, recipes)?])
    }
}

pub(super) fn select(
    binding: &str,
    enumerators: &[usize],
    demand: &Demand,
    requests: &Requests<'_>,
    mut choose: impl FnMut(ChoiceKey, &[usize]) -> Core<usize>,
) -> Core<Decision> {
    // A proven partition is a record with one read and no other suppliers.
    // Try a covering enumerator before separating enumeration from the
    // values. Retain every alternative and stable order within each group.
    // A timed-out second branch must not lose the one-read incumbent.
    let mut ranked = Vec::with_capacity(enumerators.len());
    for &index in enumerators {
        let mut covers = true;
        for want in &demand.wants {
            planning_charge(1)?;
            let recipes = &requests.recipes[want];
            if !recipes.is_empty() && recipes.binary_search(&index).is_err() {
                covers = false;
                break;
            }
        }
        ranked.push((index, covers));
    }
    ranked.sort_by_key(|(_, covers)| !covers);
    let ordered = ranked
        .into_iter()
        .map(|(index, _)| index)
        .collect::<Vec<_>>();
    let enumerator = ordered[choose(ChoiceKey::Enumerator(binding.into()), &ordered)?];
    let mut reads = BTreeSet::from([enumerator]);
    let mut fields = BTreeMap::new();
    let mut cells = BTreeMap::new();
    let mut wants = BTreeSet::new();
    for &key in &demand.computed {
        planning_charge(1)?;
        cells.insert(key, None);
        wants.insert(Want::Cell(key));
    }
    for want in &demand.wants {
        planning_charge(1)?;
        let recipes = &requests.recipes[want];
        // The demand pass can see a wider field than the record serves.
        // Leave that miss to lowering, as in the uncosted planner.
        if recipes.is_empty() {
            continue;
        }
        let source = supplier(binding, enumerator, want, recipes, &mut choose)?;
        reads.insert(source);
        wants.insert(want.clone());
        match want {
            Want::Field(field) => {
                fields.insert(field.clone(), source);
            }
            Want::Cell(key) => {
                cells.insert(*key, Some(source));
            }
        }
    }
    Ok(Decision {
        enumerator,
        reads: reads.into_iter().collect(),
        fields,
        demand: wants,
        cells,
        stages: demand.stages.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::CellId;

    #[test]
    fn nine_pairs_have_all_512_covers() {
        let recipes: BTreeMap<_, _> = (0..9)
            .map(|i| (Want::Field(i.to_string()), vec![2 * i + 1, 2 * i + 2]))
            .collect();
        let demand = Demand {
            wants: recipes.keys().cloned().collect(),
            ..Demand::default()
        };
        let requests = Requests {
            recipes,
            inputs: &demand.inputs,
        };
        for mask in 0..512 {
            let mut digits = mask;
            let decision = select("r", &[0], &demand, &requests, |_, options| {
                let count = options.len();
                if count == 1 {
                    return Ok(0);
                }
                assert_eq!(count, 2);
                let choice = digits % count;
                digits /= count;
                Ok(choice)
            })
            .unwrap();
            let expected = (0..9)
                .map(|i| 2 * i + 1 + ((mask >> i) & 1))
                .collect::<Vec<_>>();
            assert_eq!(decision.reads[0], 0);
            assert_eq!(&decision.reads[1..], expected.as_slice());
        }
    }

    #[test]
    fn shared_and_separate_suppliers_with_either_enumerator() {
        let field = Want::Field("x".into());
        let stored = CellId::fixture("y");
        let computed = CellId::fixture("z");
        let cell = Want::Cell(stored);
        let recipes = BTreeMap::from([(field, vec![0, 2]), (cell, vec![1, 2])]);
        let demand = Demand {
            wants: recipes.keys().cloned().collect(),
            computed: BTreeSet::from([computed]),
            ..Demand::default()
        };
        let requests = Requests {
            recipes,
            inputs: &demand.inputs,
        };
        let mut seen = BTreeSet::new();
        for mut digits in 0..8 {
            let decision = select("r", &[0, 2], &demand, &requests, |_, options| {
                let count = options.len();
                if count == 1 {
                    return Ok(0);
                }
                let choice = digits % count;
                digits /= count;
                Ok(choice)
            })
            .unwrap();
            let x = decision.fields["x"];
            if seen.is_empty() {
                assert_eq!(
                    decision.reads,
                    vec![2],
                    "first trial must cover the whole request"
                );
            }
            let y = decision.cells[&stored].unwrap();
            assert_eq!(decision.cells[&computed], None);
            let reads = BTreeSet::from([decision.enumerator, x, y]);
            assert_eq!(decision.reads, reads.into_iter().collect::<Vec<_>>());
            seen.insert((decision.enumerator, x, y));
        }
        for enumerator in [0, 2] {
            for x in [0, 2] {
                for y in [1, 2] {
                    assert!(seen.contains(&(enumerator, x, y)));
                }
            }
        }
    }
}
