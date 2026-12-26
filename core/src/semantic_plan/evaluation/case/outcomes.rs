//! Project the joint preimage onto unconditional premises for consumers
//! that can only use a single conjunction (including physical recovery).
use super::*;

pub(in crate::semantic_plan::evaluation) enum CaseResult {
    Values(Type),
    Range(Interval),
}

impl CaseResult {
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
        let _scope = evaluator.branches.budget.enter();
        let (target, range) = match self {
            Self::Values(allowed) => (allowed.clone(), None),
            Self::Range(range) => (
                range.narrow(value_type(&root.result)?.clone())?,
                Some(range),
            ),
        };
        let rows = evaluator.case_preimage(
            BranchBounds::of_fact(),
            &root.formula,
            &target,
            range,
            fetch,
            0,
        )?;
        let Some(first) = rows.first() else {
            return Ok(());
        };
        let boolean = evaluator.builtins.require("Bool")?;
        let flag = boolean.union(evaluator.builtins.require("Null")?)?;
        let truth = boolean.literal(&true.into())?;
        for id in first.types.keys() {
            crate::interrupt::check()?;
            if !value_type(&fetch.cell(id)?.result)?.subtype(&flag)? {
                continue;
            }
            let decision = Decision::selected(first.types.get(id), &truth)?;
            let Some(answer) = decision.known() else {
                continue;
            };
            let mut common = true;
            for other in rows.iter().skip(1) {
                if Decision::selected(other.types.get(id), &truth)? != decision {
                    common = false;
                    break;
                }
            }
            if common {
                pending.push((*id, answer));
            }
        }
        Ok(())
    }
}
