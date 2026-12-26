//! Information shared by every way an ordered CASE can produce a
//! requested result. Reuse the forward evaluator's reachability rules.
use super::*;
use std::collections::BTreeSet;

type Tests = BTreeSet<(CellId, bool)>;

pub(in crate::semantic_plan::evaluation) enum CaseResult {
    Values(Type),
    Range(Interval),
}

impl CaseResult {
    fn possible(&self, value: &StaticType) -> Result<bool> {
        // An arbitrary metric may also be NULL outside its domain.
        let StaticType::Literal(dtype) = value else {
            return Ok(true);
        };
        match self {
            Self::Values(allowed) => Ok(!dtype.disjoint(allowed)?),
            Self::Range(range) => {
                let null = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
                Ok(dtype != &null && range.contains(dtype) != Some(false))
            }
        }
    }

    /// Process each shared subexpression once per restriction. No path
    /// expansion or recursive retyping of a child under its parent's tests.
    pub(in crate::semantic_plan::evaluation) fn implications(
        &self,
        evaluator: &mut Evaluator,
        subject: CellId,
        fetch: &mut Fetch<'_>,
        pending: &mut Vec<(CellId, bool)>,
    ) -> Result<()> {
        let root = property_at_read(subject, fetch)?;
        if !matches!(root.formula.operation, Operation::Case) {
            return Ok(());
        }
        let mut stack = vec![(subject, root, false)];
        let mut known = BTreeMap::new();
        while let Some((id, case, ready)) = stack.pop() {
            crate::interrupt::check()?;
            if known.contains_key(&id) {
                continue;
            }
            if !ready {
                stack.push((id, case.clone(), true));
                let inputs = &case.formula.inputs;
                for (i, input) in inputs.iter().enumerate().skip(1) {
                    if i % 2 == 1 && i + 1 != inputs.len() {
                        continue;
                    }
                    let CellInput::Cell(value) = input else {
                        continue;
                    };
                    if !known.contains_key(value)
                        && matches!(fetch.cell(value)?.result.value, Value::Metric(_))
                    {
                        let child = property_at_read(*value, fetch)?;
                        if matches!(child.formula.operation, Operation::Case) {
                            stack.push((*value, child, false));
                        }
                    }
                }
                continue;
            }
            let tests = self.shared_tests(evaluator, &case.formula.inputs, &known, fetch)?;
            known.insert(id, tests);
        }
        pending.extend(known.remove(&subject).unwrap_or_default());
        Ok(())
    }

    fn shared_tests(
        &self,
        evaluator: &mut Evaluator,
        inputs: &[CellInput],
        known: &BTreeMap<CellId, Tests>,
        fetch: &mut Fetch<'_>,
    ) -> Result<Tests> {
        let [CellInput::Cell(receiver), pairs @ .., default] = inputs else {
            return Ok(Tests::new());
        };
        let population = source::for_cell(receiver, fetch)?;
        let mut remaining = BranchBounds::new(*receiver, population.clone(), true);
        let mut rejected = Tests::new();
        let mut common: Option<Tests> = None;
        let arms = pairs
            .chunks_exact(2)
            .map(|p| (Some(&p[0]), &p[1]))
            .chain(std::iter::once((None, default)));
        for (condition, value) in arms {
            crate::interrupt::check()?;
            // In particular, an exhaustive discriminator leaves no
            // implicit NULL path through the default.
            if !remaining.reachable {
                break;
            }
            let CellInput::Cell(value) = value else {
                return Ok(Tests::new());
            };
            let test = match condition {
                Some(CellInput::Cell(id))
                    if matches!(fetch.cell(id)?.result.value, Value::Metric(_))
                        && source::for_cell(id, fetch)?.covers(&population)? =>
                {
                    Some(*id)
                }
                _ => None,
            };
            if self.possible(&fetch.cell(value)?.result.r#type)? {
                let nested = match known.get(value) {
                    Some(tests) if source::for_cell(value, fetch)?.covers(&population)? => {
                        Some(tests)
                    }
                    _ => None,
                };
                if let Some(shared) = &mut common {
                    shared.retain(|pair| {
                        rejected.contains(pair)
                            || test == Some(pair.0) && pair.1
                            || nested.is_some_and(|inner| inner.contains(pair))
                    });
                    if shared.is_empty() {
                        break;
                    }
                } else {
                    let mut path = rejected.clone();
                    path.extend(test.map(|id| (id, true)));
                    if let Some(inner) = nested {
                        path.extend(inner.iter().copied());
                    }
                    common = Some(path);
                }
            }
            if let Some(id) = test {
                rejected.insert((id, false));
                evaluator.for_each_test(id, Outcome::NotTrue, fetch, |proof, outcome| {
                    remaining.assume(proof, outcome)
                })?;
            }
        }
        Ok(common.unwrap_or_default())
    }
}
