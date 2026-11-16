//! Logical unions and row constraints share this body during construction and substitution.
use super::*;
use crate::semantic_plan::values::SetPlan;
impl Evaluator {
    pub(super) fn union(&mut self, formula:&CellFormula, fetch:&mut impl FnMut(&CellId)->Result<(CellFormula,Completed)>)->Result<Completed> {
        let mut dtype="0".to_owned();let mut sources=Vec::new();
        for input in &formula.inputs {
            let CellInput::Cell(id)=input else {continue};
            let (f,value)=fetch(id)?;value.validate_inputs(&f)?;
            if let Value::Error(cause)=value.value {return Completed::new(Value::Error(cause),StaticType::Error);}
            let (key,source)=if let StaticType::Set(part)=&value.r#type {(part.restore(&mut self.sets)?,Source::Input(id.clone()))}
                else if matches!(value.r#type,StaticType::Metric(_)) {
                    let input=Input{cell:id.clone(),formula:f,value};
                    let (key,population)=self.membership_target(&input,fetch)?;
                    let source=population.map(|population|population.source).unwrap_or_else(||Source::Filter{input:Box::new(Source::Input(id.clone())),predicate:Expr::Node(Box::new(Expression::Literal{meta:Default::default(),value:false.into()}))});
                    (key,source)
                } else {return Err("one_of expects dimensions or metrics as Defined(f)".into())};
            dtype=self.sets.combine("union",&dtype,&key)?;
            sources.push(source);
        }
        if sources.is_empty() {return Err("one_of expects dimensions".into());}
        let dtype=Type::capture(&self.sets,&dtype)?;
        Completed::new(Value::Set{plan:SetPlan::Static(dtype.clone()),source:Some(Source::Union(sources))},StaticType::Set(dtype))
    }
    pub(super) fn variants(&mut self, formula:&CellFormula, fetch:&mut impl FnMut(&CellId)->Result<(CellFormula,Completed)>)->Result<Completed> {
        let names:Vec<Vec<String>>=serde_json::from_value(formula.literals.clone()).map_err(|_|crate::CoreError::Invalid("invalid dimension variants".into()))?;
        if names.is_empty() {return Err("dimension variants must be non-empty".into());}
        let mut inputs=formula.inputs.iter();let mut dependencies=Vec::new();let mut types=Vec::new();
        for (branch,names) in names.into_iter().enumerate() {
            let mut row_types=Vec::new();
            for name in names {
                let Some(CellInput::Cell(field))=inputs.next() else {return Err("variant missing metric input".into())};
                let Some(CellInput::Cell(dtype))=inputs.next() else {return Err("variant missing type input".into())};
                let (ff,metric)=fetch(field)?;metric.validate_inputs(&ff)?;
                let (tf,subset)=fetch(dtype)?;subset.validate_inputs(&tf)?;
                for v in [&metric,&subset] {if let Value::Error(cause)=&v.value {return Completed::new(Value::Error(cause.clone()),StaticType::Error);}}
                let StaticType::Metric(contract)=metric.r#type else {return Err("variant field is not a metric".into())};
                let StaticType::Set(subset)=subset.r#type else {return Err("variant field requires a dimension".into())};
                let expected=contract.result.restore(&mut self.sets)?;let actual=subset.restore(&mut self.sets)?;
                if !self.sets.subtype(&actual,&expected)? {return Err(format!("variant is outside metric contract {name}").into());}
                row_types.push((name,StaticType::Set(subset)));dependencies.extend([field.clone(),dtype.clone()]);
            }
            types.push((branch.to_string(),StaticType::Composition(row_types)));
        }
        if inputs.next().is_some() {return Err("variant has unconsumed inputs".into());}
        Completed::new(Value::Composition{members:vec![],constraints:dependencies},StaticType::Composition(types))
    }
}
