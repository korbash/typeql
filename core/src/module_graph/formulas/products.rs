//! Product declarations publish the same owned result as saved reevaluation.
use super::*;
use crate::storage::ReadCells;
impl Graph {
    /// Decode the Lua call once at the boundary. Saved case formulas contain
    /// only ordered receiver/condition/value/default Cell inputs.
    pub(in crate::module_graph) fn scalar_argument(
        &self,
        argument: &crate::lua_boundary::LuaArgument,
    ) -> Result<CellId> {
        if let Some(reference) = argument.reference() {
            return self.syntax_cell(reference.clone());
        }
        if let Some(dimension) = argument.dimension() {
            return self.syntax_cell(dimension.clone());
        }
        let scalar = argument
            .scalar()
            .ok_or("expected a scalar value or metric expression")?;
        self.literal_cell(scalar, true)
    }
    pub(super) fn case_formula(
        &self,
        receiver: CellId,
        arguments: &[&crate::lua_boundary::LuaArgument],
        site: &crate::lua_boundary::ExpressionSite,
    ) -> Result<CellFormula> {
        use crate::storage::CellInput::Cell;
        use cell_operation::TableKey::{Index, Name};
        if arguments.len() != 1 {
            return Err("case expects one ordered branch table".into());
        }
        let entries = arguments[0]
            .entries()
            .ok_or("case expects one ordered branch table")?;
        let count = entries.keys().filter(|key| matches!(key, Index(_))).count();
        crate::semantics::option_names(
            entries.keys().filter(|key| !matches!(key, Index(_))),
            &["default"],
            "case",
        )?;
        let null =
            crate::lua_boundary::LuaArgument::Scalar(crate::lua_boundary::ScalarSyntax::null());
        let mut inputs = vec![Cell(receiver)];
        for index in 1..=count {
            let branch = entries
                .get(&Index(index))
                .ok_or("case expects a dense branch array")?;
            let pair = branch
                .entries()
                .ok_or("case branches must be {condition, value} tables")?;
            if pair.keys().any(|key| !matches!(key, Index(1 | 2))) {
                return Err("case branches must be {condition, value} tables".into());
            }
            let condition = pair.get(&Index(1)).ok_or("case branch needs a condition")?;
            let condition = self.scalar_argument(condition)?;
            inputs.push(Cell(condition));
            let value = self.scalar_argument(pair.get(&Index(2)).unwrap_or(&null))?;
            inputs.push(Cell(value));
        }
        inputs.push(Cell(self.scalar_argument(
            entries.get(&Name("default".into())).unwrap_or(&null),
        )?));
        // Branches are scoped by the conditions as they are read on the fact.
        let mut formula = self.lift_totals(CellFormula {
            operation: Operation::Case,
            inputs,
        })?;
        Self::scope_case_values(&mut formula.inputs, Some(site))?;
        Ok(formula)
    }

    pub(in crate::module_graph) fn scope_case_values(
        inputs: &mut [crate::storage::CellInput],
        site: Option<&crate::lua_boundary::ExpressionSite>,
    ) -> Result<BTreeSet<CellId>> {
        use crate::storage::CellInput::Cell;
        let mut repairs = BTreeSet::new();
        if inputs.len() < 2 || inputs.len() % 2 != 0 {
            return Ok(repairs);
        }
        let mut guards = Vec::new();
        for index in (1..inputs.len() - 1).step_by(2) {
            let (Cell(condition), Cell(value)) = (&inputs[index], &inputs[index + 1]) else {
                unreachable!()
            };
            let condition = Self::case_value_in_scope(*condition, &guards, site, &mut repairs)?;
            let value = *value;
            inputs[index] = Cell(condition);
            guards.push((condition, true));
            inputs[index + 1] = Cell(Self::case_value_in_scope(value, &guards, site, &mut repairs)?);
            guards.last_mut().expect("current guard").1 = false;
        }
        if let Some(Cell(default)) = inputs.last_mut() {
            *default = Self::case_value_in_scope(*default, &guards, site, &mut repairs)?;
        }
        Ok(repairs)
    }

    /// A member or cast can need a proof before a value exists to retype.
    /// Construct its branch use from the same recipes and keep it as an
    /// ordinary immutable input to the case.
    fn case_value_in_scope(
        value: CellId,
        guards: &[(CellId, bool)],
        site: Option<&crate::lua_boundary::ExpressionSite>,
        repairs: &mut BTreeSet<CellId>,
    ) -> Result<CellId> {
        use crate::semantic_plan::values::Value;
        crate::context::with(|c| {
            let store = &c.store;
            if guards.is_empty() {
                return Ok(value);
            }
            let invalid = matches!(store.require_result(&value)?.value, Value::Error(_));
            // The evaluator narrows ordinary legal values in place. A mixed
            // product projection also needs a branch-specific SQL carrier.
            // A name with several definitions is selected again for the
            // narrowed receiver (semantics §3.2, §7.5).
            if !invalid && !Self::case_needs_branch_read(value)? {
                return Ok(value);
            }
            let mut memo = BTreeMap::new();
            let refined = Self::refine_case_value(value, guards, &mut memo)?;
            if matches!(store.require_result(&refined)?.value, Value::Error(_)) {
                return Ok(value);
            }
            if invalid && site.is_none() {
                for (before, after) in &memo {
                    if before != after
                        && matches!(store.require_result(before)?.value, Value::Error(_))
                        && !matches!(store.require_result(after)?.value, Value::Error(_))
                    {
                        repairs.insert(*before);
                    }
                }
            }
            let Some(site) = site
                .filter(|_| invalid)
                .and_then(|site| site.location.as_ref())
            else {
                return Ok(refined);
            };
            let module = store.saved_name_context().map(|(module, _)| module);
            for (key, name) in store.cell_diagnostic_names(module.as_deref())? {
                let replaced = memo.get(&name.cell).is_some_and(|cell| *cell != name.cell);
                let expression = matches!(
                    name.metadata.diagnostic_subject(),
                    Some(crate::storage::DiagnosticSubject::Site { .. })
                );
                let local = name
                    .metadata
                    .diagnostic()
                    .is_some_and(|diagnostic| diagnostic.location.path == site.path);
                if replaced && expression && local {
                    store.cell_delete_name(&key)?;
                }
            }
            Ok(refined)
        })
    }

    // A valid scalar case already scoped the projections in its own arms.
    // Outer guards can narrow its result through the branch evaluator. Rebuilding
    // its inputs per use duplicates shared cases under every combination of
    // guards. Mixed and product outputs can still need a carrier at this use.
    fn scalar_case(dtype: &crate::semantic_plan::values::StaticType) -> Result<bool> {
        use crate::semantic_plan::values::StaticType;
        use crate::storage_kind::StorageKind;
        let StaticType::Metric(metric) = dtype else {
            return Ok(false);
        };
        Ok(!matches!(
            metric.result.storage_kind()?,
            StorageKind::Any | StorageKind::Record | StorageKind::Unknown
        ))
    }

    fn case_needs_branch_read(value: CellId) -> Result<bool> {
        use crate::semantic_plan::evaluation::current_fact_input;
        use crate::semantic_plan::values::StaticType;
        use crate::storage::CellInput::Cell;
        crate::context::with(|c| {
            let mut seen = std::collections::BTreeSet::new();
            let mut pending = vec![value];
            while let Some(cell) = pending.pop() {
                if !seen.insert(cell) {
                    continue;
                }
                let formula = c.store.formula(&cell)?.ok_or("missing case value recipe")?;
                if matches!(formula.operation, Operation::Case)
                    && Self::scalar_case(&c.store.require_result(&cell)?.r#type)?
                {
                    continue;
                }
                if matches!(&formula.operation, Operation::PiecewiseMember(member) if member.scope.is_some()) {
                    return Ok(true);
                }
                if matches!(&formula.operation, Operation::Member(member) if member.projection) {
                    if let StaticType::Metric(dtype) = c.store.require_result(&cell)?.r#type {
                        if dtype.result.storage_kind()? == crate::storage_kind::StorageKind::Any {
                            return Ok(true);
                        }
                    }
                }
                for input in &formula.inputs {
                    if let Cell(child) = input {
                        if current_fact_input(&formula, child) {
                            pending.push(*child);
                        }
                    }
                }
            }
            Ok(false)
        })
    }

    fn refine_case_value(
        cell: CellId,
        guards: &[(CellId, bool)],
        memo: &mut BTreeMap<CellId, CellId>,
    ) -> Result<CellId> {
        use crate::semantic_plan::evaluation::current_fact_input;
        use crate::semantic_plan::values::StaticType;
        use crate::storage::CellInput::Cell;
        crate::context::with(|c| {
            if let Some(found) = memo.get(&cell) {
                return Ok(*found);
            }
            let store = &c.store;
            let mut fetch = store.fetch();
            let (formula, before) = fetch.read(&cell)?;
            let mut refined = formula.clone();
            let mut changed = false;
            let scoped = matches!(formula.operation, Operation::Case)
                && Self::scalar_case(&before.r#type)?;
            for input in &mut refined.inputs {
                if let Cell(child) = input {
                    if !scoped && current_fact_input(&formula, child) {
                        let replacement = Self::refine_case_value(*child, guards, memo)?;
                        changed |= *child != replacement;
                        *child = replacement;
                    }
                }
            }
            let mut result = cell;
            if changed {
                let reselected = match &refined.operation {
                    Operation::Member(member) => {
                        !member.projection && matches!(before.r#type, StaticType::Error)
                    }
                    Operation::PiecewiseMember(member) => member.scope.is_some(),
                    _ => false,
                };
                if reselected {
                    refined = cell_evaluator()?
                        .select_decision(&refined, store.names(), fetch)?
                        .formula;
                }
                result = complete(refined)?;
            }
            let value = store.require_result(&result)?;
            if matches!(value.r#type, StaticType::Metric(_)) {
                let refinement = CellFormula {
                    operation: Operation::Refine(
                        guards.iter().map(|(_, matched)| *matched).collect(),
                    ),
                    inputs: std::iter::once(Cell(result))
                        .chain(guards.iter().map(|(condition, _)| Cell(*condition)))
                        .collect(),
                };
                result = complete_if(refinement, None, |refined| {
                    matches!(refined.r#type, StaticType::Metric(_))
                        && refined.type_id() != value.type_id()
                })?
                .unwrap_or(result);
            }
            memo.insert(cell, result);
            Ok(result)
        })
    }
}

impl Graph {
    pub(super) fn logical_union(
        &mut self,
        site: &crate::lua_boundary::ExpressionSite,
        name: &str,
        alternatives: Vec<crate::lua_boundary::DimensionInput>,
    ) -> Result<()> {
        // A single alternative is that dimension's population.
        if alternatives.is_empty() {
            return Err("tq.one_of expects a non-empty array of dimensions".into());
        }
        let mut inputs = Vec::with_capacity(alternatives.len());
        for input in alternatives {
            let branch = self.syntax_cell(input.clone())?;
            if let crate::lua_boundary::DimensionInput::Address(address) = input {
                if self.local_dimension(branch, false)? {
                    self.united.insert(address);
                }
            }
            inputs.push(crate::storage::CellInput::Cell(branch));
        }
        self.complete_union(site, name, inputs)
    }
}
