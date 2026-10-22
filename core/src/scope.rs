//! Scope precedence is engine policy; Lua supplies lexical provenance only.
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Origin {
    Local,
    Outer,
    Import,
}
#[derive(Deserialize)]
struct Candidate {
    id: usize,
    identity: usize,
    origin: Origin,
    declaration_path: Option<String>,
    #[serde(default)]
    scope_depth: u32,
    #[serde(default)]
    selected_import: bool,
}
impl Candidate {
    fn provenance(&self, path: Option<&str>) -> (Origin, f64) {
        let origin = if path.is_some() && self.declaration_path.as_deref() != path {
            Origin::Import
        } else {
            self.origin
        };
        let rank = match origin {
            Origin::Import => 10.,
            Origin::Outer => 50. + self.scope_depth as f64 * 0.01,
            Origin::Local => 100. + self.scope_depth as f64 * 0.01,
        };
        (origin, rank)
    }
}
pub(crate) fn candidates(request: &Value) -> Result<Value, crate::CoreError> {
    let candidates: Vec<Candidate> = serde_json::from_value(request["candidates"].clone())
        .map_err(|e| crate::CoreError::Invalid(e.to_string()))?;
    let path = request["path"].as_str();
    let selected = request["selected_namespaces"] == true;
    let imported: HashSet<_> = candidates
        .iter()
        .filter(|c| c.selected_import)
        .map(|c| c.identity)
        .collect();
    let mut best: HashMap<usize, (usize, f64)> = HashMap::new();
    for c in &candidates {
        let (origin, rank) = c.provenance(path);
        if selected
            && (c.selected_import
                || imported.contains(&c.identity)
                || matches!(origin, Origin::Import))
        {
            continue;
        }
        let winner = best.entry(c.identity).or_insert((c.id, rank));
        if rank > winner.1 {
            *winner = (c.id, rank);
        }
    }
    Ok(Value::Array(candidates.iter().filter_map(|c| {
        let (origin,rank) = c.provenance(path);
        if (selected && c.selected_import) || best.get(&c.identity).is_some_and(|(id,_)| *id == c.id) {
            Some(json!({"id":c.id,"rank":rank,"origin":match origin {Origin::Local=>"local",Origin::Outer=>"outer",Origin::Import=>"import"}}))
        } else { None }
    }).collect()))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lexical_and_selected_import_precedence_are_determined_from_provenance() {
        let mut request = json!({"path":"model.lua","candidates":[
            {"id":1,"identity":1,"origin":"outer","declaration_path":"model.lua","scope_depth":2},
            {"id":2,"identity":1,"origin":"local","declaration_path":"model.lua","scope_depth":1},
            {"id":3,"identity":2,"origin":"local","declaration_path":"other.lua"},
            {"id":4,"identity":1,"origin":"import","declaration_path":"model.lua","selected_import":true}
        ]});
        let rows = candidates(&request).unwrap();
        assert_eq!(rows.as_array().unwrap().len(), 2);
        assert_eq!(rows[0]["id"], 2);
        assert_eq!(rows[1]["origin"], "import");
        request["selected_namespaces"] = json!(true);
        assert_eq!(
            candidates(&request).unwrap(),
            json!([{"id":4,"rank":10.0,"origin":"import"}])
        );
    }
}
