//! Mutable project directories are per-member rows, independent of the project body.
use super::*;
use serde_json::{json, Value};
pub(super) const OUTPUTS: MultimapTableDefinition<u64, (u64, &str)> =
    MultimapTableDefinition::new("projects.member_outputs");
pub(super) const MEMBERS: TableDefinition<(u64, &str), &[u8]> =
    TableDefinition::new("projects.members");
pub(super) fn evaluate(db: &Store, request: &Value) -> Result<Value> {
    let project = request["project"].as_u64().ok_or("missing project ID")?;
    let kind = request["kind"]
        .as_str()
        .ok_or("missing project member kind")?;
    if !matches!(
        kind,
        "models" | "materializations" | "namespaces" | "exports"
    ) {
        return Err("invalid project member kind".into());
    }
    let name = request["name"]
        .as_str()
        .ok_or("missing project member name")?;
    let key = format!("{kind}:{name}");
    let previous = read!(db, tx, {
        Ok(tx
            .open_table(MEMBERS)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            .get((project, key.as_str()))
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            .map(|r| decode::<Value>(r.value()))
            .transpose()?)
    })?;
    if request["method"] == "project_member_get" {
        return Ok(previous.unwrap_or(Value::Null));
    }
    let path = request["path"].as_str().unwrap_or("");
    if request["method"] == "project_member_reserve"
        && previous.as_ref().is_some_and(|old| {
            old["deleted"] != true
                && (request["replay"] != true
                    || old["path"] != path
                    || old["owner"]
                        .as_u64()
                        .zip(request["owner"].as_u64())
                        .is_some_and(|(a, b)| a != b))
        })
    {
        return Err(format!("duplicate TypeQL {kind} {name}").into());
    }
    let mut next = previous.unwrap_or_else(|| json!({"path":path}));
    if request["owner"].is_u64() {
        next["owner"] = request["owner"].clone();
    }
    if request["value"].is_u64() {
        next["value"] = request["value"].clone();
    }
    next["deleted"] = json!(false);
    let bytes = encode(&next)?;
    db.write(|tx| {
        let mut table = tx
            .open_table(MEMBERS)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        if !table
            .get((project, key.as_str()))
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            .is_some_and(|r| r.value() == bytes.as_slice())
        {
            table
                .insert((project, key.as_str()), bytes.as_slice())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            db.changed.set(true);
        }
        Ok(())
    })?;
    Ok(json!(true))
}
impl Store {
    pub(super) fn replace_project_members(&self, recipe: u64, members: &Value) -> Result<()> {
        let current = members
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| Some((v["project"].as_u64()?, v["key"].as_str()?.to_owned())))
            .collect::<BTreeSet<_>>();
        let previous = read!(self, tx, {
            tx.open_multimap_table(OUTPUTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get(recipe)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .map(|r| {
                    r.map(|r| (r.value().0, r.value().1.to_owned()))
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))
                })
                .collect::<Result<BTreeSet<_>>>()
        })?;
        for (project, key) in previous.difference(&current) {
            let old = self.write(|tx| {
                let mut table = tx
                    .open_table(MEMBERS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                let old = table
                    .get((*project, key.as_str()))
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .map(|r| decode::<Value>(r.value()))
                    .transpose()?;
                if let Some(mut tombstone) = old.clone() {
                    tombstone["deleted"] = json!(true);
                    table
                        .insert((*project, key.as_str()), encode(&tombstone)?.as_slice())
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                }
                tx.open_multimap_table(OUTPUTS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .remove(recipe, (*project, key.as_str()))
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                Ok(old)
            })?;
            // An export owns its binding, not the exported SDK value (which
            // may be shared, including a builtin). Recipes own native outputs.
            if let Some(id) = old
                .filter(|_| !key.starts_with("exports:"))
                .and_then(|v| v["value"].as_u64())
            {
                self.delete_object(id)?;
            }
            self.changed.set(true);
        }
        self.write(|tx| {
            let mut outputs = tx
                .open_multimap_table(OUTPUTS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            for (project, key) in current.difference(&previous) {
                outputs
                    .insert(recipe, (*project, key.as_str()))
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            }
            Ok(())
        })
    }
    pub(super) fn project_members(&self, project: u64, value: &mut Value) -> Result<()> {
        read!(self, tx, {
            for row in tx
                .open_table(MEMBERS)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .range((project, "")..=(project, "\u{10ffff}"))
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            {
                let (key, bytes) = row.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                let member: Value = decode(bytes.value())?;
                if let Some((kind, name)) = key.value().1.split_once(':') {
                    let kind = if kind == "exports" { "members" } else { kind };
                    if member["deleted"] == true {
                        if let Some(values) = value[kind].as_object_mut() {
                            values.remove(&format!("s:{name}"));
                        }
                    } else if member["value"].is_u64() {
                        value[kind][format!("s:{name}")] = member["value"].clone();
                    }
                }
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn removing_an_export_removes_the_binding_but_preserves_the_shared_value() {
        let db = Store::memory().unwrap();
        let value = db.allocate().unwrap();
        db.save(
            Role::Definition,
            &value,
            &json!({"kind":"Literal","value":1}),
        )
        .unwrap();
        evaluate(&db, &json!({"method":"project_member_reserve","project":900,"kind":"exports","name":"Value","path":"a.lua","owner":7})).unwrap();
        evaluate(&db, &json!({"method":"project_member_put","project":900,"kind":"exports","name":"Value","value":value})).unwrap();
        db.replace_project_members(7, &json!([{"project":900,"key":"exports:Value"}]))
            .unwrap();
        // Replaying the same owner is independent of presentation positions.
        evaluate(&db, &json!({"method":"project_member_reserve","project":900,"kind":"exports","name":"Value","path":"a.lua","owner":7,"replay":true})).unwrap();
        db.replace_project_members(7, &json!([])).unwrap();
        let mut namespace = json!({"members":{"s:Value":value}});
        db.project_members(900, &mut namespace).unwrap();
        assert_eq!(namespace["members"], json!({}));
        assert!(db
            .load::<_, Value>(Role::Definition, &value)
            .unwrap()
            .is_some());
    }
    #[test]
    fn member_updates_and_deletions_do_not_rewrite_the_project() {
        let db = Store::memory().unwrap();
        let value = db.allocate().unwrap();
        db.save(
            Role::Definition,
            &value,
            &json!({"kind":"Literal","value":1}),
        )
        .unwrap();
        db.evaluate(&json!({"method":"project_member_reserve","project":900,"kind":"models","name":"One","path":"a.lua","owner":7})).unwrap();
        assert!(db.evaluate(&json!({"method":"project_member_reserve","project":900,"kind":"models","name":"One","path":"b.lua","owner":8,"replay":true})).is_err());
        db.evaluate(&json!({"method":"project_member_put","project":900,"kind":"models","name":"One","path":"a.lua","value":value})).unwrap();
        db.replace_project_members(901, &json!([{"project":900,"key":"models:One"}]))
            .unwrap();
        let mut project = json!({"models":{},"materializations":{},"namespaces":{}});
        db.project_members(900, &mut project).unwrap();
        assert_eq!(project["models"]["s:One"], value);
        db.replace_project_members(901, &json!([])).unwrap();
        db.project_members(900, &mut project).unwrap();
        assert_eq!(project["models"], json!({}));
        assert!(
            decode::<Record<Value>>(
                &db.record_bytes(Role::Definition, &value)
                    .unwrap()
                    .unwrap()
                    .1
            )
            .unwrap()
            .deleted
        );
        db.evaluate(&json!({"method":"project_member_reserve","project":900,"kind":"models","name":"One","path":"a.lua","owner":7,"replay":true})).unwrap();
    }
}
