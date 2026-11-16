//! Scope collision checking uses the same Name subscriptions as member reads.
use super::*;
use crate::storage::CellNameKey;
use super::selection::{NameConflict,Selection,SelectionCondition};
impl Evaluator {
    pub(crate) fn scope_context(formula:&CellFormula)->Result<Option<crate::scope::FileScope>> {
        if formula.operation!="scope" {return Ok(None);}
        Ok(Some(serde_json::from_value(formula.literals.clone()).map_err(|e|crate::CoreError::Invalid(e.to_string()))?))
    }
    pub(crate) fn select_changed(
        &mut self,formula:&CellFormula,changed:&std::collections::BTreeSet<CellNameKey>,
        name:impl FnMut(&CellNameKey)->Result<Vec<NameBinding>>,
        fetch:impl FnMut(&CellId)->Result<(CellFormula,Completed)>,
    )->Result<CellFormula> {
        if formula.operation=="scope" {Ok(self.select_scope(formula,Some(changed),name,fetch)?.formula)}
        else {self.select(formula,name,fetch)}
    }
    pub(super) fn select_scope(
        &mut self,formula:&CellFormula,changed:Option<&std::collections::BTreeSet<CellNameKey>>,
        mut name:impl FnMut(&CellNameKey)->Result<Vec<NameBinding>>,
        mut fetch:impl FnMut(&CellId)->Result<(CellFormula,Completed)>,
    )->Result<Selection> {
        use std::collections::BTreeSet;
        let scope:crate::scope::FileScope=serde_json::from_value(formula.literals.clone()).map_err(|e|crate::CoreError::Invalid(e.to_string()))?;
        let mut checked=formula.inputs.iter().filter_map(|input|if let CellInput::Name(key)=input {Some(key.clone())}else{None}).collect::<BTreeSet<_>>();
        let full=changed.is_none() || checked.is_empty() || changed.is_some_and(|keys|keys.iter().any(|key|key.name.starts_with("@include/") && checked.contains(&CellNameKey{namespace:key.namespace.clone(),name:"*".into()})));
        let mut includes=BTreeMap::<String,Vec<crate::scope::Import>>::new();
        let mut all=BTreeMap::<String,Vec<CellNameKey>>::new();
        if full {
            checked.clear();
            let (visible,ranges)=crate::scope::visible_names(&scope,None,|namespace| {
                let mut members=Vec::new();let mut views=Vec::new();
                for NameBinding{name:member,cell,..} in name(&CellNameKey{namespace:namespace.into(),name:"*".into()})? {
                    if member.starts_with("@include/") {
                        checked.insert(CellNameKey{namespace:namespace.into(),name:member});
                        let (formula,_)=fetch(&cell)?;
                        let scope:crate::scope::FileScope=serde_json::from_value(formula.literals).map_err(|e|crate::CoreError::Invalid(e.to_string()))?;
                        views.extend(scope.imports);
                    } else if member!="*" && !member.starts_with('@') {members.push(member);}
                }
                includes.insert(namespace.into(),views.clone());Ok((members,views))
            })?;
            checked.extend(ranges);for (key,visible) in visible {all.entry(visible).or_default().push(key);}
        } else {
            // Include references are exact Name inputs. Ordinary body edits do
            // not enumerate a namespace range to rediscover unchanged views.
            for key in checked.iter().filter(|key|key.name.starts_with("@include/")) {
                for NameBinding{cell,..} in name(key)? {
                    let (formula,_)=fetch(&cell)?;
                    let scope:crate::scope::FileScope=serde_json::from_value(formula.literals).map_err(|e|crate::CoreError::Invalid(e.to_string()))?;
                    includes.entry(key.namespace.clone()).or_default().extend(scope.imports);
                }
            }
        }
        let mut conflicts=match formula.literals["lookup"].get("condition").cloned().map(serde_json::from_value).transpose().map_err(|e|crate::CoreError::Invalid(e.to_string()))? {
            Some(SelectionCondition::RejectedNameConflict{conflicts})=>conflicts,_=>vec![],
        };
        let affected=if full {all.keys().cloned().collect::<BTreeSet<_>>()}else {
            crate::scope::visible_names(&scope,None,|namespace|Ok((changed.into_iter().flatten().filter(|key|key.namespace==namespace && key.name!="*" && !key.name.starts_with('@')).map(|key|key.name.clone()).collect(),includes.get(namespace).cloned().unwrap_or_default())))?.0.into_iter().map(|(_,visible)|visible).collect()
        };
        if full {conflicts.clear();}else{conflicts.retain(|conflict|!affected.contains(&conflict.name));}
        for visible in affected {
            let keys=if full {all.get(&visible).cloned().unwrap_or_default()}else {
                crate::scope::visible_names(&scope,Some(&visible),|namespace|Ok((vec![],includes.get(namespace).cloned().unwrap_or_default())))?.0.into_iter().map(|(key,_)|key).collect()
            };
            let mut bindings=Vec::new();let mut cells=BTreeSet::new();
            for key in keys {for NameBinding{cell,..} in name(&key)? {cells.insert(cell);bindings.push(key.clone());}}
            if cells.len()>1 {bindings.sort();bindings.dedup();conflicts.push(NameConflict{name:visible,bindings});}
        }
        conflicts.sort_by(|a,b|a.name.cmp(&b.name));
        let mut result=formula.clone();result.inputs=checked.into_iter().map(CellInput::Name).collect();
        result.literals.as_object_mut().ok_or("scope has no import facts")?.remove("lookup");
        if !conflicts.is_empty() {result.literals["lookup"]=serde_json::json!({"condition":SelectionCondition::RejectedNameConflict{conflicts}});}
        Ok(Selection{formula:result,names:vec![],response:serde_json::json!({}),declarations:vec![],candidates:vec![]})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{Store,CellName};
    use serde_json::json;
    use std::{cell::Cell,collections::BTreeSet};
    fn key(namespace:&str,name:&str)->CellNameKey {CellNameKey{namespace:namespace.into(),name:name.into()}}
    fn error_cell(db:&Store,cause:&str)->CellId {
        let cell=db.cell_put(&CellFormula{operation:"error".into(),inputs:vec![],literals:json!(cause)}).unwrap();
        db.cell_complete(&cell,&Completed::new(Value::Error(cause.into()),StaticType::Error).unwrap()).unwrap();cell
    }
    fn bind(db:&Store,namespace:&str,name:&str,cell:&CellId) {db.cell_bind(namespace,name,&CellName{source:None,cell:cell.clone(),metadata:json!({})}).unwrap();}
    fn selected(e:&mut Evaluator,db:&Store,formula:&CellFormula,changed:Option<&BTreeSet<CellNameKey>>)->(CellFormula,usize,usize) {
        let ranges=Cell::new(0);let leaves=Cell::new(0);
        let result=e.select_scope(formula,changed,|key| {if key.name=="*" {ranges.set(ranges.get()+1);}else{leaves.set(leaves.get()+1);}db.cell_selector_bindings(key)},|id|Ok((db.cell_formula(id)?.unwrap(),db.cell_result_required(id)?))).unwrap();
        (result.formula,ranges.get(),leaves.get())
    }
    #[test]
    fn unused_collision_and_sparse_repair_keep_valid_scope_identity() {
        let db=Store::memory().unwrap();let a=error_cell(&db,"a");let b=error_cell(&db,"b");let b2=error_cell(&db,"b2");
        bind(&db,"left","value",&a);
        let mut e=Evaluator::new(&BTreeMap::new()).unwrap();
        let formula=CellFormula{operation:"scope".into(),inputs:vec![],literals:json!({"imports":[{"namespace":"left"},{"namespace":"right"}]})};
        let (valid,_,_)=selected(&mut e,&db,&formula,None);let valid_id=db.cell_put(&valid).unwrap();
        let completed=e.evaluate(&valid,|id|Ok((db.cell_formula(id)?.unwrap(),db.cell_result_required(id)?)),crate::semantics::binary_type).unwrap();db.cell_complete(&valid_id,&completed).unwrap();
        assert_eq!(valid.inputs,vec![CellInput::Name(key("left","*")),CellInput::Name(key("right","*"))]);
        // An unused unique export changes neither the recipe nor its cell count.
        bind(&db,"right","other",&b);
        let writes=db.stats()["writes"].clone();let (unchanged,ranges,leaves)=selected(&mut e,&db,&valid,Some(&BTreeSet::from([key("right","other")])));
        assert_eq!(db.cell_put(&unchanged).unwrap(),valid_id);assert_eq!(ranges,0);assert_eq!(leaves,2);assert_eq!(db.stats()["writes"],writes);
        bind(&db,"right","value",&b);
        let (bad,ranges,_)=selected(&mut e,&db,&valid,Some(&BTreeSet::from([key("right","value")])));
        assert_eq!(ranges,0);assert_ne!(bad.id().unwrap(),valid_id);
        assert!(matches!(e.evaluate(&bad,|id|Ok((db.cell_formula(id)?.unwrap(),db.cell_result_required(id)?)),crate::semantics::binary_type).unwrap().value,Value::Error(cause) if cause.contains("ambiguous metric value")));
        db.cell_retarget_candidate(&key("right","value"),"",&b,&b2).unwrap();
        let (same_bad,ranges,_)=selected(&mut e,&db,&bad,Some(&BTreeSet::from([key("right","value")])));assert_eq!(same_bad.id().unwrap(),bad.id().unwrap());assert_eq!(ranges,0);
        db.cell_unbind("right","value").unwrap();let (repaired,ranges,_)=selected(&mut e,&db,&same_bad,Some(&BTreeSet::from([key("right","value")])));assert_eq!(repaired.id().unwrap(),valid_id);assert_eq!(ranges,0);
    }
    #[test]
    fn include_leaf_dependencies_support_sparse_checks_and_view_repair() {
        let db=Store::memory().unwrap();let a=error_cell(&db,"a");let b=error_cell(&db,"b");let b2=error_cell(&db,"b2");bind(&db,"left","value",&a);bind(&db,"right","other",&b);
        let include=CellFormula{operation:"scope".into(),inputs:vec![],literals:json!({"imports":[{"namespace":"right","views":[{"rename":{"other":"value"}}]}]})};
        let include_cell=db.cell_put(&include).unwrap();let mut e=Evaluator::new(&BTreeMap::new()).unwrap();
        db.cell_complete(&include_cell,&e.evaluate(&include,|_|unreachable!(),crate::semantics::binary_type).unwrap()).unwrap();
        let include_key=key("wrapper",&format!("@include/{}",include_cell.0));bind(&db,&include_key.namespace,&include_key.name,&include_cell);
        let formula=CellFormula{operation:"scope".into(),inputs:vec![],literals:json!({"imports":[{"namespace":"left"},{"namespace":"wrapper"}]})};
        let (bad,_,_)=selected(&mut e,&db,&formula,None);assert!(bad.literals["lookup"]["condition"].is_object());assert!(bad.inputs.contains(&CellInput::Name(include_key.clone())));
        db.cell_retarget_candidate(&key("right","other"),"",&b,&b2).unwrap();let (same,ranges,_) =selected(&mut e,&db,&bad,Some(&BTreeSet::from([key("right","other")])));assert_eq!(ranges,0);assert_eq!(same.id().unwrap(),bad.id().unwrap());
        db.cell_unbind(&include_key.namespace,&include_key.name).unwrap();let (repaired,ranges,_) =selected(&mut e,&db,&bad,Some(&BTreeSet::from([include_key])));assert!(ranges>0);assert!(repaired.literals["lookup"].get("condition").is_none());
    }

}
