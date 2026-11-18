//! Registration is an ordinary immutable cell subscribed to one Name family.
use super::*;
use crate::storage::CellNameKey;
impl Evaluator {
    pub(super) fn select_metric_family(&mut self,formula:&CellFormula,
        mut name:impl FnMut(&CellNameKey)->Result<Vec<NameBinding>>,
        _fetch:impl FnMut(&CellId)->Result<(CellFormula,Completed)>,
    )->Result<Selection> {
        let key:CellNameKey=serde_json::from_value(formula.literals.clone()).map_err(|e|crate::CoreError::Invalid(e.to_string()))?;
        let mut selected=formula.clone();
        selected.inputs=name(&key)?.into_iter().map(|binding|CellInput::Cell(binding.cell)).collect::<std::collections::BTreeSet<_>>().into_iter().chain([CellInput::Name(key)]).collect();
        Ok(Selection{formula:selected,names:vec![],response:serde_json::json!({}),declarations:vec![],candidates:vec![],result_types:Default::default()})
    }
    pub(super) fn metric_family(&mut self,formula:&CellFormula,fetch:&mut impl FnMut(&CellId)->Result<(CellFormula,Completed)>)->Result<Completed> {
        let mut domains=Vec::new();
        for input in &formula.inputs {if let CellInput::Cell(cell)=input {
            if let Some(shape)=Self::metric_shape(cell,&mut *fetch)? {domains.push(shape.domain.restore(&mut self.sets)?);}
        }}
        for (index,a) in domains.iter().enumerate() {for b in &domains[index+1..] {
            let ab=self.sets.subtype(a,b)?;let ba=self.sets.subtype(b,a)?;
            if ab && ba {return Err(format!("duplicate metric domain {}.{}",formula.literals["namespace"].as_str().unwrap_or(""),formula.literals["name"].as_str().unwrap_or("")).into());}
            if !ab && !ba && !self.sets.disjoint(a,b)? {return Err(format!("incompatible metric domains {}.{}: disjointness or strict nesting is not proved",formula.literals["namespace"].as_str().unwrap_or(""),formula.literals["name"].as_str().unwrap_or("")).into());}
        }}
        Completed::new(Value::Scope(crate::scope::FileScope::default()),StaticType::Scope)
    }
}
