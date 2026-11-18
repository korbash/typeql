//! Scope collision checking uses the same Name subscriptions as member reads.
use super::*;
use crate::storage::CellNameKey;
use super::selection::Selection;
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
        &mut self,formula:&CellFormula,_changed:Option<&std::collections::BTreeSet<CellNameKey>>,
        mut name:impl FnMut(&CellNameKey)->Result<Vec<NameBinding>>,
        mut fetch:impl FnMut(&CellId)->Result<(CellFormula,Completed)>,
    )->Result<Selection> {
        let scope:crate::scope::FileScope=serde_json::from_value(formula.literals.clone()).map_err(|e|crate::CoreError::Invalid(e.to_string()))?;
        let mut includes=std::collections::BTreeSet::new();
        let (_,mut checked)=crate::scope::visible_names(&scope,None,|namespace| {
            let mut views=Vec::new();
            for NameBinding{name:member,cell,..} in name(&CellNameKey{domain:None,namespace:namespace.into(),name:"*".into()})? {
                if member.starts_with("@include/") {
                    includes.insert(CellNameKey::stored(namespace,&member));
                    if let Some(scope)=Self::scope_context(&fetch(&cell)?.0)? {views.extend(scope.imports);}
                }
            }
            Ok((vec![],views))
        })?;
        checked.extend(includes);
        let mut result=formula.clone();result.inputs=checked.into_iter().map(CellInput::Name).collect();
        result.literals.as_object_mut().ok_or("scope has no import facts")?.remove("lookup");
        Ok(Selection{formula:result,names:vec![],response: crate::dimensions::RankResult::empty(),declarations:vec![],candidates:vec![],result_types:Default::default()})
    }
}
