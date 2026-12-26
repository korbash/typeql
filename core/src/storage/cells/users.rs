//! The two reverse indexes derived from immutable formula inputs, and root counts.
use super::*;
pub(in crate::storage) const CELL_USERS: MultimapTableDefinition<&[u8; 32], &[u8]> =
    MultimapTableDefinition::new("cells.users");
pub(in crate::storage) const NAME_USERS: MultimapTableDefinition<&[u8], &[u8]> =
    MultimapTableDefinition::new("names.users");
pub(in crate::storage) const REFCOUNT: TableDefinition<&[u8; 32], u64> =
    TableDefinition::new("cells.refcount");

impl Store {
    /// External graph inspection is in definition coordinates. Collapse the
    /// reader retaining the definition, keeping each declaration's owner.
    pub(crate) fn definition_users(&self, id: &CellId) -> Result<Vec<User>> {
        let mut users = BTreeSet::new();
        for user in self.cell_users(id)? {
            let reader = match user {
                User::Resolution(reader) => reader,
                User::Cell(child) => match self.require_cell(&child)?.resolved.get() {
                    Some(target) if target == id => child,
                    Some(_) => continue, // Its definition already has a direct edge.
                    None => {
                        users.insert(User::Cell(child));
                        continue;
                    }
                },
                other => {
                    users.insert(other);
                    continue;
                }
            };
            users.extend(self.cell_users(&reader)?.into_iter().filter(|user| {
                matches!(user, User::Name { .. } | User::Module(_))
            }));
        }
        let mut visible = Vec::new();
        for user in users {
            if let User::Name { key, .. } = &user {
                let Some(holder) = self.published_name(key)? else { continue };
                if self.definition_id(holder.cell) != *id {
                    continue;
                }
            }
            visible.push(user);
        }
        Ok(visible)
    }

    pub(crate) fn cell_refcount(&self, id: &CellId) -> Result<u64> {
        read!(self, tx, {
            Ok(tx
                .open_table(REFCOUNT)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get(&id.0)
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
                .insert(&id.0, count)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            self.row_writes.set(self.row_writes.get() + 1);
            self.changed.set(true);
            Ok(())
        })?;
        if count == 0 {
            self.writer()?.cell_garbage.borrow_mut().insert(id.clone());
        }
        Ok(())
    }
    pub(crate) fn cell_users(&self, id: &CellId) -> Result<Vec<User>> {
        read!(self, tx, {
            tx.open_multimap_table(CELL_USERS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get(&id.0)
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
                .get(encode(key)?.as_slice())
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
    /// Only an owner transition creates or removes a unique live edge.
    pub(super) fn cell_add_user(&self, input: &Input, user: &User) -> Result<()> {
        self.cell_transition_user(input, user, true)
    }
    pub(super) fn cell_remove_user(&self, input: &Input, user: &User) -> Result<()> {
        self.cell_transition_user(input, user, false)
    }
    pub(in crate::storage) fn cell_transition_user(
        &self,
        input: &Input,
        user: &User,
        adding: bool,
    ) -> Result<()> {
        let data = codec::user(user)?;
        self.write(|tx| {
            match input {
                Input::Cell(id) => tx
                    .open_multimap_table(CELL_USERS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .transition(&id.0, data.as_slice(), adding),
                Input::Name(key) => tx
                    .open_multimap_table(NAME_USERS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .transition(encode(key)?.as_slice(), data.as_slice(), adding),
            }
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            self.row_writes.set(self.row_writes.get() + 1);
            self.row_write_bytes
                .set(self.row_write_bytes.get() + data.len() as u64);
            self.changed.set(true);
            Ok(())
        })?;
        if let Input::Cell(id) = input {
            self.cell_change_refcount(id, adding)?;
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
            let next = self.writer()?.cell_garbage.borrow_mut().pop_first();
            let Some(id) = next else { break };
            if self.cell_refcount(&id)? != 0 {
                continue;
            }
            let Some(cell) = self.cell(&id) else {
                continue;
            };
            if !self.cell_users(&id)?.is_empty() {
                return Err("cell with users has zero refcount".into());
            }
            for input in cell.formula.inputs.iter().collect::<BTreeSet<_>>() {
                self.cell_remove_user(input, &User::Cell(id.clone()))?;
            }
            if let Some(resolved) = cell.resolved.get() {
                self.remove_expression(id, *resolved, &cell.formula)?;
                self.graph.borrow_mut().remove(&id);
                crate::interrupt::observe_cells(|trace| trace.touch(*resolved));
                continue;
            }
            self.write(|tx| {
                tx.open_table(CELLS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .remove(&id.0)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                crate::interrupt::count_work(crate::interrupt::WorkKind::FormulaWrites);
                tx.open_table(RESULTS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .remove(&id.0)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                crate::interrupt::count_work(crate::interrupt::WorkKind::ResultWrites);
                tx.open_table(REFCOUNT)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .remove(&id.0)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                self.row_writes.set(self.row_writes.get() + 3);
                self.changed.set(true);
                Ok(())
            })?;
            self.graph.borrow_mut().remove(&id);
            crate::interrupt::observe_cells(|trace| trace.touch(id));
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
            .save_cell(
                Formula {
                    operation: crate::storage::cell_operation::Operation::fixture(
                        "test".into(),
                        crate::storage::cell_operation::Datum::from(json!(value)),
                    ),
                    inputs,
                },
                super::test_result(json!(value)),
            )
            .unwrap();
        id
    }
    fn bind(db: &Store, name: &str, id: &CellId) {
        if let Some(previous) = db.cell_name("test", name).unwrap() {
            db.cell_retarget_candidate(&NameKey::object("test", name), "", &previous.cell, id)
                .unwrap();
            return;
        }
        db.cell_bind(
            "test",
            name,
            &Name {
                source: None,
                cell: id.clone(),
                metadata: crate::storage::NameMetadata::fixture("fixture", None, None),
            },
        )
        .unwrap();
    }
    fn module(db: &Store, name: &str, exports: Vec<NameKey>) {
        db.save_module(&crate::storage::modules::ModuleRecord {
            name: name.into(),
            path: format!("/{name}.lua"),
            code: "test".into(),
            exports,
            conservative: vec![],
            ..Default::default()
        })
        .unwrap();
    }
    #[test]
    fn one_name_keeps_one_owner_and_reference_on_idempotent_assignment() {
        let db = Store::memory().unwrap();
        let value = cell(&db, 1, vec![]);
        for module in ["one", "one"] {
            db.cell_bind(
                "shared",
                "value",
                &Name {
                    source: None,
                    cell: value.clone(),
                    metadata: NameMetadata::fixture(module, None, None),
                },
            )
            .unwrap();
        }
        assert_eq!(db.cell_refcount(&value).unwrap(), 1);
        assert_eq!(db.cell_members("shared").unwrap().len(), 1);
        assert_eq!(
            db.cell_name("shared", "value")
                .unwrap()
                .unwrap()
                .metadata
                .owner(),
            "one"
        );
        module(&db, "one", vec![NameKey::object("shared", "value")]);
        db.saved_names_begin("entry").unwrap();
        db.saved_name_scope("one", false, true).unwrap();
        db.cell_names_finish().unwrap();
        db.saved_names_end();
        assert!(db.cell_name("shared", "value").unwrap().is_none());
        db.cell_collect_garbage().unwrap();
        assert!(db.formula(&value).unwrap().is_none());
    }
    #[test]
    fn rejected_replacement_preserves_users_and_retarget_releases_old_cell() {
        let db = Store::memory().unwrap();
        let a = cell(&db, 1, vec![]);
        let b = cell(&db, 2, vec![]);
        let key = NameKey::object("shared", "value");
        db.cell_put_name(
            &key,
            &Name {
                source: None,
                cell: a.clone(),
                metadata: NameMetadata::fixture("one", None, None),
            },
        )
        .unwrap();
        // Another module's publication of the held key waits at its parked
        // address; the first module in name order keeps the key.
        db.cell_put_name(
            &key,
            &Name {
                source: None,
                cell: b.clone(),
                metadata: NameMetadata::fixture("two", None, None),
            },
        )
        .unwrap();
        let parked = NameKey::Project(ProjectName::Parked {
            module: "two".into(),
            key: Box::new(key.clone()),
        });
        let waiting = db.cell_get_name(&parked).unwrap().unwrap();
        assert_eq!(
            (waiting.cell, waiting.metadata.blocked_metric_key),
            (b.clone(), Some(key.clone()))
        );
        assert_eq!(db.name_users(&key).unwrap().len(), 1);
        db.cell_delete_name(&parked).unwrap();
        let error = db
            .cell_put_name(
                &key,
                &Name {
                    source: None,
                    cell: b.clone(),
                    metadata: NameMetadata::fixture("one", None, None),
                },
            )
            .unwrap_err();
        assert_eq!(error.to_string(), "duplicate export shared.value");
        assert_eq!(db.cell_name("shared", "value").unwrap().unwrap().cell, a);
        assert_eq!(db.cell_refcount(&a).unwrap(), 1);
        assert_eq!(db.cell_refcount(&b).unwrap(), 0);
        assert!(db.cell_retarget_candidate(&key, "one", &a, &b).unwrap());
        assert_eq!(db.cell_name("shared", "value").unwrap().unwrap().cell, b);
        assert_eq!(db.cell_refcount(&b).unwrap(), 1);
        assert_eq!(db.cell_refcount(&a).unwrap(), 0);
        db.cell_collect_garbage().unwrap();
        assert!(db.formula(&a).unwrap().is_none());
        assert!(db.formula(&b).unwrap().is_some());
    }
    #[test]
    fn candidate_retarget_and_cascade_rollback_restore_names_and_user_edges() {
        let db = Store::memory().unwrap();
        let a = cell(&db, 1, vec![]);
        let b = cell(&db, 2, vec![]);
        let key = NameKey::object("shared", "value");
        for name in ["value", "alias"] {
            db.cell_bind(
                "shared",
                name,
                &Name {
                    source: None,
                    cell: a.clone(),
                    metadata: NameMetadata::fixture("one", None, None),
                },
            )
            .unwrap();
        }
        db.commit().unwrap();
        db.begin().unwrap();
        db.cell_retarget_candidate(&key, "one", &a, &b).unwrap();
        db.cell_unbind("shared", "alias").unwrap();
        db.cell_collect_garbage().unwrap();
        assert!(db.formula(&a).unwrap().is_none());
        db.abort().unwrap();
        db.begin().unwrap();
        assert_eq!(db.cell_name("shared", "value").unwrap().unwrap().cell, a);
        assert_eq!(db.cell_name("shared", "alias").unwrap().unwrap().cell, a);
        assert_eq!(db.cell_refcount(&a).unwrap(), 2);
        assert_eq!(db.cell_users(&a).unwrap().len(), 2);
        assert!(db.result(&a).unwrap().is_some());
    }
    #[test]
    fn indexes_include_misses_and_count_users_not_repeated_input_slots() {
        let db = Store::memory().unwrap();
        let base = cell(&db, 1, vec![]);
        let miss = NameKey::object("empty", "absent");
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
        // The two repeated input slots are shared within each owner. A
        // definition uses the operand and its reader must follow replacement
        // of the lexical operand without redirecting unrelated readers.
        let selected = db.resolved_id(&child).unwrap();
        assert_ne!(selected, child);
        let check_edges = || {
            assert_eq!(db.cell_refcount(&base).unwrap(), 2);
            assert_eq!(
                db.cell_users(&base).unwrap().into_iter().collect::<BTreeSet<_>>(),
                BTreeSet::from([User::Cell(child), User::Cell(selected)]),
            );
            assert_eq!(db.cell_users(&selected).unwrap(), [User::Resolution(child)]);
            assert_eq!(db.name_users(&miss).unwrap(), [User::Cell(child)]);
        };
        check_edges();
        // Reusing an identical formula never duplicates its users.
        assert_eq!(
            cell(&db, 2, db.formula(&child).unwrap().unwrap().inputs),
            child
        );
        check_edges();
        db.cell_collect_garbage().unwrap();
        assert!(db.name_users(&miss).unwrap().is_empty());
        for id in [base, selected, child] {
            assert!(db.cell_users(&id).unwrap().is_empty());
            assert_eq!(db.cell_refcount(&id).unwrap(), 0);
            assert!(db.formula(&id).unwrap().is_none());
        }
    }
    #[test]
    fn rebinding_one_alias_keeps_the_other_then_collects_the_whole_unrooted_chain() {
        let db = Store::memory().unwrap();
        let base = cell(&db, 1, vec![]);
        let key = NameKey::object("test", "candidate");
        let child = cell(
            &db,
            2,
            vec![Input::Cell(base.clone()), Input::Name(key.clone())],
        );
        bind(&db, "A", &child);
        bind(&db, "B", &child);
        let replacement = cell(&db, 3, vec![]);
        assert!(db
            .cell_retarget_candidate(
                &NameKey::object("test", "A"),
                "fixture",
                &child,
                &replacement
            )
            .unwrap());
        db.cell_collect_garbage().unwrap();
        assert_eq!(db.cell_name("test", "B").unwrap().unwrap().cell, child);
        assert!(db.result(&base).unwrap().is_some());
        assert_eq!(db.cell_refcount(&child).unwrap(), 1);
        db.cell_unbind("test", "B").unwrap();
        db.cell_collect_garbage().unwrap();
        for id in [&base, &child] {
            assert!(db.formula(id).unwrap().is_none());
            assert!(db.result(id).unwrap().is_none());
            assert_eq!(db.cell_refcount(id).unwrap(), 0);
        }
        assert!(db.name_users(&key).unwrap().is_empty());
        assert!(db.result(&replacement).unwrap().is_some());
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
        assert!(db.formula(&base).unwrap().is_none());
        db.abort().unwrap();
        db.begin().unwrap();
        assert_eq!(db.cell_name("test", "root").unwrap().unwrap().cell, child);
        assert!(db.result(&base).unwrap().is_some());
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
    use serde_json::json;
    #[test]
    fn direct_alias_source_edges_replace_atomically_without_an_extra_cell_reference() {
        let db = Store::memory().unwrap();
        let cell = db
            .save_cell(
                Formula {
                    operation: crate::storage::cell_operation::Operation::Literal(
                        crate::storage::cell_operation::Datum::Integer(1),
                    ),
                    inputs: vec![],
                },
                super::super::test_result(json!(1)),
            )
            .unwrap();
        let a = NameKey::object("source", "a");
        let b = NameKey::object("source", "b");
        let alias = NameKey::object("out", "alias");
        let candidate = Name {
            cell: cell.clone(),
            source: Some(a.clone()),
            metadata: NameMetadata::fixture("consumer", None, None),
        };
        db.cell_put_name(&alias, &candidate).unwrap();
        db.commit().unwrap();
        db.begin().unwrap();
        let user = User::Name {
            key: alias.clone(),
            declared_by: "consumer".into(),
        };
        assert_eq!(db.cell_refcount(&cell).unwrap(), 1);
        assert_eq!(db.name_users(&a).unwrap(), vec![user.clone()]);
        let mut next = candidate.clone();
        next.source = Some(b.clone());
        db.cell_update_name_metadata(&alias, next).unwrap();
        assert!(db.name_users(&a).unwrap().is_empty());
        assert_eq!(db.name_users(&b).unwrap(), vec![user.clone()]);
        assert_eq!(db.cell_refcount(&cell).unwrap(), 1);
        db.abort().unwrap();
        db.begin().unwrap();
        assert_eq!(db.name_users(&a).unwrap(), vec![user]);
        assert!(db.name_users(&b).unwrap().is_empty());
        db.cell_delete_name(&alias).unwrap();
        db.cell_collect_garbage().unwrap();
        assert!(db.name_users(&a).unwrap().is_empty());
        assert!(db.formula(&cell).unwrap().is_none());
    }
}
