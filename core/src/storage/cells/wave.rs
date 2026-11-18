//! A saved graph wave over the two users indexes. Name candidates are users,
//! so retarget and candidate reselection never scan the Names table.
use super::*;
use std::collections::BTreeMap;
#[derive(Default)]
pub(crate) struct Wave {
    pub replacements: BTreeMap<CellId, CellId>,
    pub modules: BTreeSet<String>,
}
impl Store {
    fn cell_root_users(&self, id: &CellId) -> Result<Vec<(NameKey, String)>> {
        Ok(self
            .cell_users(id)?
            .into_iter()
            .filter_map(|user| match user {
                User::Name { key, declared_by } => Some((key, declared_by)),
                _ => None,
            })
            .collect())
    }
    fn cell_retarget_roots(&self, old: &CellId, new: &CellId) -> Result<BTreeSet<NameKey>> {
        let mut changed = BTreeSet::new();
        let roots=self.cell_root_users(old)?;
        for (key, module) in &roots {
            if key.namespace.starts_with("@error/") {
                // Diagnostic keys contain the current erroneous CellId. Retarget
                // by ordinary remove+publish, so a public root and its existing
                // diagnostic converge on one canonical Name/refcount.
                let diagnostics=self.cell_candidates(&key.namespace,&key.storage_name())?.into_iter().filter(|value|value.cell==*old && value.metadata["declared_by"]==*module).collect::<Vec<_>>();
                self.cell_remove_candidate(key,module,old)?;
                if matches!(self.cell_result_required(new)?.value,crate::semantic_plan::values::Value::Error(_)) {
                    for value in diagnostics {
                        self.cell_publish_error(new,&value.metadata,value.metadata["scope"].as_str().unwrap_or(""),value.metadata["name"].as_str().unwrap_or(""))?;
                    }
                }
                changed.insert(key.clone());continue;
            }
            if self.cell_retarget_candidate(key, module, old, new)? {
                let target=self.cell_current_metric_key(key,new)?;
                let target=if self.cell_candidates(&target.namespace,&target.storage_name())?.iter().any(|candidate|candidate.cell==*new && candidate.metadata["declared_by"]==*module) {target}else{key.clone()};
                changed.insert(target.clone());
                if !key.namespace.starts_with("@error/") {
                    for candidate in self.cell_candidates(&target.namespace,&target.storage_name())?.into_iter().filter(|candidate|candidate.cell==*new && candidate.metadata["declared_by"]==*module) {
                        self.cell_publish_error(new,&candidate.metadata,&target.namespace,&target.name)?;
                    }
                }
                changed.insert(key.clone());
            }
        }
        changed.extend(self.cell_repair_metric_keys(&changed)?);
        changed.extend(changed.clone().into_iter().filter(|key|key.domain.is_some()).map(|key|NameKey{domain:Some("*".into()),..key}));
        changed.extend(changed.clone().into_iter().filter(|key|key.name!="*").map(|key|NameKey{domain:None,namespace:key.namespace,name:"*".into()}));
        Ok(changed)
    }
    fn cell_name_dependents(&self, seeds:impl IntoIterator<Item=NameKey>)->Result<BTreeSet<NameKey>> {
        let mut pending=seeds.into_iter().collect::<BTreeSet<_>>();let mut names=BTreeSet::new();
        while let Some(key)=pending.pop_first() {if names.insert(key.clone()) {for user in self.name_users(&key)? {if let User::Name{key,..}=user {pending.insert(key);}}}}
        Ok(names)
    }
    fn cell_reselect_aliases(&self, keys:&BTreeSet<NameKey>, select:&mut impl FnMut(&Formula,&BTreeSet<NameKey>)->Result<Formula>, evaluate:&mut impl FnMut(&Formula)->Result<(Formula,CellResult)>)->Result<BTreeSet<NameKey>> {
        let keys=self.cell_name_dependents(keys.iter().cloned())?;
        // The existing selector rejects cyclic Names before topological updates.
        // Every valid alias continues to point directly at its selected Cell.
        let mut pending=BTreeMap::new();
        for key in &keys {for candidate in self.cell_candidates(&key.namespace,&key.storage_name())? {if let Some(source)=&candidate.source {
            let seed=Formula{operation:"lookup-read".into(),inputs:vec![Input::Name(source.clone())],literals:serde_json::json!({"lookup":{"binding":source,"method":"value"}})};
            let formula=select(&seed,&keys)?;pending.insert(key.clone(),(candidate,formula));
        }}}
        let mut changed=BTreeSet::new();
        while !pending.is_empty() {
            let ready=pending.iter().filter(|(_, (candidate,formula))|formula.literals["lookup"]["condition"].is_object() || candidate.source.as_ref().is_none_or(|source|!pending.contains_key(source))).map(|(key,_)|key.clone()).collect::<Vec<_>>();
            if ready.is_empty() {return Err("alias selection failed to reject cyclic Names".into());}
            for key in ready {
                let (candidate,seed)=pending.remove(&key).unwrap();let formula=select(&seed,&keys)?;
                let new=if !formula.literals["lookup"]["condition"].is_object() {formula.inputs.iter().find_map(|input|if let Input::Cell(cell)=input {Some(cell.clone())}else{None})}else{None};
                let new=match new {Some(cell)=>cell,None=>{let (formula,result)=evaluate(&formula)?;let cell=self.cell_put(&formula)?;self.cell_complete(&cell,&result)?;cell}};
                if candidate.cell!=new && self.cell_retarget_candidate(&key,candidate.metadata["declared_by"].as_str().unwrap_or(""),&candidate.cell,&new)? {
                    for (error_key,module) in self.cell_root_users(&candidate.cell)? {
                        if error_key.namespace.starts_with("@error/") {for error in self.cell_candidates(&error_key.namespace,&error_key.storage_name())? {
                            if error.metadata["scope"]==key.namespace && error.metadata["name"]==key.name {self.cell_remove_candidate(&error_key,&module,&candidate.cell)?;}
                        }}
                    }
                    self.cell_publish_error(&new,&candidate.metadata,&key.namespace,&key.name)?;changed.insert(key);
                }
            }
        }
        Ok(changed)
    }
    fn cell_formula_users(&self, id: &CellId) -> Result<BTreeSet<CellId>> {
        let mut users = BTreeSet::new();
        for user in self.cell_users(id)? {
            match user {
                User::Cell(child) => {
                    users.insert(child);
                }
                User::Name { key, .. } => {
                    let mut names=self.cell_name_dependents([key])?;
                    names.extend(names.clone().into_iter().filter(|key|key.name!="*").map(|key|NameKey{domain:None,namespace:key.namespace,name:"*".into()}));
                    for key in names {for user in self.name_users(&key)? {
                        if let User::Cell(child) = user {
                            users.insert(child);
                        }
                    }}
                }
                User::Module(_) => {}
            }
        }
        Ok(users)
    }
    pub(crate) fn cell_substitute(
        &self,
        replacements: BTreeMap<CellId, CellId>,
        changed_names: &BTreeSet<NameKey>,
        mut select: impl FnMut(&Formula,&BTreeSet<NameKey>) -> Result<Formula>,
        mut evaluate: impl FnMut(&Formula) -> Result<(Formula, CellResult)>,
    ) -> Result<Wave> {
        let mut updated_names = changed_names.clone();
        // Namespace range readers subscribe in the same names.users index.
        // No bound wildcard Cell or materialized export catalogue is needed.
        updated_names.extend(changed_names.iter().filter(|key|key.name!="*").map(|key|NameKey{domain:None,namespace:key.namespace.clone(),name:"*".into()}));
        updated_names.extend(self.cell_reselect_aliases(changed_names,&mut select,&mut evaluate)?);
        updated_names.extend(updated_names.clone().into_iter().filter(|key|key.name!="*").map(|key|NameKey{domain:None,namespace:key.namespace,name:"*".into()}));
        let mut frontier = BTreeSet::new();
        // Explicit replacements are already evaluated formulas, never inferred
        // from rebinding one alias. A direct A rebind only seeds names.users[A].
        for (old, new) in &replacements {
            frontier.extend(self.cell_formula_users(old)?);
            if old != new {
                updated_names.extend(self.cell_retarget_roots(old, new)?);
            }
        }
        for key in &updated_names {
            for user in self.name_users(key)? {
                if let User::Cell(id) = user {
                    frontier.insert(id);
                }
            }
        }
        let mut affected = BTreeSet::new();
        while let Some(id) = frontier.pop_first() {
            if replacements.contains_key(&id) || !affected.insert(id.clone()) {
                continue;
            }
            frontier.extend(self.cell_formula_users(&id)?);
        }
        // These are temporary scheduler waits for recipes not materialized
        // yet, not model readiness or another saved dependency graph. Checked
        // Names trigger work but never make unselected candidate bodies waits.
        let mut waiting=BTreeMap::<CellId,BTreeSet<CellId>>::new();
        let mut wake=BTreeMap::<CellId,BTreeSet<CellId>>::new();
        let mut ready=BTreeSet::new();let mut done=BTreeSet::new();
        for id in &affected {
            let formula=self.cell_formula(id)?.ok_or("user without a formula cell")?;
            let lookup=matches!(formula.operation.as_str(),"member"|"lookup-read");
            let receiver=formula.inputs.iter().find_map(|input|if let Input::Cell(cell)=input {Some(cell)}else{None});
            let mut dependencies=BTreeSet::new();
            for input in &formula.inputs {
                let Input::Cell(input)=input else {continue};
                if lookup && Some(input)!=receiver && !self.cell_formula(input)?.is_some_and(|formula|formula.operation=="scope") {continue;}
                if affected.contains(input) {dependencies.insert(input.clone());}
            }
            for dependency in &dependencies {wake.entry(dependency.clone()).or_default().insert(id.clone());}
            if dependencies.is_empty() {ready.insert(id.clone());}
            waiting.insert(id.clone(),dependencies);
        }
        let mut wave=Wave{replacements,modules:BTreeSet::new()};
        for key in changed_names {for user in self.name_users(key)? {if let User::Module(module)=user {wave.modules.insert(module);}}}
        let mut completed=0;
        while let Some(old)=ready.pop_first() {
            if done.contains(&old) {continue;}
            let mut formula=self.cell_formula(&old)?.ok_or("missing affected cell")?;
            let mut substituted=false;
            for input in &mut formula.inputs {if let Input::Cell(cell)=input {if let Some(new)=wave.replacements.get(cell) {if cell!=new {*cell=new.clone();substituted=true;}}}}
            let name_changed=formula.inputs.iter().any(|input|matches!(input,Input::Name(key) if updated_names.contains(key)));
            // An affected lookup may run before its selected candidate is retargeted.
            // Reselect now so the existing input waits order it after that candidate.
            if substituted || name_changed || matches!(formula.operation.as_str(),"member"|"lookup-read") {
                let selected=select(&formula,&updated_names)?;
                let dependencies=selected.inputs.iter().filter_map(|input|if let Input::Cell(cell)=input {Some(cell)}else{None}).filter(|cell|affected.contains(*cell) && !done.contains(*cell)).cloned().collect::<BTreeSet<_>>();
                if !dependencies.is_empty() {
                    for dependency in &dependencies {wake.entry(dependency.clone()).or_default().insert(old.clone());}
                    waiting.insert(old,dependencies);continue;
                }
                let (formula,result)=evaluate(&selected)?;
                let new=self.cell_put(&formula)?;self.cell_complete(&new,&result)?;
                if old!=new {updated_names.extend(self.cell_retarget_roots(&old,&new)?);wave.replacements.insert(old.clone(),new);}
            }
            done.insert(old.clone());completed+=1;
            for child in wake.remove(&old).unwrap_or_default() {
                if let Some(dependencies)=waiting.get_mut(&child) {dependencies.remove(&old);if dependencies.is_empty() {ready.insert(child);}}
            }
        }
        if completed != affected.len() {
            return Err("cycle in immutable cell users".into());
        }
        for key in &updated_names {
            for user in self.name_users(key)? {
                if let User::Module(module) = user { wave.modules.insert(module); }
            }
        }
        for (old, new) in &wave.replacements {
            // Lua observes immutable read results, not the whole lexical
            // inventory: an unchanged selected Cell does not schedule it.
            if old != new {
                for user in self.cell_users(old)? {
                    if let User::Module(module) = user {
                        wave.modules.insert(module);
                    }
                }
            }
        }
        Ok(wave)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn put(db: &Store, operation: &str, inputs: Vec<Input>, value: i64) -> CellId {
        let formula = Formula {
            operation: operation.into(),
            inputs,
            literals: if operation == "literal" {
                json!(value)
            } else {
                Value::Null
            },
        };
        let id = db.cell_put(&formula).unwrap();
        db.cell_complete(&id, &super::test_result(json!(value)))
            .unwrap();
        id
    }
    #[test]
    fn graph_error_roots_retarget_without_duplicate_references_and_repair_collects_them() {
        use crate::semantic_plan::values::{Completed,StaticType,Value as OwnedValue};
        let db=Store::memory().unwrap();
        let first=put(&db,"literal",vec![],1);
        let root=put(&db,"derived",vec![Input::Cell(first.clone())],1);
        db.cell_bind("consumer","total",&Name{source:None,cell:root.clone(),metadata:json!({"declared_by":"consumer","definition":{"path":"consumer.lua","line":4}})}).unwrap();
        let unrelated=db.cell_put(&Formula{operation:"error".into(),inputs:vec![],literals:json!("other cause")}).unwrap();
        db.cell_complete(&unrelated,&Completed::new(OwnedValue::Error("other cause".into()),StaticType::Error).unwrap()).unwrap();
        db.cell_publish_error(&unrelated,&json!({"declared_by":"other","definition":{"path":"other.lua","line":2}}),"","other").unwrap();
        let untouched=db.cell_members("@error/other").unwrap()[0].1.cell.clone();
        let mut input=first;
        let mut previous=root;
        for value in [-1,-2,1,-1,1] {
            let next=put(&db,"literal",vec![],value);
            let wave=db.cell_substitute(BTreeMap::from([(input,next.clone())]),&BTreeSet::new(),|formula,_|Ok(formula.clone()),|formula| {
                let Input::Cell(input)=&formula.inputs[0] else{panic!("cell input")};
                let value=super::test_value(&db.cell_result_required(input)?.value).as_i64().unwrap();
                let result=if value<0 {Completed::new(OwnedValue::Error(format!("cause {value}")),StaticType::Error)?}else{super::test_result(json!(value))};
                Ok((formula.clone(),result))
            }).unwrap();
            let current=wave.replacements[&previous].clone();
            let errors=db.cell_members("@error/consumer").unwrap();
            assert_eq!(errors.len(),usize::from(value<0),"an error-to-error wave must retarget the existing diagnostic");
            assert_eq!(db.cell_refcount(&current).unwrap(),if value<0{2}else{1},"one public candidate plus at most one diagnostic candidate");
            assert_eq!(db.cell_members("@error/other").unwrap()[0].1.cell,untouched);
            db.cell_collect_garbage().unwrap();
            if previous!=current {assert!(db.cell_formula(&previous).unwrap().is_none());}
            assert_eq!(db.cell_formula(&current).unwrap().unwrap().operation,"derived");
            input=next;previous=current;
        }
    }

    #[test]
    fn diamond_substitution_evaluates_each_affected_cell_once_and_returns_barrier_modules() {
        let db = Store::memory().unwrap();
        let a = put(&db, "literal", vec![], 1);
        let left = put(
            &db,
            "left",
            vec![Input::Cell(a.clone()), Input::Cell(a.clone())],
            2,
        );
        let right = put(&db, "right", vec![Input::Cell(a.clone())], 1);
        let diamond = put(
            &db,
            "add",
            vec![Input::Cell(left.clone()), Input::Cell(right.clone())],
            3,
        );
        db.cell_bind(
            "test",
            "root",
            &Name {source:None,
                cell: diamond.clone(),
                metadata: json!({}),
            },
        )
        .unwrap();
        db.cell_add_module_user(&diamond, "barrier-user").unwrap();
        let new_a = put(&db, "literal", vec![], 2);
        let mut calls = BTreeMap::<String, usize>::new();
        let wave = db
            .cell_substitute(
                BTreeMap::from([(a.clone(), new_a)]),
                &BTreeSet::new(),
                |formula,_|Ok(formula.clone()),
                |formula| {
                    *calls.entry(formula.operation.clone()).or_default() += 1;
                    let mut sum = 0;
                    for input in &formula.inputs {
                        if let Input::Cell(id) = input {
                            sum += super::test_value(&db.cell_result_required(id)?.value)
                                .as_i64()
                                .unwrap();
                        }
                    }
                    Ok((formula.clone(), super::test_result(json!(sum))))
                },
            )
            .unwrap();
        assert_eq!(
            calls,
            BTreeMap::from([("left".into(), 1), ("right".into(), 1), ("add".into(), 1)])
        );
        let new_diamond = &wave.replacements[&diamond];
        assert_eq!(
            super::test_value(&db.cell_result_required(new_diamond).unwrap().value),
            json!(6)
        );
        assert_eq!(wave.modules, BTreeSet::from(["barrier-user".into()]));
        // Old results remain immutable until root replacement and collection.
        assert_eq!(
            super::test_value(&db.cell_result_required(&diamond).unwrap().value),
            json!(3)
        );
    }
    #[test]
    fn a_checked_miss_can_reselect_without_a_changed_selected_input() {
        let db = Store::memory().unwrap();
        let key = NameKey {domain:None,
            namespace: "scope".into(),
            name: "x".into(),
        };
        let old = put(&db, "lookup", vec![Input::Name(key.clone())], 0);
        db.cell_bind(
            "output",
            "selected",
            &Name {source:None,
                cell: old.clone(),
                metadata: json!({}),
            },
        )
        .unwrap();
        let candidate = put(&db, "literal", vec![], 9);
        let wave = db
            .cell_substitute(BTreeMap::new(), &BTreeSet::from([key]), |formula,_|Ok(formula.clone()), |formula| {
                let mut formula = formula.clone();
                formula.inputs.push(Input::Cell(candidate.clone()));
                Ok((formula, super::test_result(json!(9))))
            })
            .unwrap();
        assert_eq!(
            super::test_value(
                &db.cell_result_required(&wave.replacements[&old])
                    .unwrap()
                    .value
            ),
            json!(9)
        );
    }
    #[test]
    fn rebinding_a_does_not_substitute_through_an_unchanged_b_alias() {
        let db = Store::memory().unwrap();
        let old = put(&db, "literal", vec![], 1);
        let new = put(&db, "literal", vec![], 2);
        let key_a = NameKey {domain:None,
            namespace: "scope".into(),
            name: "A".into(),
        };
        let key_b = NameKey {domain:None,
            namespace: "scope".into(),
            name: "B".into(),
        };
        for name in ["A", "B"] {
            db.cell_bind(
                "scope",
                name,
                &Name {source:None,
                    cell: old.clone(),
                    metadata: json!({}),
                },
            )
            .unwrap();
        }
        let a_user = put(
            &db,
            "select",
            vec![Input::Name(key_a.clone()), Input::Cell(old.clone())],
            1,
        );
        let b_user = put(
            &db,
            "select",
            vec![Input::Name(key_b), Input::Cell(old.clone())],
            1,
        );
        for (name, cell) in [("a-result", &a_user), ("b-result", &b_user)] {
            db.cell_bind(
                "output",
                name,
                &Name {source:None,
                    cell: cell.clone(),
                    metadata: json!({}),
                },
            )
            .unwrap();
        }
        assert!(db.cell_retarget_candidate(&key_a, "", &old, &new).unwrap());
        let mut calls = 0;
        let wave = db
            .cell_substitute(BTreeMap::new(), &BTreeSet::from([key_a]), |formula,_|Ok(formula.clone()), |formula| {
                calls += 1;
                let mut formula = formula.clone();
                for input in &mut formula.inputs {
                    if let Input::Cell(id) = input {
                        *id = new.clone();
                    }
                }
                Ok((formula, super::test_result(json!(2))))
            })
            .unwrap();
        assert_eq!(calls, 1);
        assert!(wave.replacements.contains_key(&a_user));
        assert!(!wave.replacements.contains_key(&b_user));
        assert_eq!(db.cell_name("scope", "A").unwrap().unwrap().cell, new);
        assert_eq!(db.cell_name("scope", "B").unwrap().unwrap().cell, old);
        assert_eq!(
            super::test_value(&db.cell_result_required(&b_user).unwrap().value),
            json!(1)
        );
    }
}
