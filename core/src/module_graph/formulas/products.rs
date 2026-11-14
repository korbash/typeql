//! Product declarations publish the same owned result as saved reevaluation.
use super::*;
impl Graph {
    pub(super) fn value_anchor<'a>(
        &mut self,
        arguments: impl IntoIterator<Item = &'a Value>,
    ) -> Result<Expression> {
        let mut anchor = None;
        for argument in arguments {
            if let Some(reference) = argument.get("reference") {
                let value = self.expression(reference)?;
                let raw = crate::catalog::metric_data(value.raw)?;
                let nonunit =
                    crate::context::with(|c| c.catalog.borrow().sources.key(raw.source_id))?
                        != "unit";
                if anchor.is_none() || nonunit {
                    anchor = Some(value);
                    if nonunit {
                        break;
                    }
                }
            }
        }
        Ok(match anchor {
            Some(value) => value,
            None => {
                let semantics = self.semantics()?;
                let dtype = text(&semantics["builtins"]["Null"])?;
                let raw = metric_id(&crate::metric_create::create(
                    &json!({"scalar":{"method":"scalar_result","left":dtype,"null":semantics["null"]},"expression":{"tag":"null"}}),
                    crate::metric_create::Draft {
                        source: json!({"tag":"unit"}),
                        explicit_returns: true,
                        ..Default::default()
                    },
                )?)?;
                let cell = self.formula_input(raw, dtype)?;
                let facade = handle("cell-unit-product-anchor", &cell)?;
                definition(
                    facade,
                    json!({"kind":"Metric","native_id":raw,"project":null}))?;
                Expression {
                    cell,
                    facade,
                    raw,
                    dtype: dtype.into(),
                    project: 0,
                    source: None,
                    declaration: None,
                    dimension: false,
                    method: None,
                    namespace: None,
                    projection: None,
                }
            }
        })
    }

    pub(super) fn product_value(&mut self,record:&Value)->Result<()> {
        let formula=self.construction_formula(record)?;
        let cell=complete_record(record,formula)?;
        let facade=self.cell_view(&cell,None)?;
        self.cells.insert(facade,cell);
        self.values.insert(text(&record["ref"])?.into(),json!(facade));
        self.projections.insert(facade,text(&record["ref"])?.into());
        Ok(())
    }
}
