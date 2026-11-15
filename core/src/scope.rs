//! One file scope contains executed namespace views. Source positions and Lua
//! locals are never resolution inputs; Names retain the current scope cell.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const FILE_SCOPES: &str = "@project/file-scopes";
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct View {
    #[serde(default)] pub only: Option<BTreeSet<String>>,
    #[serde(default)] pub hide: BTreeSet<String>,
    #[serde(default)] pub rename: BTreeMap<String,String>,
    #[serde(default)] pub prefix: String,
    #[serde(default)] pub suffix: String,
    #[serde(default)] pub map: Option<BTreeMap<String,String>>,
}
impl View {
    fn originals(&self,visible:&str)->BTreeSet<String> {
        let renamed=match &self.map {Some(mapping)=>mapping.iter().filter(|(_,target)|target.as_str()==visible).map(|(name,_)|name.as_str()).collect::<Vec<_>>(),None=>vec![visible]};
        let mut names=BTreeSet::new();
        for name in renamed {if let Some(name)=name.strip_prefix(&self.prefix).and_then(|name|name.strip_suffix(&self.suffix)) {
            if !self.rename.contains_key(name) {names.insert(name.to_owned());}
            names.extend(self.rename.iter().filter(|(_,target)|target.as_str()==name).map(|(original,_)|original.clone()));
        }}
        names.retain(|name|self.name(name).as_deref()==Some(visible));names
    }
    pub(crate) fn name(&self, original:&str)->Option<String> {
        if self.only.as_ref().is_some_and(|only|!only.contains(original)) || self.hide.contains(original) {return None;}
        let name=self.rename.get(original).map(String::as_str).unwrap_or(original);
        let name=format!("{}{}{}",self.prefix,name,self.suffix);
        match &self.map {Some(names)=>names.get(&name).cloned(),None=>Some(name)}
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Import {pub namespace:String, #[serde(default)] pub views:Vec<View>}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct FileScope {pub imports:Vec<Import>}
impl FileScope {
    pub(crate) fn canonicalize(&mut self) {
        self.imports.sort_by_cached_key(|import|crate::storage::canonical_key(import).expect("serializable scope import"));
        self.imports.dedup();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn views_are_explicit_and_scope_order_is_not_priority() {
        let mut scope=FileScope{imports:vec![Import{namespace:"z".into(),views:vec![]},Import{namespace:"a".into(),views:vec![]}]};
        let reverse=FileScope{imports:scope.imports.iter().rev().cloned().collect()};
        scope.canonicalize();let mut reverse=reverse;reverse.canonicalize();assert_eq!(scope,reverse);
        let view=View{only:Some(["paid".into()].into()),rename:[("paid".into(),"active".into())].into(),prefix:"is_".into(),..Default::default()};
        assert_eq!(view.name("paid"),Some("is_active".into()));assert_eq!(view.name("other"),None);
    }
}

/// Traverse explicit namespace views directly from current Name ranges.
/// The visited path is transient; includes never copy candidates into a catalog.
pub(crate) fn visible_names(
    scope:&FileScope,wanted:Option<&str>,
    mut load:impl FnMut(&str)->Result<(Vec<String>,Vec<Import>),crate::CoreError>,
)->Result<(BTreeSet<(crate::storage::CellNameKey,String)>,BTreeSet<crate::storage::CellNameKey>),crate::CoreError> {
    use crate::storage::CellNameKey;
    fn visit(
        import:&Import,outer:&[View],wanted:Option<&str>,active:&mut BTreeSet<String>,
        load:&mut impl FnMut(&str)->Result<(Vec<String>,Vec<Import>),crate::CoreError>,
        names:&mut BTreeSet<(CellNameKey,String)>,checked:&mut BTreeSet<CellNameKey>,
    )->Result<(),crate::CoreError> {
        checked.insert(CellNameKey{namespace:import.namespace.clone(),name:"*".into()});
        if !active.insert(import.namespace.clone()) {return Ok(());}
        let (members,includes)=load(&import.namespace)?;
        let views=import.views.iter().chain(outer).cloned().collect::<Vec<_>>();
        let members=if let Some(wanted)=wanted {
            // Exact inverse view mapping registers missing leaf keys as normal
            // repair subscriptions; namespace range changes use the same index.
            views.iter().rev().fold(BTreeSet::from([wanted.to_owned()]),|names,view|names.iter().flat_map(|name|view.originals(name)).collect())
        }else {members.into_iter().collect()};
        for original in members {
            let visible=views.iter().try_fold(original.clone(),|name,view|view.name(&name));
            if let Some(visible)=visible {names.insert((CellNameKey{namespace:import.namespace.clone(),name:original},visible));}
        }
        for include in includes {visit(&include,&views,wanted,active,load,names,checked)?;}
        active.remove(&import.namespace);Ok(())
    }
    let mut names=BTreeSet::new();let mut checked=BTreeSet::new();
    for import in &scope.imports {visit(import,&[],wanted,&mut BTreeSet::new(),&mut load,&mut names,&mut checked)?;}
    Ok((names,checked))
}
