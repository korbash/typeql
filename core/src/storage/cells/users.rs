//! The two reverse indexes derived from immutable formula inputs, and root counts.
use super::*;
pub(in crate::storage) const CELL_USERS: MultimapTableDefinition<&str, &[u8]> =
    MultimapTableDefinition::new("cells.users");
pub(in crate::storage) const NAME_USERS: MultimapTableDefinition<(&str, &str), &[u8]> =
    MultimapTableDefinition::new("names.users");
pub(in crate::storage) const REFCOUNT: TableDefinition<&str, u64> =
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
    pub(crate) fn cell_observe_module_read(&self, input: Input) -> Result<()> {
        let Some((module, factory)) = self.saved_name_owner.borrow().clone() else { return Ok(()) };
        self.call_observed_barrier();
        if let Input::Cell(id) = &input { self.cell_result_required(id)?; }
        self.cell_add_user(&input, &User::Module(module.clone()))?;
        let existing=self.module_barrier_reads(&module)?;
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

    pub(crate) fn cell_refcount(&self, id: &CellId) -> Result<u64> {
        read!(self, tx, {
            Ok(tx
                .open_table(REFCOUNT)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get(id.0.as_str())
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
                .insert(id.0.as_str(), count)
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
                .get(id.0.as_str())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|r| {
                    decode(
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
                .get((key.namespace.as_str(), key.name.as_str()))
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|r| {
                    decode(
                        r.map_err(|e| crate::CoreError::Storage(e.to_string()))?
                            .value(),
                    )
                })
                .collect()
        })
    }
    pub(crate) fn cell_add_module_user(&self, id: &CellId, module: &str) -> Result<()> {
        if self.cell_formula(id)?.is_none() {
            return Err("module barrier read without a cell".into());
        }
        self.cell_add_user(&Input::Cell(id.clone()), &User::Module(module.into()))
    }
    pub(crate) fn cell_remove_module_user(&self, id: &CellId, module: &str) -> Result<()> {
        self.cell_remove_user(&Input::Cell(id.clone()), &User::Module(module.into()))
    }
    pub(super) fn cell_add_user(&self, input: &Input, user: &User) -> Result<()> {
        let data = encode(user)?;
        let existed = self.write(|tx| {
            let existed = match input {
                Input::Cell(id) => tx
                    .open_multimap_table(CELL_USERS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .insert(id.0.as_str(), data.as_slice()),
                Input::Name(key) => tx
                    .open_multimap_table(NAME_USERS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .insert((key.namespace.as_str(), key.name.as_str()), data.as_slice()),
            }
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            if !existed {
                self.row_writes.set(self.row_writes.get() + 1);
                self.row_write_bytes
                    .set(self.row_write_bytes.get() + data.len() as u64);
                self.changed.set(true);
            }
            Ok(existed)
        })?;
        if !existed {
            if let Input::Cell(id) = input {
                self.cell_change_refcount(id, true)?;
            }
        }
        Ok(())
    }
    pub(super) fn cell_remove_user(&self, input: &Input, user: &User) -> Result<()> {
        let data = encode(user)?;
        let removed = self.write(|tx| {
            let removed = match input {
                Input::Cell(id) => tx
                    .open_multimap_table(CELL_USERS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .remove(id.0.as_str(), data.as_slice()),
                Input::Name(key) => tx
                    .open_multimap_table(NAME_USERS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .remove((key.namespace.as_str(), key.name.as_str()), data.as_slice()),
            }
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            if removed {
                self.row_writes.set(self.row_writes.get() + 1);
                self.changed.set(true);
            }
            Ok(removed)
        })?;
        if removed {
            if let Input::Cell(id) = input {
                self.cell_change_refcount(id, false)?;
            }
        }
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
                    .remove(id.0.as_str())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                tx.open_table(RESULTS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .remove(id.0.as_str())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                tx.open_table(REFCOUNT)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .remove(id.0.as_str())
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
                &NameKey {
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
            &Name {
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
    fn name_candidates_keep_separate_module_ownership_and_deduplicate_assignment() {
        let db = Store::memory().unwrap();
        let value = cell(&db, 1, vec![]);
        let candidate = |module: &str| Name {
            cell: value.clone(),
            metadata: json!({"declared_by":module,"declaration_phase":"module"}),
        };
        db.cell_bind("shared", "value", &candidate("one")).unwrap();
        db.cell_bind("shared", "value", &candidate("one")).unwrap();
        assert_eq!(
            db.cell_refcount(&value).unwrap(),
            1,
            "same module assigning the same object twice is one candidate"
        );
        db.cell_bind("shared", "value", &candidate("two")).unwrap();
        assert_eq!(
            db.cell_refcount(&value).unwrap(),
            2,
            "each declaring module owns a separate candidate"
        );
        assert_eq!(db.cell_members("shared").unwrap().len(), 2);
        for name in ["one", "two"] {
            module(
                &db,
                name,
                vec![NameKey {
                    namespace: "shared".into(),
                    name: "value".into(),
                }],
            );
        }
        db.saved_names_begin("entry").unwrap();
        db.saved_name_scope("one", false, true).unwrap();
        db.cell_names_finish().unwrap();
        db.saved_names_end();
        let remaining = db.cell_members("shared").unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].1.metadata["declared_by"], "two");
        assert_eq!(db.cell_refcount(&value).unwrap(), 1);
        db.cell_collect_garbage().unwrap();
        assert!(db.cell_formula(&value).unwrap().is_some());
    }
    #[test]
    fn retarget_collision_merges_one_candidate_without_collecting_target() {
        let db = Store::memory().unwrap();
        let a = cell(&db, 1, vec![]);
        let b = cell(&db, 2, vec![]);
        let target = cell(&db, 3, vec![]);
        let key = NameKey {
            namespace: "shared".into(),
            name: "value".into(),
        };
        for cell in [&a, &b] {
            db.cell_bind(
                &key.namespace,
                &key.name,
                &Name {
                    cell: cell.clone(),
                    metadata: json!({"declared_by":"one"}),
                },
            )
            .unwrap();
        }
        assert!(
            db.cell_name(&key.namespace, &key.name).is_err(),
            "native transport cannot select a first ambiguous candidate"
        );
        assert_eq!(
            db.cell_candidates(&key.namespace, &key.name).unwrap().len(),
            2
        );
        db.cell_retarget_candidate(&key, "one", &a, &target)
            .unwrap();
        db.cell_retarget_candidate(&key, "one", &b, &target)
            .unwrap();
        assert_eq!(
            db.cell_candidates(&key.namespace, &key.name).unwrap().len(),
            1
        );
        assert_eq!(db.cell_refcount(&target).unwrap(), 1);
        assert_eq!(
            db.cell_users(&target).unwrap(),
            vec![User::Name {
                key: key.clone(),
                declared_by: "one".into()
            }]
        );
        db.cell_collect_garbage().unwrap();
        assert!(db.cell_result(&target).unwrap().is_some());
        assert!(db.cell_formula(&a).unwrap().is_none());
        assert!(db.cell_formula(&b).unwrap().is_none());
    }
    #[test]
    fn candidate_retarget_and_cascade_rollback_restore_names_and_user_edges() {
        let db = Store::memory().unwrap();
        let a = cell(&db, 1, vec![]);
        let b = cell(&db, 2, vec![]);
        let key = NameKey {
            namespace: "shared".into(),
            name: "value".into(),
        };
        for name in ["value", "alias"] {
            db.cell_bind(
                "shared",
                name,
                &Name {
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
        let miss = NameKey {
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
        let key = NameKey {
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
        let name=NameKey{namespace:"provider".into(),name:"missing".into()};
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
