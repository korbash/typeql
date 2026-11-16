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

impl Graph {
    /// Decode the Lua call once at the boundary. Saved case formulas contain
    /// only ordered receiver/condition/value/default Cell inputs.
    fn case_argument(&self, argument: &Value) -> Result<CellId> {
        if let Some(reference)=argument.get("reference") {return self.reference_cell(reference);}
        if let Some(dimension)=argument.get("dimension") {return self.type_reference_cell(dimension);}
        let carrier=match argument["kind"].as_str() {
            Some("nil")=>"Null", Some("boolean")=>"Bool", Some("number")=>"Number", Some("string")=>"String",
            _=>return Err("case expects scalar values or metric expressions".into()),
        };
        let semantics=self.semantics()?;
        let dtype=if let Some(explicit)=argument.get("dtype") {self.type_reference_cell(explicit)?}
            else {
                let key=text(&semantics["builtins"][carrier])?;
                let key=if carrier=="Null" {key.into()} else {crate::context::with_sets(|sets|crate::membership::literal(sets,&argument["value"],key))?};
                type_cell(&key,&self.named_types)?
            };
        complete(CellFormula {operation:"literal".into(),inputs:vec![crate::storage::CellInput::Cell(dtype)],literals:argument["value"].clone()})
    }
    pub(super) fn case_formula(&self, receiver:CellId, arguments:&[Value])->Result<CellFormula> {
        use crate::storage::CellInput::Cell;
        if arguments.len()!=1 {return Err("case expects one ordered branch table".into());}
        let entries=arguments[0]["entries"].as_object().ok_or("case expects one ordered branch table")?;
        let count=entries.keys().filter(|key|key.starts_with("n:")).count();
        if entries.keys().any(|key|key!="s:default" && !key.starts_with("n:")) {return Err("case accepts ordered branches and default only".into());}
        let null=json!({"kind":"nil","value":null});
        let mut inputs=vec![Cell(receiver)];
        for index in 1..=count {
            let branch=entries.get(&format!("n:{index}")).ok_or("case expects a dense branch array")?;
            let pair=branch["entries"].as_object().ok_or("case branches must be {condition, value} tables")?;
            if pair.keys().any(|key|!matches!(key.as_str(),"n:1"|"n:2")) {return Err("case branches must be {condition, value} tables".into());}
            let condition=pair.get("n:1").ok_or("case branch needs a condition")?;
            inputs.push(Cell(self.case_argument(condition)?));
            inputs.push(Cell(self.case_argument(pair.get("n:2").unwrap_or(&null))?));
        }
        inputs.push(Cell(self.case_argument(entries.get("s:default").unwrap_or(&null))?));
        Ok(CellFormula {operation:"case".into(),inputs,literals:Value::Null})
    }
}
