//! Memo outputs belong to a whole exported call, never to constructor steps.
use super::*;
use crate::CoreError;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
mod code;

pub(super) const CALLS: TableDefinition<&str, &[u8]> = TableDefinition::new("cells.calls");

#[derive(Clone, Serialize, Deserialize)]
struct Binding {
    scope: String,
    name: String,
    value: CellName,
}
#[derive(Clone, Serialize, Deserialize)]
struct Saved {
    results: Vec<u64>,
    cells: Vec<CellId>,
    names: Vec<Binding>,
    objects: Vec<u64>,
}
pub(super) struct Frame {
    key: String,
    cells: BTreeMap<String, CellId>,
    names: BTreeMap<(String, String), CellName>,
    objects: BTreeSet<u64>,
}
impl Store {
    pub(super) fn capture_cell(&self, cell: &CellId) {
        for frame in self.call_frames.borrow_mut().iter_mut() {
            frame.cells.insert(cell.0.clone(), cell.clone());
        }
    }
    pub(super) fn capture_name(&self, scope: &str, name: &str, value: &CellName) {
        for frame in self.call_frames.borrow_mut().iter_mut() {
            frame
                .names
                .insert((scope.into(), name.into()), value.clone());
        }
    }
    pub(super) fn capture_objects(&self, ids: impl IntoIterator<Item = u64>) {
        let ids = ids.into_iter().collect::<Vec<_>>();
        for frame in self.call_frames.borrow_mut().iter_mut() {
            frame.objects.extend(ids.iter().copied());
        }
    }
    fn call_begin(&self, key: &str) {
        self.call_frames.borrow_mut().push(Frame {
            key: key.into(),
            cells: BTreeMap::new(),
            names: BTreeMap::new(),
            objects: BTreeSet::new(),
        });
    }
    fn call_cancel(&self, key: &str) -> Result<Frame> {
        let mut frames = self.call_frames.borrow_mut();
        if !frames.last().is_some_and(|frame| frame.key == key) {
            return Err("unbalanced exported call memo".into());
        }
        Ok(frames.pop().unwrap())
    }
}

pub(super) fn evaluate(db: &Store, request: &Value) -> Result<Value> {
    let method = request["method"].as_str().unwrap_or("");
    if method == "constructor_cancel" {
        db.call_cancel(
            request["key"]
                .as_str()
                .ok_or("missing constructor memo key")?,
        )?;
        return Ok(json!(true));
    }
    if method == "constructor_get" {
        if let Some(reason) = request["reason"].as_str() {
            eprintln!("constructor memo: {reason}");
            return Ok(json!({"bypass":true,"reason":reason}));
        }
        let key = match code::signature(db, request) {
            Ok(key) => key,
            Err(CoreError::Invalid(reason)) if reason.starts_with("constructor memo:") => {
                eprintln!("{reason}");
                return Ok(json!({"bypass":true,"reason":reason}));
            }
            Err(error) => return Err(error),
        };
        if !db.call_seen.borrow_mut().insert(key.clone()) {
            let reason = "repeated constructor call in the same build";
            eprintln!("constructor memo: {reason}");
            return Ok(json!({"bypass":true,"reason":reason}));
        }
        let saved: Option<Saved> = read!(db, tx, {
            tx.open_table(CALLS)
                .map_err(|e| CoreError::Storage(e.to_string()))?
                .get(key.as_str())
                .map_err(|e| CoreError::Storage(e.to_string()))?
                .map(|data| decode(data.value()))
                .transpose()
        })?;
        if let Some(saved) = saved {
            let mut ready = true;
            for cell in &saved.cells {
                ready &= db.cell_result(cell)?.is_some();
            }
            // Until native consumers read cells directly, a stale projection
            // is a conservative miss. Never bless it by changing readiness.
            for &id in &saved.objects {
                if db.invalidated(id)? {
                    ready = false;
                    if std::env::var_os("TYPEQL_STORAGE_TRACE").is_some() {
                        let row = read!(db, tx, {
                            tx.open_table(OBJECTS)
                                .map_err(|e| CoreError::Storage(e.to_string()))?
                                .get(id)
                                .map_err(|e| CoreError::Storage(e.to_string()))?
                                .map(|bytes| decode::<Record<Value>>(bytes.value()))
                                .transpose()
                        })?;
                        eprintln!(
                            "constructor memo miss: function={}, object={id}, row={}",
                            request["function_id"],
                            json!(row)
                        );
                    }
                    break;
                }
            }
            if ready {
                for cell in &saved.cells {
                    db.capture_cell(cell);
                }
                db.capture_objects(saved.objects);
                for binding in saved.names {
                    db.cell_bind(&binding.scope, &binding.name, &binding.value)?;
                }
                let namespaces = db
                    .cell_members(PROJECT_NAMESPACES)?
                    .into_iter()
                    .filter_map(|(_, binding)| binding.metadata["facade"].as_u64())
                    .collect::<Vec<_>>();
                return Ok(
                    json!({"key":key,"hit":true,"results":saved.results,"namespaces":namespaces,"handles":code::argument_handles(db,request)?}),
                );
            }
        }
        db.call_begin(&key);
        return Ok(json!({"key":key,"hit":false}));
    }
    if method != "constructor_put" {
        return Err("unknown constructor memo request".into());
    }
    let key = request["key"]
        .as_str()
        .ok_or("missing constructor memo key")?;
    let frame = db.call_cancel(key)?;
    for &id in &frame.objects {
        if let Some(facade::Definition::Namespace { members, .. }) =
            db.load::<_, facade::Definition>(Role::Definition, &id)?
        {
            for member in members.values() {
                if matches!(
                    db.load::<_, facade::Definition>(Role::Definition, member)?,
                    Some(facade::Definition::Function { .. })
                ) {
                    eprintln!("constructor memo: call exports a Lua closure");
                    return Ok(json!({"stored":false,"reason":"call exports a Lua closure"}));
                }
            }
        }
    }
    for cell in frame.cells.values() {
        if db.cell_result(cell)?.is_none() {
            return Ok(json!({"stored":false,"reason":"call contains rejected or unready cells"}));
        }
    }
    let results: Vec<u64> = serde_json::from_value(request["results"].clone())
        .map_err(|e| CoreError::Storage(format!("invalid constructor results: {e}")))?;
    fn temporary_output(db: &Store, id: u64, seen: &mut BTreeSet<u64>) -> Result<bool> {
        if crate::project_stores::temporary(id) {
            return Ok(true);
        }
        if !seen.insert(id) {
            return Ok(false);
        }
        if let Some(facade::Definition::Group { members }) = db.load(Role::Definition, &id)? {
            for member in members.values() {
                if temporary_output(db, *member, seen)? {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }
    for &id in &results {
        if temporary_output(db, id, &mut BTreeSet::new())? {
            eprintln!("constructor memo: call creates a temporary project");
            return Ok(json!({"stored":false,"reason":"call creates a temporary project"}));
        }
    }
    let saved = Saved {
        results,
        cells: frame.cells.into_values().collect(),
        names: frame
            .names
            .into_iter()
            .map(|((scope, name), value)| Binding { scope, name, value })
            .collect(),
        objects: frame.objects.into_iter().collect(),
    };
    let bytes = encode(&saved)?;
    db.write(|tx| {
        tx.open_table(CALLS)
            .map_err(|e| CoreError::Storage(e.to_string()))?
            .insert(key, bytes.as_slice())
            .map_err(|e| CoreError::Storage(e.to_string()))?;
        db.row_writes.set(db.row_writes.get() + 1);
        db.row_write_bytes
            .set(db.row_write_bytes.get() + bytes.len() as u64);
        db.changed.set(true);
        Ok(())
    })?;
    Ok(json!({"stored":true}))
}
