//! Names and storage annotations do not participate in formula identity.
use super::*;
impl Graph {
    pub(super) fn relation_call(
        &mut self,
        record: &Value,
        callee: &Expression,
        arguments: &[Value],
        inputs: Vec<CellId>,
        syntax: Value,
    ) -> Result<()> {
        let method = callee.method.as_deref().unwrap();
        let receiver =
            self.expression(&arguments.first().ok_or("lookup needs a receiver")?["reference"])?;
        let target = crate::catalog::metric_data(callee.raw)?;
        let source = crate::context::with(|c| c.catalog.borrow().sources.expand(target.source_id))?;
        let dimensions = source["dimension_metrics"]
            .as_array()
            .ok_or("computed tq.relation requires exactly one grouping metric")?;
        if dimensions.len() != 1 {
            return Err("computed tq.relation requires exactly one grouping metric".into());
        }
        let by = crate::catalog::metric_data(integer(&dimensions[0])?)?;
        let mut parent = crate::catalog::metric_data(receiver.raw)?;
        if parent.shape == crate::catalog::MetricShape::Row {
            let plan = parent
                .plan
                .map(|id| crate::context::with(|c| c.catalog.borrow().plans.get(&id)))
                .transpose()?
                .flatten();
            let identity = plan
                .as_ref()
                .and_then(|p| p.identity.as_deref())
                .unwrap_or("__fact");
            parent = crate::catalog::metric_data(
                *parent
                    .fields
                    .get(identity)
                    .or_else(|| parent.fields.get("id"))
                    .ok_or("lookup receiver needs an identity")?,
            )?;
        }
        let mut dtype = callee.dtype.clone();
        if parent.nullable || method == "asof" {
            let null = self.semantics()?["null"].clone();
            dtype = crate::context::with_sets(|e| e.combine("union", &dtype, text(&null)?))?;
        }
        let fallback = arguments
            .get(1)
            .and_then(|v| v["entries"]["s:fallback"]["value"].as_str())
            .unwrap_or("none");
        if method == "asof" && fallback != "none" && fallback != "next" {
            return Err("asof fallback must be 'next'".into());
        }
        let expression = json!({"tag":"metric_relation","name":method,"parent":parent.expression,"key":by.expression,"value":target.expression,"value_source":source,"asof":if method=="asof"{json!(fallback)}else{Value::Null}});
        let result = crate::metric_create::evaluate(
            &json!({"scalar":{"method":"scalar_result","left":dtype,"null":self.semantics()?["null"]},
            "expression":expression,"formula":expression,"metric":{"project_id":parent.project_id,"shape":"scalar","source":parent.source(),"explicit_returns":true,"parents":[parent.id,by.id,target.id]}}),
        )?;
        self.expression_result(
            record,
            &receiver,
            metric_id(&result)?,
            &dtype,
            "call",
            inputs,
            json!({"method":method,"arguments":syntax}),
            None,
        )
    }
}
