//! Logical unions share this body during construction and substitution.
use super::*;
use crate::formula::ExpressionKind;
use crate::semantic_plan::values::SetPlan;
impl Evaluator {
    pub(super) fn union(
        &mut self,
        formula: &CellFormula,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Completed> {
        let mut dtype = Type::empty();
        let mut sources = Vec::new();
        let mut has_branch = false;
        for input in &formula.inputs {
            let CellInput::Cell(id) = input else { continue };
            let (f, value) = fetch.read(id)?;
            value.validate_inputs(&f)?;
            if let Value::Error(cause) = value.value {
                return Completed::new(Value::Error(cause), StaticType::Error);
            }
            let owner = crate::history::unwrapped(*id, fetch)?;
            has_branch |= matches!(
                fetch.cell(&owner)?.formula.operation,
                Operation::HistoryBranch(_)
            );
            let (key, source) = if let StaticType::Set(part) = &value.r#type {
                (part.clone(), Source::Input(id.clone()))
            } else if matches!(value.r#type, StaticType::Metric(_)) {
                let input = Input {
                    cell: id.clone(),
                    formula: f,
                    value,
                };
                let (key, population) = self.membership_target(&input, fetch)?;
                let source = population
                    .map(|population| population.source)
                    .unwrap_or_else(|| Source::Filter {
                        proof: None,
                        input: Box::new(Source::Input(id.clone())),
                        predicate: Expr::Node(Box::new(Expression {
                            meta: Default::default(),
                            kind: ExpressionKind::Literal {
                                value: false.into(),
                            },
                        })),
                    });
                (key, source)
            } else {
                return Err("one_of expects dimensions or metrics as Defined(f)".into());
            };
            dtype = dtype.union(&key)?;
            sources.push(source);
        }
        if has_branch {
            return Err("history one_of requires declared branches of one family".into());
        }
        if sources.is_empty() {
            return Err("one_of expects dimensions".into());
        }
        Completed::new(
            Value::Set {
                plan: SetPlan::Static(dtype.clone()),
                source: Some(Source::Union(sources)),
            },
            StaticType::Set(dtype),
        )
    }
}
