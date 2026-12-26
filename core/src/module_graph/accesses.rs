//! Source occurrences travel with transient Lua values, not semantic cells.
//! A case can replace a previously invalid read with a valid use in an arm.
//! Only the exact operand addresses used there may acquire that arm's path.
use super::*;
use crate::lua_boundary::{CallConstruction, DimensionInput, LuaArgument, NameFact, SdkOperator};
use crate::storage::{CellInput, CellNameKey as Key, MemberPath, ProjectName};
use std::cell::Cell;

#[derive(Clone, Default)]
pub(super) struct ReadTrace {
    member: Option<Key>,
    inputs: Vec<(usize, String)>,
    // Call-local only. A memo entry must never capture an argument's
    // source coordinates, even if its cell is used in the callee's case.
    scope_depth: usize,
    // Counts belong to this particular Lua value. Equal CellIds can have
    // different consumers. Only some consumers are traced through a formula.
    uses: Cell<usize>,
    traced: Cell<usize>,
    is_case: bool,
}

impl ReadTrace {
    pub(super) fn member(key: Key) -> Self {
        Self {
            member: Some(key),
            ..Default::default()
        }
    }

    fn trace_use(&self) {
        self.traced.set(self.traced.get() + 1);
    }

    fn direct(&self) -> bool {
        self.uses.get() == 0 || self.uses.get() > self.traced.get()
    }
}

impl Graph {
    fn current_trace(&self, address: &str) -> Option<(&CellId, &ReadTrace)> {
        let AddressValue::Traced { cell, reads } = self.values.get(address)? else {
            return None;
        };
        (reads.scope_depth == self.pending_reads.len()).then_some((cell, reads.as_ref()))
    }

    pub(super) fn read_address(&self, address: &str) -> Result<&AddressValue> {
        let value = self.address_value(address)?;
        if let AddressValue::Traced { reads, .. } = value {
            if reads.scope_depth == self.pending_reads.len() {
                reads.uses.set(reads.uses.get() + 1);
            }
        }
        Ok(value)
    }

    pub(super) fn trace_output(&mut self, address: String, cell: CellId, mut reads: ReadTrace) {
        reads.scope_depth = self.pending_reads.len();
        if let Some(scope) = self.pending_reads.last_mut() {
            scope.push(address.clone());
        }
        self.values.insert(
            address,
            AddressValue::Traced {
                cell,
                reads: Box::new(reads),
            },
        );
    }

    pub(crate) fn begin_read_scope(&mut self) {
        self.pending_reads.push(Vec::new());
    }

    /// The caller receives a cell on a memo hit. Keep that same boundary
    /// after a miss, where Lua still holds the original wrapper. An argument
    /// returned by identity belongs to the caller and is not in this scope.
    pub(crate) fn close_read_scope(&mut self, keep_in_caller: bool) {
        let Some(scope) = self.pending_reads.pop() else {
            return;
        };
        let depth = self.pending_reads.len();
        for address in &scope {
            let Some(value) = self.values.get_mut(address) else {
                continue;
            };
            if let AddressValue::Traced { cell, reads } = value {
                if keep_in_caller {
                    reads.scope_depth = depth;
                } else {
                    *value = AddressValue::Cell(*cell);
                }
            }
        }
        if keep_in_caller {
            if let Some(caller) = self.pending_reads.last_mut() {
                caller.extend(scope);
            }
        }
    }

    /// Delay publishing the direct reads until every consumer in this call
    /// is known. A case never deletes evidence from another instance or a
    /// memo hit. Walk each direct operand at most once in this scope.
    pub(crate) fn finish_read_scope(&mut self) -> Result<()> {
        self.finish_families()?;
        let Some(scope) = self.pending_reads.last() else {
            return Ok(());
        };
        let mut pending = Vec::new();
        for address in scope {
            crate::interrupt::check()?;
            if let Some((_, reads)) = self.current_trace(address) {
                if reads.direct() {
                    pending.push(address.as_str());
                }
            }
        }
        let mut seen = BTreeSet::new();
        while let Some(address) = pending.pop() {
            crate::interrupt::check()?;
            if !seen.insert(address) {
                continue;
            }
            let Some((cell, reads)) = self.current_trace(address) else {
                continue;
            };
            if reads.is_case {
                self.publish_case_reads(*cell, address)?;
                continue;
            }
            if let Some(key) = &reads.member {
                Self::publish_read(key)?;
            }
            pending.extend(reads.inputs.iter().map(|(_, child)| child.as_str()));
        }
        self.close_read_scope(false);
        Ok(())
    }

    fn publish_read(key: &Key) -> Result<()> {
        let Key::Project(ProjectName::MemberRead { cell, module, .. }) = key else {
            return Ok(());
        };
        crate::context::with(|c| {
            let owner = c
                .store
                .saved_name_context()
                .map(|(name, factory)| NameOwner::new(name, factory))
                .unwrap_or_else(|| NameOwner::from_module(module.clone()));
            if &owner.declared_by != module {
                return Ok(());
            }
            c.store.cell_put_name(
                key,
                &CellName {
                    cell: *cell,
                    source: None,
                    metadata: NameMetadata::new(owner, NameProvenance::MemberRead),
                },
            )
        })
    }

    /// Keep only operands which lead to an actual source read. These addresses
    /// are discarded with Graph.values at the end of the transport unit.
    pub(super) fn read_operands(&self, fact: &NameFact) -> Option<(String, Vec<(CellId, String)>)> {
        let mut inputs = Vec::new();
        let mut collect = |arg: &DimensionInput| {
            if let DimensionInput::Address(address) = arg {
                if let Some((cell, _)) = self.current_trace(address) {
                    inputs.push((*cell, address.clone()));
                }
            }
        };
        fn visit(arg: &LuaArgument, collect: &mut impl FnMut(&DimensionInput)) {
            if let Some(input) = arg.reference() {
                collect(input);
            } else if let Some(entries) = arg.entries() {
                for child in entries.values() {
                    visit(child, collect);
                }
            }
        }
        let site = match fact {
            NameFact::Member(syntax) => {
                collect(&syntax.receiver);
                &syntax.site
            }
            NameFact::Binary(syntax) => {
                visit(&syntax.left, &mut collect);
                visit(&syntax.right, &mut collect);
                &syntax.site
            }
            NameFact::Unary(syntax) => {
                visit(&syntax.value, &mut collect);
                &syntax.site
            }
            NameFact::Call(syntax) if syntax.method.as_deref() != Some("case") => {
                collect(&syntax.callee);
                for arg in &syntax.arguments {
                    visit(arg, &mut collect);
                }
                &syntax.site
            }
            NameFact::Sdk(syntax) => {
                match &syntax.operation {
                    SdkOperator::Tuple { values } => {
                        for arg in values {
                            visit(arg, &mut collect);
                        }
                    }
                    SdkOperator::Position { receiver, .. } => collect(receiver),
                    _ => return None,
                }
                &syntax.site
            }
            _ => return None,
        };
        (!inputs.is_empty()).then(|| (site.reference.clone(), inputs))
    }

    pub(super) fn trace_operands(
        &mut self,
        output: &str,
        operands: Vec<(CellId, String)>,
    ) -> Result<()> {
        use crate::semantic_plan::evaluation::current_fact_input;
        let cell = match self.values.get(output) {
            Some(AddressValue::Cell(cell) | AddressValue::Traced { cell, .. }) => *cell,
            _ => return Ok(()),
        };
        let built = crate::context::with(|c| c.store.require_cell(&cell))?;
        // Only direct syntax operands are eligible. A selected declaration or
        // another occurrence of the same interned cell is never a source site.
        let slots: BTreeMap<_, _> = built
            .formula
            .inputs
            .iter()
            .enumerate()
            .filter_map(|(slot, input)| match input {
                CellInput::Cell(id) if current_fact_input(&built.formula, id) => Some((*id, slot)),
                _ => None,
            })
            .collect();
        let inputs = operands
            .into_iter()
            .filter_map(|(id, address)| {
                let slot = *slots.get(&id)?;
                let (_, reads) = self.current_trace(&address)?;
                reads.trace_use();
                Some((slot, address))
            })
            .collect::<Vec<_>>();
        if !inputs.is_empty() {
            match self.values.get_mut(output) {
                Some(AddressValue::Traced { reads, .. }) => reads.inputs = inputs,
                Some(AddressValue::Cell(_)) => self.trace_output(
                    output.to_owned(),
                    cell,
                    ReadTrace {
                        inputs,
                        ..Default::default()
                    },
                ),
                _ => {}
            }
        }
        Ok(())
    }

    /// The order is the one used by case_formula. Resolve addresses separately
    /// in each arm, even if their provisional (unrefined) cells are identical.
    pub(super) fn trace_case(&mut self, call: &CallConstruction) -> Result<()> {
        use cell_operation::TableKey::{Index, Name};
        let Some(entries) = call.arguments.first().and_then(LuaArgument::entries) else {
            return Ok(());
        };
        let case = *self
            .address_value(&call.site.reference)?
            .cell()
            .ok_or("missing case cell")?;
        let mut inputs = Vec::new();
        let mut add = |slot: usize, arg: Option<&DimensionInput>| {
            if let Some(DimensionInput::Address(address)) = arg {
                if let Some((_, reads)) = self.current_trace(address) {
                    reads.trace_use();
                    inputs.push((slot, address.clone()));
                }
            }
        };
        add(0, Some(&call.callee));
        let mut slot = 1usize;
        while let Some(pair) = entries
            .get(&Index(slot.div_ceil(2)))
            .and_then(LuaArgument::entries)
        {
            add(slot, pair.get(&Index(1)).and_then(LuaArgument::reference));
            add(
                slot + 1,
                pair.get(&Index(2)).and_then(LuaArgument::reference),
            );
            slot += 2;
        }
        add(
            slot,
            entries
                .get(&Name("default".into()))
                .and_then(LuaArgument::reference),
        );
        if inputs.is_empty() {
            return Ok(());
        }
        // A later schema change can make even a currently valid inner case
        // depend on its outer guard without running this Lua code again.
        self.trace_output(
            call.site.reference.clone(),
            case,
            ReadTrace {
                inputs,
                is_case: true,
                ..Default::default()
            },
        );
        Ok(())
    }

    /// Compose paths bottom-up. A shared operand has one suffix per read,
    /// reached by every parent slot that actually used it. In particular,
    /// reusing the previous case in several arms cannot multiply its paths.
    fn publish_case_reads(&self, case: CellId, root: &str) -> Result<()> {
        let mut paths: Vec<(&Key, MemberPath)> = Vec::new();
        // For each completed Lua operand, the reads it contains and their
        // entry rows in paths. Addresses disappear with this traversal.
        let mut completed: BTreeMap<&str, Vec<(usize, usize)>> = BTreeMap::new();
        let mut pending = vec![(root, false)];
        while let Some((address, expanded)) = pending.pop() {
            crate::interrupt::check()?;
            if completed.contains_key(address) {
                continue;
            }
            let Some((_, reads)) = self.current_trace(address) else {
                continue;
            };
            if !expanded {
                pending.push((address, true));
                pending.extend(
                    reads
                        .inputs
                        .iter()
                        .map(|(_, child)| (child.as_str(), false)),
                );
                continue;
            }
            let mut rows = BTreeMap::<usize, Vec<(usize, usize)>>::new();
            for (slot, child) in &reads.inputs {
                if let Some(suffixes) = completed.get(child.as_str()) {
                    for &(target, next) in suffixes {
                        rows.entry(target).or_default().push((*slot, next));
                    }
                }
            }
            let mut suffixes = Vec::new();
            if let Some(key) = &reads.member {
                suffixes.push((paths.len(), 0));
                paths.push((key, Vec::new()));
            }
            for (target, row) in rows {
                let path = &mut paths[target].1;
                path.push(row);
                suffixes.push((target, path.len()));
            }
            completed.insert(address, suffixes);
        }
        for (original, path) in paths {
            crate::interrupt::check()?;
            let mut key = original.clone();
            if let Key::Project(ProjectName::MemberRead {
                cell, member_path, ..
            }) = &mut key
            {
                *cell = case;
                *member_path = Some(path);
                Self::publish_read(&key)?;
            }
        }
        Ok(())
    }

    /// One repeatable Lua field can also read a namespace object or an
    /// ordinary table. Keep that evidence with the executing module's exports
    /// and memo. Its already-built file scope supplies a lifetime anchor.
    pub(super) fn other_read(&self, path: String, field: usize) -> Result<()> {
        crate::context::with(|c| {
            let path = c.store.canonical_file_path(&path);
            let Some(scope) = c.store.cell_get_name(&Key::FileScope(path.clone()))? else {
                return Ok(());
            };
            let owner = c.store.name_owner(Some(&DeclarationLocation {
                path: path.clone(),
                line: 1,
            }))?;
            let key = Key::Project(ProjectName::MemberRead {
                module: owner.declared_by.clone(),
                path,
                field,
                cell: scope.cell,
                member_path: None,
            });
            c.store.cell_put_name(
                &key,
                &CellName {
                    source: None,
                    cell: scope.cell,
                    metadata: NameMetadata::new(owner, NameProvenance::MemberRead),
                },
            )
        })
    }
}
