//! The two reverse indexes derived from immutable formula inputs, and root counts.
use super::*;
use serde_json::json;
use std::collections::BTreeMap;
pub(in crate::storage) const CELL_USERS: MultimapTableDefinition<&[u8; 32], &[u8]> =
    MultimapTableDefinition::new("cells.users");
pub(in crate::storage) const NAME_USERS: MultimapTableDefinition<&[u8], &[u8]> =
    MultimapTableDefinition::new("names.users");
pub(in crate::storage) const REFCOUNT: TableDefinition<&[u8; 32], u64> =
    TableDefinition::new("cells.refcount");

/// Direct observations exist only to detach the previous ModuleUser edges.
/// They are not versions, freshness checks, or another dependency index. Phase
/// lets an entry factory replace its reads independently of the module body.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct ModuleRead {
    pub input: Input,
    pub factory: bool,
}
impl Store {
    /// Ownership comes from the declaration's original namespace binding.
    /// Alias Name owners cannot turn a foreign nominal object into an own one.
    fn cell_nominal_origin(&self,cell:&CellId)->Result<Option<Value>> {
        let Some(formula)=self.cell_formula(cell)? else {return Ok(None)};
        let key=if matches!(formula.operation.as_str(),"source-field"|"identity-field"|"identity-representation"|"formula") {
            Some((&formula.literals["declaration"]["namespace"],&formula.literals["declaration"]["name"]))
        }else if formula.operation=="dimension" {Some((&formula.literals["namespace"],&formula.literals["source"]))}else {None};
        let Some((Some(namespace),Some(name)))=key.map(|(namespace,name)|(namespace.as_str(),name.as_str())) else {return Ok(None)};
        Ok(self.cell_candidates(namespace,name)?.into_iter().find(|candidate|&candidate.cell==cell && matches!(candidate.metadata["kind"].as_str(),Some("metric-declaration"|"dimension-declaration"))).map(|candidate|candidate.metadata))
    }
    /// Follow actual immutable inputs and the existing selector's chosen Names.
    /// Merely sharing a CellId with an unrelated own Name proves no dependency.
    pub(crate) fn cell_barrier_cycle(&self, input:&Input, module:&str,
        mut selected:impl FnMut(&Formula)->Result<Vec<(NameKey,CellId)>>)->Result<Option<Value>> {
        let mut pending=vec![input.clone()];let mut seen=BTreeSet::new();
        while let Some(input)=pending.pop() {
            if !seen.insert(input.clone()) {continue;}
            let Input::Cell(cell)=input else {continue};
            let formula=self.cell_formula(&cell)?.ok_or("missing barrier input formula")?;
            // Nominality is a property of the original declaration, never of
            // an alias Name or an incidental CSE user of the same value.
            if let Some(metadata)=self.cell_nominal_origin(&cell)? {
                if metadata["declared_by"]==module {return Ok(Some(metadata));}
            }
            if matches!(formula.operation.as_str(),"member"|"lookup-read") {
                if let Some(receiver)=formula.inputs.iter().find(|input|matches!(input,Input::Cell(_))) {pending.push(receiver.clone());}
                pending.extend(selected(&formula)?.into_iter().map(|(_,cell)|Input::Cell(cell)));
                // Checked, missing and unselected Names repair this selection;
                // they are not dependencies of its selected value.
            } else {pending.extend(formula.inputs);}
        }
        Ok(None)
    }
    /// Compare only actual immutable computation/selection. Scope and checked
    /// Names remain persisted repair inputs; ignoring them here grants no new
    /// identity and never removes namespace-include composition constraints.
    pub(crate) fn cell_equivalent_observation(&self,old:&CellId,new:&CellId)->Result<bool> {
        fn same(store:&Store,a:&CellId,b:&CellId,seen:&mut BTreeSet<(CellId,CellId)>)->Result<bool> {
            if a==b || !seen.insert((a.clone(),b.clone())) {return Ok(true)}
            if store.cell_result_required(a)?.type_hash!=store.cell_result_required(b)?.type_hash {return Ok(false)}
            let a=store.cell_formula(a)?.ok_or("missing consumed formula")?;
            let b=store.cell_formula(b)?.ok_or("missing replacement formula")?;
            if a.operation!=b.operation || a.literals!=b.literals {return Ok(false)}
            let cells=|formula:&Formula|->Result<Vec<CellId>> {
                let lookup=matches!(formula.operation.as_str(),"member"|"lookup-read");
                let mut cells=Vec::new();
                for input in &formula.inputs {if let Input::Cell(cell)=input {
                    if lookup && matches!(store.cell_result_required(cell)?.value,crate::semantic_plan::values::Value::Scope(_)) {continue;}
                    cells.push(cell.clone());
                }}Ok(cells)
            };
            let a=cells(&a)?;let b=cells(&b)?;if a.len()!=b.len() {return Ok(false)}
            for (a,b) in a.iter().zip(&b) {if !same(store,a,b,seen)? {return Ok(false)}}
            Ok(true)
        }
        same(self,old,new,&mut BTreeSet::new())
    }
    pub(crate) fn cell_consumed_scope_owners(&self,cell:&CellId,changed:&BTreeSet<NameKey>)->Result<BTreeMap<String,Value>> {
        let mut owners=BTreeMap::new();let mut seen=BTreeSet::new();let mut pending=vec![cell.clone()];
        while let Some(cell)=pending.pop() {if !seen.insert(cell.clone()) {continue;}
            for input in self.cell_formula(&cell)?.ok_or("missing consumed input")?.inputs {match input {
                Input::Cell(cell)=>pending.push(cell),
                Input::Name(key) if key.namespace==crate::scope::FILE_SCOPES && changed.contains(&key)=> {
                    for candidate in self.cell_candidates(&key.namespace,&key.storage_name())? {if let Some(owner)=candidate.metadata["declared_by"].as_str().filter(|owner|!owner.is_empty()) {owners.insert(owner.into(),candidate.metadata);}}
                },_=>{},
            }}
        }Ok(owners)
    }
    /// Diagnose the complete cyclic component before deleting any output.
    /// Tarjan's marks/active stack live only for this check: no SCC is sealed,
    /// persisted, hashed, replayed, or used as another dependency graph.
    pub(crate) fn cell_module_cycle(&self,module:&str,
        mut selected:impl FnMut(&Formula)->Result<Vec<(NameKey,CellId)>>)->Result<Option<Vec<(String,Value)>>> {
        use std::collections::{HashMap,HashSet};
        #[derive(Clone,PartialEq,Eq,Hash)]
        enum Node {Cell(String),Name{namespace:String,name:String,cell:String},Module(String)}
        #[derive(Default)]
        struct Search {next:usize,marks:HashMap<Node,(usize,usize)>,active:HashSet<Node>,stack:Vec<Node>,component:Option<Vec<Node>>}
        fn outputs(store:&Store,module:&str)->Result<Vec<(Node,Value)>> {
            let mut outputs=Vec::new();
            for key in store.cell_module_exports(module)? {
                if key.namespace.starts_with('@') || key.name=="*" || key.name.starts_with("@include/") {continue;}
                let candidates=store.cell_candidates(&key.namespace,&key.storage_name())?;
                for candidate in candidates.iter().filter(|candidate|candidate.metadata["declared_by"]==module) {
                    if store.cell_nominal_origin(&candidate.cell)?.is_some_and(|metadata|metadata["declared_by"]==module) {
                        outputs.push((Node::Cell(candidate.cell.0.clone()),candidate.metadata.clone()));
                    }
                    // Equivalent aliases from another owner already supply this
                    // exact Name value; alias publication is not a new producer.
                    if candidates.iter().any(|other|other.metadata["declared_by"]!=module && other.cell==candidate.cell) {continue;}
                    outputs.push((Node::Name{namespace:key.namespace.clone(),name:key.name.clone(),cell:candidate.cell.0.clone()},candidate.metadata.clone()));
                }
            }
            Ok(outputs)
        }
        fn neighbors<F:FnMut(&Formula)->Result<Vec<(NameKey,CellId)>>>(store:&Store,node:&Node,selected:&mut F)->Result<Vec<Node>> {
            // Read neighbors on demand from the existing users/exports. There
            // is no retained adjacency copy or ModuleRead dependency index.
            let mut out=Vec::new();
            match node {
                Node::Module(module)=>out.extend(outputs(store,module)?.into_iter().map(|(node,_)|node)),
                Node::Cell(cell)=>for user in store.cell_users(&CellId(cell.clone()))? {
                    match user {
                        User::Cell(child)=>out.push(Node::Cell(child.0)),
                        User::Name{key,..}=>if store.cell_candidates(&key.namespace,&key.storage_name())?.iter().any(|candidate|candidate.cell.0==*cell) {
                            out.push(Node::Name{namespace:key.namespace,name:key.name,cell:cell.clone()});
                        },
                        User::Module(module)=>out.push(Node::Module(module)),
                    }
                },
                Node::Name{namespace,name,cell}=>for user in store.name_users(&NameKey{domain:None,namespace:namespace.clone(),name:name.clone()})? {
                    let User::Cell(child)=user else{continue};
                    let formula=store.cell_formula(&child)?.ok_or("missing reverse user formula")?;
                    if !matches!(formula.operation.as_str(),"member"|"lookup-read") {continue;}
                    let chosen=selected(&formula)?.iter().any(|(key,value)|key.namespace==*namespace && key.name==*name && value.0==*cell);
                    if chosen {out.push(Node::Cell(child.0));}
                    // Checked/unselected Names alone are repair subscriptions,
                    // never a semantic edge. Direct Name ModuleUsers have a
                    // separate actual Cell read and are not followed here.
                },
            }
            Ok(out)
        }
        fn visit<F:FnMut(&Formula)->Result<Vec<(NameKey,CellId)>>>(store:&Store,node:Node,target:&str,selected:&mut F,search:&mut Search)->Result<()> {
            let index=search.next;search.next+=1;search.marks.insert(node.clone(),(index,index));
            search.stack.push(node.clone());search.active.insert(node.clone());
            for next in neighbors(store,&node,selected)? {
                if !search.marks.contains_key(&next) {
                    visit(store,next.clone(),target,selected,search)?;
                    let low=search.marks[&node].1.min(search.marks[&next].1);search.marks.get_mut(&node).unwrap().1=low;
                }else if search.active.contains(&next) {
                    let low=search.marks[&node].1.min(search.marks[&next].0);search.marks.get_mut(&node).unwrap().1=low;
                }
            }
            if search.marks[&node].1==index {
                let mut component=Vec::new();
                loop {let member=search.stack.pop().ok_or("missing active cycle node")?;search.active.remove(&member);let end=member==node;component.push(member);if end {break}}
                if component.len()>1 && component.iter().any(|node|matches!(node,Node::Module(module)if module==target)) {search.component=Some(component);}
            }
            Ok(())
        }
        let mut search=Search::default();visit(self,Node::Module(module.into()),module,&mut selected,&mut search)?;
        let Some(component)=search.component else{return Ok(None)};
        let mut modules=BTreeMap::new();
        for node in &component {if let Node::Module(module)=node {
            let metadata=outputs(self,module)?.into_iter().find(|(node,_)|component.contains(node)).map(|v|v.1).unwrap_or_else(||json!({}));
            modules.insert(module.clone(),metadata);
        }}
        Ok(Some(modules.into_iter().collect()))
    }
    pub(crate) fn cell_observe_module_read(&self, input: Input) -> Result<()> {
        self.call_observed_barrier();
        let Some((module, factory)) = self.saved_model_context() else {return Ok(())};
        // Every model ModuleUser has the direct fact needed for later detach.
        if let Input::Cell(id) = &input { self.cell_result_required(id)?; }
        let existing=self.module_barrier_reads(&module)?;
        if !existing.iter().any(|read| read.input == input) { self.cell_add_user(&input, &User::Module(module.clone()))?; }
        if let Some(draft)=self.name_draft.borrow_mut().as_mut() {
            draft.barrier_reads.entry(module).or_insert_with(|| existing.into_iter().collect()).insert(ModuleRead { input, factory });
        }
        Ok(())
    }
    pub(super) fn cell_replace_module_reads(&self, module: &str, factory: bool) -> Result<()> {
        let previous=self.module_barrier_reads(module)?;
        let mut current=self.name_draft.borrow_mut();
        let Some(draft)=current.as_mut() else { return Ok(()) };
        let reads=draft.barrier_reads.entry(module.into()).or_insert_with(||previous.into_iter().collect());
        let old=reads.clone();
        reads.retain(|read|read.factory!=factory);
        for read in old {
            if !reads.iter().any(|r|r.input==read.input) {
                self.cell_remove_user(&read.input, &User::Module(module.into()))?;
            }
        }
        Ok(())
    }
    pub(crate) fn cell_detach_module_reads(&self,module:&str)->Result<Vec<ModuleRead>> {
        let inputs=self.module_barrier_reads(module)?.into_iter().map(|read|read.input).collect();
        self.cell_forget_module_reads(module,&inputs)
    }
    pub(crate) fn cell_forget_module_reads(&self,module:&str,inputs:&BTreeSet<Input>)->Result<Vec<ModuleRead>> {
        // These direct facts are used only to detach invalid subscriptions.
        // Reads of other external inputs remain available for error recovery.
        let previous=self.module_barrier_reads(module)?;
        let (removed,reads):(Vec<_>,Vec<_>)=previous.into_iter().partition(|read|inputs.contains(&read.input));
        for input in removed.iter().map(|read| &read.input).collect::<BTreeSet<_>>() {self.cell_remove_user(input,&User::Module(module.into()))?;}
        if let Some(draft)=self.name_draft.borrow_mut().as_mut() {draft.barrier_reads.insert(module.into(),reads.into_iter().collect());}
        Ok(removed)
    }
    /// Move the existing direct observation facts along an ordinary Cell wave.
    /// This is the same ModuleUser, not a second read/provenance graph or Lua run.
    pub(crate) fn cell_retarget_module_reads(&self,replacements:&BTreeMap<CellId,CellId>)->Result<BTreeSet<String>> {
        let mut modules=BTreeMap::<String,BTreeSet<Input>>::new();
        for old in replacements.keys() {for user in self.cell_users(old)? {if let User::Module(module)=user {modules.entry(module).or_default().insert(Input::Cell(old.clone()));}}}
        let mut changed=BTreeSet::new();
        for (module,inputs) in modules {
            let reads=self.cell_forget_module_reads(&module,&inputs)?;
            if reads.is_empty() {return Err(crate::CoreError::Internal(format!("ModuleUser {module} has no direct observation fact")));}
            self.cell_restore_module_reads(&module,reads,replacements)?;changed.insert(module);
        }
        Ok(changed)
    }
    pub(crate) fn cell_restore_module_reads(&self,module:&str,reads:Vec<ModuleRead>,replacements:&BTreeMap<CellId,CellId>)->Result<()> {
        let mut current=self.module_barrier_reads(module)?.into_iter().collect::<BTreeSet<_>>();
        for mut read in reads {
            if let Input::Cell(cell)=&mut read.input {if let Some(new)=replacements.get(cell) {*cell=new.clone();}}
            if !current.iter().any(|previous| previous.input == read.input) { self.cell_add_user(&read.input,&User::Module(module.into()))?; }
            current.insert(read);
        }
        if let Some(draft)=self.name_draft.borrow_mut().as_mut() {draft.barrier_reads.insert(module.into(),current);}
        Ok(())
    }

    pub(crate) fn cell_refcount(&self, id: &CellId) -> Result<u64> {
        read!(self, tx, {
            Ok(tx
                .open_table(REFCOUNT)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get(&id.bytes()?)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map_or(0, |r| r.value()))
        })
    }
    pub(super) fn cell_change_refcount(&self, id: &CellId, adding: bool) -> Result<()> {
        let old = self.cell_refcount(id)?;
        let count = if adding {
            old.checked_add(1).ok_or("cell refcount overflow")?
        } else {
            old.checked_sub(1).ok_or("cell refcount underflow")?
        };
        self.write(|tx| {
            tx.open_table(REFCOUNT)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert(&id.bytes()?, count)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            self.row_writes.set(self.row_writes.get() + 1);
            self.changed.set(true);
            Ok(())
        })?;
        if count == 0 {
            self.cell_garbage.borrow_mut().insert(id.clone());
        }
        Ok(())
    }
    pub(crate) fn cell_users(&self, id: &CellId) -> Result<Vec<User>> {
        read!(self, tx, {
            tx.open_multimap_table(CELL_USERS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get(&id.bytes()?)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|r| {
                    codec::read_user(
                        r.map_err(|e| crate::CoreError::Storage(e.to_string()))?
                            .value(),
                    )
                })
                .collect()
        })
    }
    pub(crate) fn name_users(&self, key: &NameKey) -> Result<Vec<User>> {
        read!(self, tx, {
            tx.open_multimap_table(NAME_USERS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get(key.storage_key().as_slice())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|r| {
                    codec::read_user(
                        r.map_err(|e| crate::CoreError::Storage(e.to_string()))?
                            .value(),
                    )
                })
                .collect()
        })
    }
    #[cfg(test)]
    pub(crate) fn cell_add_module_user(&self, id: &CellId, module: &str) -> Result<()> {
        if self.cell_formula(id)?.is_none() {
            return Err("module barrier read without a cell".into());
        }
        if self.cell_users(id)?.contains(&User::Module(module.into())) { return Ok(()) }
        self.cell_add_user(&Input::Cell(id.clone()), &User::Module(module.into()))
    }
    #[cfg(test)]
    pub(crate) fn cell_remove_module_user(&self, id: &CellId, module: &str) -> Result<()> {
        if !self.cell_users(id)?.contains(&User::Module(module.into())) { return Ok(()) }
        self.cell_remove_user(&Input::Cell(id.clone()), &User::Module(module.into()))
    }
    /// Only an owner transition creates or removes a unique live edge.
    pub(super) fn cell_add_user(&self, input: &Input, user: &User) -> Result<()> {
        self.cell_transition_user(input, user, true)
    }
    pub(super) fn cell_remove_user(&self, input: &Input, user: &User) -> Result<()> {
        self.cell_transition_user(input, user, false)
    }
    fn cell_transition_user(&self, input: &Input, user: &User, adding: bool) -> Result<()> {
        let data = codec::user(user)?;
        self.write(|tx| {
            match input {
                Input::Cell(id) => tx.open_multimap_table(CELL_USERS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .transition(&id.bytes()?, data.as_slice(), adding),
                Input::Name(key) => tx.open_multimap_table(NAME_USERS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .transition(key.storage_key().as_slice(), data.as_slice(), adding),
            }.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            self.row_writes.set(self.row_writes.get() + 1);
            self.row_write_bytes.set(self.row_write_bytes.get() + data.len() as u64);
            self.changed.set(true);
            Ok(())
        })?;
        if let Input::Cell(id) = input { self.cell_change_refcount(id, adding)?; }
        Ok(())
    }
    pub(super) fn cell_register_inputs(&self, id: &CellId, formula: &Formula) -> Result<()> {
        // Slots are ordered and may repeat; a live user contributes one reference.
        for input in formula.inputs.iter().collect::<BTreeSet<_>>() {
            self.cell_add_user(input, &User::Cell(id.clone()))?;
        }
        Ok(())
    }
    /// Run only after a complete root publication: A can move to B during that
    /// publication without temporarily collecting the shared cell.
    pub(crate) fn cell_collect_garbage(&self) -> Result<()> {
        loop {
            let next = self.cell_garbage.borrow_mut().pop_first();
            let Some(id) = next else { break };
            if self.cell_refcount(&id)? != 0 {
                continue;
            }
            let Some(formula) = self.cell_formula(&id)? else {
                continue;
            };
            if !self.cell_users(&id)?.is_empty() {
                return Err("cell with users has zero refcount".into());
            }
            for input in formula.inputs.iter().collect::<BTreeSet<_>>() {
                self.cell_remove_user(input, &User::Cell(id.clone()))?;
            }
            self.write(|tx| {
                tx.open_table(CELLS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .remove(&id.bytes()?)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                tx.open_table(RESULTS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .remove(&id.bytes()?)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                tx.open_table(REFCOUNT)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .remove(&id.bytes()?)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                self.row_writes.set(self.row_writes.get() + 3);
                self.changed.set(true);
                Ok(())
            })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn owner_only_commands_have_no_orphan_module_user_and_local_model_frames_do() {
        let db=Store::memory().unwrap();module(&db,"script",vec![]);module(&db,"model",vec![]);
        let id=cell(&db,1,vec![]);
        db.saved_name_scope("script",false,false).unwrap();
        db.cell_observe_module_read(Input::Cell(id.clone())).unwrap();
        assert!(db.cell_users(&id).unwrap().is_empty());assert_eq!(db.cell_refcount(&id).unwrap(),0);
        assert!(db.module_barrier_reads("script").unwrap().is_empty());
        db.saved_names_begin("model").unwrap();db.saved_name_scope("model",false,false).unwrap();
        for _ in 0..2 {db.cell_observe_module_read(Input::Cell(id.clone())).unwrap();}
        assert_eq!(db.cell_refcount(&id).unwrap(),1);assert_eq!(db.module_barrier_reads("model").unwrap().len(),1);
        db.cell_replace_module_reads("model",false).unwrap();
        assert!(db.cell_users(&id).unwrap().is_empty());assert_eq!(db.cell_refcount(&id).unwrap(),0);
    }

    use super::*;
    use serde_json::json;
    fn cell(db: &Store, value: i64, inputs: Vec<Input>) -> CellId {
        let id = db
            .cell_put(&Formula {
                operation: "test".into(),
                inputs,
                literals: json!(value),
            })
            .unwrap();
        db.cell_complete(&id, &super::test_result(json!(value)))
            .unwrap();
        id
    }
    fn bind(db: &Store, name: &str, id: &CellId) {
        if let Some(previous) = db.cell_name("test", name).unwrap() {
            db.cell_retarget_candidate(
                &NameKey {domain:None,
                    namespace: "test".into(),
                    name: name.into(),
                },
                "",
                &previous.cell,
                id,
            )
            .unwrap();
            return;
        }
        db.cell_bind(
            "test",
            name,
            &Name {source:None,
                cell: id.clone(),
                metadata: json!({}),
            },
        )
        .unwrap();
    }
    fn module(db: &Store, name: &str, exports: Vec<NameKey>) {
        let id = db
            .selected_id(Role::Definition, &format!("module:{name}"))
            .unwrap();
        db.save(
            Role::Definition,
            &id,
            &crate::storage::facade::Definition::Module {
                display_dimension: None,
                display_view: None,
                name: name.into(),
                path: format!("/{name}.lua"),
                code: "test".into(),
                exports,
                barrier_reads: vec![],
                requires: vec![],
                value: None,
                conservative: vec![],
            },
        )
        .unwrap();
    }
    #[test]
    fn one_name_keeps_one_owner_and_reference_on_idempotent_assignment() {
        let db=Store::memory().unwrap();let value=cell(&db,1,vec![]);
        for module in ["one","one","two"] {db.cell_bind("shared","value",&Name{source:None,cell:value.clone(),metadata:json!({"declared_by":module,"declaration_phase":"module"})}).unwrap();}
        assert_eq!(db.cell_refcount(&value).unwrap(),1);
        assert_eq!(db.cell_members("shared").unwrap().len(),1);
        assert_eq!(db.cell_name("shared","value").unwrap().unwrap().metadata["declared_by"],"one");
        module(&db,"one",vec![NameKey{domain:None,namespace:"shared".into(),name:"value".into()}]);
        db.saved_names_begin("entry").unwrap();db.saved_name_scope("one",false,true).unwrap();db.cell_names_finish().unwrap();db.saved_names_end();
        assert!(db.cell_name("shared","value").unwrap().is_none());
        db.cell_collect_garbage().unwrap();assert!(db.cell_formula(&value).unwrap().is_none());
    }
    #[test]
    fn rejected_replacement_preserves_users_and_retarget_releases_old_cell() {
        let db=Store::memory().unwrap();let a=cell(&db,1,vec![]);let b=cell(&db,2,vec![]);
        let key=NameKey{domain:None,namespace:"shared".into(),name:"value".into()};
        db.cell_bind(&key.namespace,&key.storage_name(),&Name{source:None,cell:a.clone(),metadata:json!({"declared_by":"one"})}).unwrap();
        let error=db.cell_bind(&key.namespace,&key.storage_name(),&Name{source:None,cell:b.clone(),metadata:json!({"declared_by":"two"})}).unwrap_err();
        assert!(error.to_string().contains("duplicate export shared.value"));
        assert_eq!(db.cell_name("shared","value").unwrap().unwrap().cell,a);
        assert_eq!(db.cell_refcount(&a).unwrap(),1);assert_eq!(db.cell_refcount(&b).unwrap(),0);
        assert!(db.cell_retarget_candidate(&key,"one",&a,&b).unwrap());
        assert_eq!(db.cell_name("shared","value").unwrap().unwrap().cell,b);
        assert_eq!(db.cell_refcount(&b).unwrap(),1);assert_eq!(db.cell_refcount(&a).unwrap(),0);
        db.cell_collect_garbage().unwrap();assert!(db.cell_formula(&a).unwrap().is_none());assert!(db.cell_formula(&b).unwrap().is_some());
    }
    #[test]
    fn candidate_retarget_and_cascade_rollback_restore_names_and_user_edges() {
        let db = Store::memory().unwrap();
        let a = cell(&db, 1, vec![]);
        let b = cell(&db, 2, vec![]);
        let key = NameKey {domain:None,
            namespace: "shared".into(),
            name: "value".into(),
        };
        for name in ["value", "alias"] {
            db.cell_bind(
                "shared",
                name,
                &Name {source:None,
                    cell: a.clone(),
                    metadata: json!({"declared_by":"one"}),
                },
            )
            .unwrap();
        }
        db.commit().unwrap();
        db.begin().unwrap();
        db.cell_retarget_candidate(&key, "one", &a, &b).unwrap();
        db.cell_unbind("shared", "alias").unwrap();
        db.cell_collect_garbage().unwrap();
        assert!(db.cell_formula(&a).unwrap().is_none());
        db.abort().unwrap();
        db.begin().unwrap();
        assert_eq!(db.cell_name("shared", "value").unwrap().unwrap().cell, a);
        assert_eq!(db.cell_name("shared", "alias").unwrap().unwrap().cell, a);
        assert_eq!(db.cell_refcount(&a).unwrap(), 2);
        assert_eq!(db.cell_users(&a).unwrap().len(), 2);
        assert!(db.cell_result(&a).unwrap().is_some());
    }
    #[test]
    fn indexes_include_misses_and_count_users_not_repeated_input_slots() {
        let db = Store::memory().unwrap();
        let base = cell(&db, 1, vec![]);
        let miss = NameKey {domain:None,
            namespace: "empty".into(),
            name: "absent".into(),
        };
        let child = cell(
            &db,
            2,
            vec![
                Input::Cell(base.clone()),
                Input::Name(miss.clone()),
                Input::Cell(base.clone()),
                Input::Name(miss.clone()),
            ],
        );
        assert_eq!(db.cell_refcount(&base).unwrap(), 1);
        assert_eq!(
            db.cell_users(&base).unwrap(),
            vec![User::Cell(child.clone())]
        );
        assert_eq!(
            db.name_users(&miss).unwrap(),
            vec![User::Cell(child.clone())]
        );
        // Reusing an identical formula never duplicates its users.
        assert_eq!(
            cell(&db, 2, db.cell_formula(&child).unwrap().unwrap().inputs),
            child
        );
        assert_eq!(db.cell_refcount(&base).unwrap(), 1);
    }
    #[test]
    fn rebinding_one_alias_keeps_the_other_then_collects_the_whole_unrooted_chain() {
        let db = Store::memory().unwrap();
        let base = cell(&db, 1, vec![]);
        let key = NameKey {domain:None,
            namespace: "test".into(),
            name: "candidate".into(),
        };
        let child = cell(
            &db,
            2,
            vec![Input::Cell(base.clone()), Input::Name(key.clone())],
        );
        bind(&db, "A", &child);
        bind(&db, "B", &child);
        let replacement = cell(&db, 3, vec![]);
        bind(&db, "A", &replacement);
        db.cell_collect_garbage().unwrap();
        assert_eq!(db.cell_name("test", "B").unwrap().unwrap().cell, child);
        assert!(db.cell_result(&base).unwrap().is_some());
        assert_eq!(db.cell_refcount(&child).unwrap(), 1);
        db.cell_unbind("test", "B").unwrap();
        db.cell_collect_garbage().unwrap();
        for id in [&base, &child] {
            assert!(db.cell_formula(id).unwrap().is_none());
            assert!(db.cell_result(id).unwrap().is_none());
            assert_eq!(db.cell_refcount(id).unwrap(), 0);
        }
        assert!(db.name_users(&key).unwrap().is_empty());
        assert!(db.cell_result(&replacement).unwrap().is_some());
    }
    #[test]
    fn actual_module_reads_replace_by_phase_and_rollback_with_the_outer_transaction() {
        let db=Store::memory().unwrap();
        module(&db,"reader",vec![]);
        let value=cell(&db,1,vec![]);
        let name=NameKey{domain:None,namespace:"provider".into(),name:"missing".into()};
        db.saved_names_begin("reader").unwrap();
        db.saved_name_scope("reader",false,true).unwrap();
        db.cell_observe_module_read(Input::Cell(value.clone())).unwrap();
        db.cell_observe_module_read(Input::Name(name.clone())).unwrap();
        db.saved_name_scope("reader",true,true).unwrap();
        db.cell_observe_module_read(Input::Cell(value.clone())).unwrap();
        db.cell_names_finish().unwrap();db.saved_names_end();db.commit().unwrap();db.begin().unwrap();
        assert_eq!(db.cell_refcount(&value).unwrap(),1,"two phases are one ModuleUser");
        assert_eq!(db.module_barrier_reads("reader").unwrap().len(),3);
        db.saved_names_begin("reader").unwrap();
        db.saved_name_scope("reader",false,true).unwrap();
        assert_eq!(db.cell_refcount(&value).unwrap(),1,"pending factory retains its read");
        assert!(db.name_users(&name).unwrap().is_empty());
        db.cell_names_finish().unwrap();db.saved_names_end();db.cell_collect_garbage().unwrap();
        assert!(db.cell_result(&value).unwrap().is_none(),"an unexecuted former factory is retired at publication");
        db.abort().unwrap();db.begin().unwrap();
        assert_eq!(db.cell_refcount(&value).unwrap(),1);
        assert_eq!(db.name_users(&name).unwrap(),vec![User::Module("reader".into())]);
        assert_eq!(db.module_barrier_reads("reader").unwrap().len(),3);
    }
    #[test]
    fn owner_transitions_deduplicate_phase_reads_retargets_and_rollback() {
        let db=Store::memory().unwrap();module(&db,"reader",vec![]);
        let first=cell(&db,1,vec![]);let next=cell(&db,2,vec![]);
        for (name,id) in [("first",&first),("next",&next)] {bind(&db,name,id);}
        db.saved_names_begin("reader").unwrap();
        for factory in [false,true] {
            db.saved_name_scope("reader",factory,true).unwrap();
            for id in [&first,&first,&next,&next] {db.cell_observe_module_read(Input::Cell(id.clone())).unwrap();}
        }
        db.cell_names_finish().unwrap();db.saved_names_end();db.commit().unwrap();db.begin().unwrap();
        for id in [&first,&next] {assert_eq!(db.cell_refcount(id).unwrap(),db.cell_users(id).unwrap().len() as u64);assert_eq!(db.cell_refcount(id).unwrap(),2);}
        db.saved_names_begin("reader").unwrap();
        // Retain one phase while retiring another, then coalesce both inputs
        // onto an already observed replacement. One ModuleUser remains.
        db.saved_name_scope("reader",false,true).unwrap();
        db.cell_observe_module_read(Input::Cell(next.clone())).unwrap();
        db.cell_retarget_module_reads(&BTreeMap::from([(first.clone(),next.clone())])).unwrap();
        db.cell_names_finish().unwrap();db.saved_names_end();db.commit().unwrap();db.begin().unwrap();
        assert_eq!(db.cell_refcount(&first).unwrap(),1);
        assert_eq!(db.cell_refcount(&next).unwrap(),2);
        for id in [&first,&next] {assert_eq!(db.cell_refcount(id).unwrap(),db.cell_users(id).unwrap().len() as u64);}
        db.saved_names_begin("reader").unwrap();
        let inputs=BTreeSet::from([Input::Cell(first.clone()),Input::Cell(next.clone())]);
        db.cell_forget_module_reads("reader",&inputs).unwrap();
        db.cell_forget_module_reads("reader",&inputs).unwrap();
        assert_eq!(db.cell_refcount(&next).unwrap(),1);
        db.abort().unwrap();db.begin().unwrap();
        assert_eq!(db.cell_refcount(&next).unwrap(),2);
        assert_eq!(db.cell_users(&next).unwrap().iter().filter(|user|matches!(user,User::Module(_))).count(),1);
    }
    #[test]
    fn a_module_barrier_keeps_its_input_until_that_execution_is_replaced() {
        let db = Store::memory().unwrap();
        let id = cell(&db, 1, vec![]);
        db.cell_add_module_user(&id, "module").unwrap();
        db.cell_add_module_user(&id, "module").unwrap();
        assert_eq!(db.cell_refcount(&id).unwrap(), 1);
        db.cell_collect_garbage().unwrap();
        assert_eq!(
            db.cell_users(&id).unwrap(),
            vec![User::Module("module".into())]
        );
        db.cell_remove_module_user(&id, "module").unwrap();
        db.cell_remove_module_user(&id, "module").unwrap();
        db.cell_collect_garbage().unwrap();
        assert!(db.cell_formula(&id).unwrap().is_none());
    }
    #[test]
    fn aborted_rebinding_and_collection_restore_names_results_and_indexes() {
        let db = Store::memory().unwrap();
        let base = cell(&db, 1, vec![]);
        let child = cell(&db, 2, vec![Input::Cell(base.clone())]);
        bind(&db, "root", &child);
        db.commit().unwrap();
        db.begin().unwrap();
        db.cell_unbind("test", "root").unwrap();
        db.cell_collect_garbage().unwrap();
        assert!(db.cell_formula(&base).unwrap().is_none());
        db.abort().unwrap();
        db.begin().unwrap();
        assert_eq!(db.cell_name("test", "root").unwrap().unwrap().cell, child);
        assert!(db.cell_result(&base).unwrap().is_some());
        assert_eq!(
            db.cell_users(&base).unwrap(),
            vec![User::Cell(child.clone())]
        );
        assert_eq!(db.cell_refcount(&child).unwrap(), 1);
    }
}

#[cfg(test)]
mod alias_candidate_tests {
    use super::*;
    #[test]
    fn direct_alias_source_edges_replace_atomically_without_an_extra_cell_reference() {
        let db=Store::memory().unwrap();
        let cell=db.cell_put(&Formula{operation:"literal".into(),inputs:vec![],literals:json!(1)}).unwrap();db.cell_complete(&cell,&super::super::test_result(json!(1))).unwrap();
        let a=NameKey{domain:None,namespace:"source".into(),name:"a".into()};let b=NameKey{domain:None,namespace:"source".into(),name:"b".into()};let alias=NameKey{domain:None,namespace:"out".into(),name:"alias".into()};
        let candidate=Name{cell:cell.clone(),source:Some(a.clone()),metadata:json!({"declared_by":"consumer"})};
        db.cell_bind(&alias.namespace,&alias.name,&candidate).unwrap();db.commit().unwrap();db.begin().unwrap();
        let user=User::Name{key:alias.clone(),declared_by:"consumer".into()};assert_eq!(db.cell_refcount(&cell).unwrap(),1);assert_eq!(db.name_users(&a).unwrap(),vec![user.clone()]);
        let mut next=candidate.clone();next.source=Some(b.clone());db.cell_update_name_metadata(&alias,vec![next]).unwrap();assert!(db.name_users(&a).unwrap().is_empty());assert_eq!(db.name_users(&b).unwrap(),vec![user.clone()]);assert_eq!(db.cell_refcount(&cell).unwrap(),1);
        db.abort().unwrap();db.begin().unwrap();assert_eq!(db.name_users(&a).unwrap(),vec![user]);assert!(db.name_users(&b).unwrap().is_empty());
        db.cell_unbind(&alias.namespace,&alias.name).unwrap();db.cell_collect_garbage().unwrap();assert!(db.name_users(&a).unwrap().is_empty());assert!(db.cell_formula(&cell).unwrap().is_none());
    }
}
