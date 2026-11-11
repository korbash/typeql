//! Current name roots; immutable formula history is stored separately.
use super::*;
use std::collections::BTreeMap;

#[derive(Default)]
pub(in crate::storage) struct Draft {
    depth: usize,
    names: BTreeMap<(String, String), Name>,
}

impl Store {
    pub(crate) fn take_composition_projections(&self) -> Vec<u64> {
        std::mem::take(&mut *self.composition_projections.borrow_mut())
            .into_iter()
            .collect()
    }
    pub(crate) fn cell_names_begin(&self) {
        let mut current = self.name_draft.borrow_mut();
        if current.is_none() {
            self.call_seen.borrow_mut().clear();
        }
        let draft = current.get_or_insert_with(Draft::default);
        draft.depth += 1;
    }
    pub(crate) fn cell_names_finish(&self) -> Result<Vec<u64>> {
        let names = {
            let mut current = self.name_draft.borrow_mut();
            let draft = current.as_mut().ok_or("no name publication")?;
            draft.depth -= 1;
            if draft.depth != 0 {
                return Ok(Vec::new());
            }
            current.take().unwrap().names
        };
        for (scope, name, _) in self.cell_names_saved()? {
            if scope != "@sdk" && !names.contains_key(&(scope.clone(), name.clone())) {
                self.cell_unbind(&scope, &name)?;
            }
        }
        let mut compositions = Vec::new();
        for ((scope, name), binding) in names {
            if name == "*"
                && self
                    .cell_previous_name(&scope, &name)?
                    .is_none_or(|old| old.cell != binding.cell)
            {
                if let Some(facade) = binding.metadata["facade"].as_u64() {
                    compositions.push(facade);
                }
            }
            self.cell_bind(&scope, &name, &binding)?;
        }
        Ok(compositions)
    }
    pub(crate) fn cell_bind(&self, scope: &str, name: &str, value: &Name) -> Result<()> {
        if self.cell_formula(&value.cell)?.is_none() {
            return Err("name without a formula cell".into());
        }
        if name == "*"
            && self
                .cell_name(scope, name)?
                .is_none_or(|old| old.cell != value.cell)
        {
            if let Some(facade) = value.metadata["facade"].as_u64() {
                self.composition_projections.borrow_mut().insert(facade);
            }
        }
        self.capture_name(scope, name, value);
        if scope != "@sdk" {
            if let Some(draft) = self.name_draft.borrow_mut().as_mut() {
                draft
                    .names
                    .insert((scope.into(), name.into()), value.clone());
                return Ok(());
            }
        }
        if let Some(previous) = self.cell_name(scope, name)? {
            if canonical_key(&previous)? == canonical_key(value)? {
                return Ok(());
            }
        }
        let key = serde_json::to_string(&(scope, name))
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        let data = encode(value)?;
        self.write(|tx| {
            tx.open_table(CELL_NAMES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .insert(key.as_str(), data.as_slice())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            self.row_writes.set(self.row_writes.get() + 1);
            self.row_write_bytes
                .set(self.row_write_bytes.get() + data.len() as u64);
            self.changed.set(true);
            Ok(())
        })
    }
    pub(crate) fn cell_clear_errors(&self, path: &str) -> Result<()> {
        for (scope, name, binding) in self.cell_names()? {
            if binding.metadata["diagnostic"]["path"] == path {
                self.cell_unbind(&scope, &name)?;
            }
        }
        Ok(())
    }
    /// Removing a current name never retires its immutable formula/result.
    pub(crate) fn cell_unbind(&self, scope: &str, name: &str) -> Result<()> {
        if scope != "@sdk" {
            if let Some(draft) = self.name_draft.borrow_mut().as_mut() {
                draft.names.remove(&(scope.into(), name.into()));
                return Ok(());
            }
        }
        let key = serde_json::to_string(&(scope, name))
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        self.write(|tx| {
            let removed = tx
                .open_table(CELL_NAMES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .remove(key.as_str())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .is_some();
            if removed {
                self.row_writes.set(self.row_writes.get() + 1);
                self.changed.set(true);
            }
            Ok(())
        })
    }
    pub(crate) fn cell_errors(&self, path: Option<&str>) -> Result<Value> {
        let mut diagnostics = BTreeMap::new();
        for (_, _, binding) in self.cell_names()? {
            let diagnostic = &binding.metadata["diagnostic"];
            if diagnostic.is_object() && path.is_none_or(|path| diagnostic["path"] == path) {
                diagnostics.insert(canonical_key(diagnostic)?, diagnostic.clone());
            }
        }
        Ok(Value::Array(diagnostics.into_values().collect()))
    }
    pub(crate) fn cell_members(&self, scope: &str) -> Result<Vec<(String, Name)>> {
        if scope != "@sdk" {
            if let Some(draft) = self.name_draft.borrow().as_ref() {
                return Ok(draft
                    .names
                    .range((scope.to_owned(), String::new())..)
                    .take_while(|((namespace, _), _)| namespace == scope)
                    .map(|((_, name), binding)| (name.clone(), binding.clone()))
                    .collect());
            }
        }
        let prefix = format!(
            "[{},",
            serde_json::to_string(scope).map_err(|e| crate::CoreError::Storage(e.to_string()))?
        );
        let upper = format!("{prefix}\u{10ffff}");
        read!(self, tx, {
            let table = tx
                .open_table(CELL_NAMES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let mut members = Vec::new();
            for item in table
                .range(prefix.as_str()..upper.as_str())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            {
                let (key, data) = item.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                let (_, name): (String, String) = serde_json::from_str(key.value())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                members.push((name, decode(data.value())?));
            }
            Ok(members)
        })
    }
    pub(crate) fn cell_names(&self) -> Result<Vec<(String, String, Name)>> {
        let saved = self.cell_names_saved()?;
        Ok(if let Some(draft) = self.name_draft.borrow().as_ref() {
            saved
                .into_iter()
                .filter(|(scope, _, _)| scope == "@sdk")
                .chain(
                    draft.names.iter().map(|((scope, name), binding)| {
                        (scope.clone(), name.clone(), binding.clone())
                    }),
                )
                .collect()
        } else {
            saved
        })
    }
    fn cell_names_saved(&self) -> Result<Vec<(String, String, Name)>> {
        read!(self, tx, {
            let table = tx
                .open_table(CELL_NAMES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let names = table
                .iter()
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|entry| {
                    let (key, value) =
                        entry.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    let (scope, name): (String, String) = serde_json::from_str(key.value())
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    Ok((scope, name, decode(value.value())?))
                })
                .collect();
            names
        })
    }
    pub(crate) fn cell_name(&self, scope: &str, name: &str) -> Result<Option<Name>> {
        if scope != "@sdk" {
            if let Some(draft) = self.name_draft.borrow().as_ref() {
                return Ok(draft.names.get(&(scope.into(), name.into())).cloned());
            }
        }
        self.cell_previous_name(scope, name)
    }
    /// Saved binding before the current model publication, for replacement accounting.
    pub(crate) fn cell_previous_name(&self, scope: &str, name: &str) -> Result<Option<Name>> {
        let key = serde_json::to_string(&(scope, name))
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        read!(self, tx, {
            let table = tx
                .open_table(CELL_NAMES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            table
                .get(key.as_str())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|data| decode(data.value()))
                .transpose()
        })
    }
}
