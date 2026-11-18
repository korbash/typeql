//! Typed parameters of explicit implementations. Physical addresses never enter
//! these formulas or the logical declaration/type graph.
use super::*;
impl Evaluator {
    pub(super) fn implementation(
        &mut self,
        formula: &CellFormula,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let input = |index: usize,
                     fetch: &mut dyn FnMut(&CellId) -> Result<(CellFormula, Completed)>|
         -> Result<(CellId, Completed)> {
            let Some(CellInput::Cell(cell)) = formula.inputs.get(index) else {
                return Err("implementation parameter is missing its typed input".into());
            };
            let (formula, value) = fetch(cell)?;
            value.validate_inputs(&formula)?;
            Ok((cell.clone(), value))
        };
        let (domain_id, domain) = input(0, fetch)?;
        let StaticType::Set(domain) = domain.r#type else {
            return Err("implementation read requires a represented dimension".into());
        };
        if formula.operation == "implementation-read" {
            let binding = formula.literals["binding"]
                .as_str()
                .ok_or("implementation read has no selected source")?
                .into();
            return Completed::new(
                Value::Set {
                    plan: super::super::values::SetPlan::Static(domain.clone()),
                    source: Some(Source::Read { binding }),
                },
                StaticType::Set(domain),
            );
        }
        let (_, selection) = input(1, fetch)?;
        let Value::Composition { members, .. } = selection.value else {
            return Err("stored column needs its representation view".into());
        };
        let name = formula.literals["column"]
            .as_str()
            .ok_or("stored column needs a name")?;
        let represented = members
            .iter()
            .find(|(column, _)| column == name)
            .ok_or("stored column is absent from the current representation view")?;
        let (_, represented) = fetch(&represented.1)?;
        let (Value::Metric(plan), StaticType::Metric(dtype)) =
            (represented.value, represented.r#type)
        else {
            return Err("stored column must represent a metric".into());
        };
        let source = Source::Input(domain_id);
        let expression = Expr::Node(Box::new(Expression::Field {
            meta: Default::default(),
            plan: source.clone(),
            name: formula.literals["column"]
                .as_str()
                .ok_or("stored column needs a name")?
                .into(),
        }));
        Completed::new(
            Value::Metric(MetricPlan {
                shape: plan.shape,
                source,
                formula: expression.clone(),
                expression,
                properties: plan.properties,
                unique: plan.unique,
            }),
            StaticType::Metric(MetricType {
                domain,
                result: dtype.result,
            }),
        )
    }
}
