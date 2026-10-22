//! Per-scope dictionaries. Relationships and node descriptions occur once;
//! views contain row IDs, and later responses send only newly introduced rows.
use serde_json::{json, Value};
use std::collections::HashMap;
#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Dictionary {
    pub id: String,
    pub(super) rows: Vec<Value>,
    pub(super) index: HashMap<Vec<u8>, usize>,
    #[serde(skip)]
    pub(super) views: HashMap<String, Value>,
}
impl Dictionary {
    fn row(&mut self, value: Value) -> Result<Value, crate::CoreError> {
        let key = crate::storage::canonical_key(&value)?;
        let id = if let Some(id) = self.index.get(&key) {
            *id
        } else {
            let id = self.rows.len();
            self.rows.push(value);
            self.index.insert(key, id);
            id
        };
        Ok(json!(id))
    }
    fn list(&mut self, value: &mut Value) -> Result<(), crate::CoreError> {
        if let Some(rows) = value.as_array_mut() {
            for row in rows {
                *row = self.row(row.take())?;
            }
        }
        Ok(())
    }
    pub fn view(
        &mut self,
        key: &str,
        full: &Value,
        request: &Value,
    ) -> Result<Value, crate::CoreError> {
        if self.id.is_empty() {
            self.id = format!("rows:{}", crate::allocate()?);
        }
        let mut view = if let Some(view) = self.views.get(key) {
            view.clone()
        } else {
            let mut view = full.clone();
            for field in ["nodes", "edges", "choices", "connections", "containers"] {
                self.list(&mut view[field])?;
            }
            for group in view["groups"].as_array_mut().into_iter().flatten() {
                self.list(&mut group["metrics"])?;
            }
            for preview in view["namespaceMetrics"]
                .as_object_mut()
                .into_iter()
                .flat_map(|m| m.values_mut())
            {
                self.list(&mut preview["visible"])?;
                self.list(&mut preview["additions"])?;
            }
            if self.views.len() >= 64 {
                self.views.clear();
            }
            self.views.insert(key.into(), view.clone());
            view
        };
        let offset = if request["dictionaryId"] == self.id {
            request["knownRows"]
                .as_u64()
                .filter(|n| *n <= self.rows.len() as u64)
                .unwrap_or(0) as usize
        } else {
            0
        };
        view["dictionary"] =
            json!({"id":self.id,"offset":offset,"rows":self.rows[offset..],"size":self.rows.len()});
        Ok(view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_views_share_rows_and_lost_dictionary_recovers() {
        let edge = json!({"id":"email","name":"email","source":"a","target":"b","file":"model.lua","description":"long description"});
        let node = json!({"id":"a","name":"A"});
        let full = json!({"nodes":[node],"edges":[edge],"choices":[node],"connections":[edge],"containers":[],"groups":[{"id":"ab","metrics":[edge]}],"namespaceMetrics":{"core":{"visible":[edge],"additions":[edge]}}});
        let mut dictionary = Dictionary::default();
        let first = dictionary.view("one", &full, &json!({})).unwrap();
        assert_eq!(first["dictionary"]["rows"].as_array().unwrap().len(), 2);
        assert_eq!(first["edges"][0], first["connections"][0]);
        assert_eq!(first["edges"][0], first["groups"][0]["metrics"][0]);
        let known = json!({"dictionaryId":first["dictionary"]["id"],"knownRows":2});
        assert!(
            dictionary.view("one", &full, &known).unwrap()["dictionary"]["rows"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        let mut changed = full.clone();
        changed["edges"][0]["description"] = json!("changed");
        let delta = dictionary.view("two", &changed, &known).unwrap();
        assert_eq!(delta["dictionary"]["offset"], 2);
        assert_eq!(delta["dictionary"]["size"], 3);
        let recovered = dictionary
            .view(
                "two",
                &changed,
                &json!({"dictionaryId":"lost","knownRows":2}),
            )
            .unwrap();
        assert_eq!(recovered["dictionary"]["offset"], 0);
        assert_eq!(recovered["dictionary"]["size"], 3);
    }
}
