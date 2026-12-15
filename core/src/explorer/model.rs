//! Typed Explorer transport for a saved document and its graph.
use crate::{
    datum::Datum,
    read_model::{Applicability, MethodDescription},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use typeql_protocol::protocol::SavedAddress;
#[derive(Clone, Default, Deserialize, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Link {
    #[serde(default)]
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub semantic_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<LinkKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub named: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operator: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<Link>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub field_names: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub literal: Option<Datum>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub literal_base: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub definition: Option<Definition>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub exports: Vec<Export>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_aliases: Option<Vec<Export>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub type_alias: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub functions: Option<Vec<MethodDescription>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub common_functions: Option<Vec<MethodDescription>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved: Option<SavedAddress>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nullable: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invertible: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub applicability: Option<Applicability>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub type_id: Option<String>,
    #[serde(rename = "id", skip_serializing_if = "Option::is_none")]
    pub explicit_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access: Option<Vec<Datum>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Datum>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub identity_reference: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub member: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<EdgeStatus>,
    #[serde(skip)]
    pub edge_index: usize,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LinkKind {
    Atom,
    Function,
    Dimension,
    Metric,
    Fact,
    Literal,
    Product,
    Union,
    Intersection,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum EdgeStatus {
    Selected,
}

#[derive(Clone, Deserialize, Serialize, Debug)]
pub struct Definition {
    #[serde(serialize_with = "serialize_source_path")]
    pub path: String,
    pub line: usize,
}
impl From<crate::storage::DeclarationLocation> for Definition {
    fn from(location: crate::storage::DeclarationLocation) -> Self {
        Self {
            path: location.path,
            line: location.line as usize,
        }
    }
}
#[derive(Clone, Deserialize, Serialize, Debug)]
pub struct Export {
    pub namespace: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}
impl Export {
    pub fn identity(&self) -> String {
        self.path
            .clone()
            .unwrap_or_else(|| format!("{}.{}", self.namespace, self.name))
    }
}
impl Link {
    // As in saved_name_key, an address without a domain names an object.
    // Its aliases share semantic identity in namespace navigation. A metric
    // publication has an exact domain, and each imported name is a column.
    fn saved_metric_identity(&self) -> Option<String> {
        let address = self.saved.as_ref()?;
        let domain = address.domain.as_ref()?;
        (self.kind == Some(LinkKind::Metric)).then(|| {
            format!(
                "{}\0{}\0{}\0{}",
                address.namespace, address.name, domain, self.name
            )
        })
    }

    pub fn identity(&self) -> String {
        if let Some(key) = self.saved_metric_identity() {
            return key;
        }
        self.semantic_id
            .as_ref()
            .or(self.path.as_ref())
            .or(self.reference.as_ref())
            .unwrap_or(&self.name)
            .clone()
    }
    pub fn label(&self) -> &str {
        self.display_name.as_deref().unwrap_or(&self.name)
    }
}
#[derive(Clone, Default, Deserialize, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    pub id: String,
    #[serde(flatten)]
    pub link: Link,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub declarations: Vec<Link>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub component_ids: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub type_conflict: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub declaration_count: Option<usize>,
}
#[derive(Clone, Default, Deserialize, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Edge {
    pub id: String,
    pub source: String,
    pub target: String,
    #[serde(default)]
    pub file: String,
    #[serde(flatten)]
    pub link: Link,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub identity_reference: bool,
}
impl Edge {
    pub fn identity(&self) -> (String, String, String) {
        (
            self.source.clone(),
            self.target.clone(),
            self.link
                .saved_metric_identity()
                .unwrap_or_else(|| self.link.semantic_id.as_ref().unwrap_or(&self.id).clone()),
        )
    }
}
#[derive(Clone, Default, Deserialize, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Graph {
    #[serde(default)]
    pub nodes: Vec<Node>,
    #[serde(default)]
    pub edges: Vec<Edge>,
    #[serde(default)]
    pub type_edges: Vec<Edge>,
    #[serde(default)]
    pub namespaces: Vec<super::navigation::Space>,
    #[serde(default)]
    pub root: String,
}
#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum FormulaView {
    #[default]
    Compact,
    Expanded,
    Source,
}

#[derive(Clone, Deserialize, Serialize, Debug)]
pub struct PresentedFormula {
    pub code: String,
    pub language: String,
    pub dependencies: Vec<Link>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
}

#[derive(Clone, Deserialize, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SourceCode {
    #[serde(serialize_with = "serialize_source_path")]
    pub path: String,
    pub line: usize,
    pub focus_line: usize,
    pub code: String,
}

#[derive(Clone, Default, Deserialize, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Document {
    #[serde(flatten)]
    pub link: Link,
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub cell_formula: Option<crate::storage::CellFormula>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub formula: Option<PresentedFormula>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_code: Option<SourceCode>,
    #[serde(default)]
    pub types: Vec<Link>,
    #[serde(default)]
    pub type_label: String,
    #[serde(default)]
    pub metrics: Vec<Document>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub callables: Option<Vec<Document>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<Link>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub references: BTreeMap<String, Document>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub related: Option<BTreeMap<String, Vec<Related>>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_groups: Option<Vec<ScopeGroup>>,
}
#[derive(Clone, Deserialize, Serialize, Debug)]
pub struct Related {
    #[serde(flatten)]
    pub link: Link,
    #[serde(default)]
    pub metrics: Vec<Link>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nearest: Option<bool>,
}
#[derive(Clone, Deserialize, Serialize, Debug)]
pub struct ScopeGroup {
    pub key: String,
    pub title: String,
    pub metrics: Vec<Link>,
}
impl Document {
    pub fn result(&self) -> Link {
        if self.types.len() == 1 {
            self.types[0].clone()
        } else {
            Link {
                name: self.type_label.clone(),
                operator: Some("union".into()),
                parts: self.types.clone(),
                ..Link::default()
            }
        }
    }
    pub fn metric(&self) -> bool {
        self.link.kind == Some(LinkKind::Metric)
    }
}
fn serialize_source_path<S: serde::Serializer>(
    path: &str,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&source_path(path))
}
pub fn source_path(path: &str) -> String {
    relative_source_path(path, std::env::var("TYPEQL_ROOT").ok().as_deref())
}
fn relative_source_path(path: &str, root: Option<&str>) -> String {
    let path = path.replace('\\', "/");
    if let Some(root) = root {
        let root = root.replace('\\', "/");
        if let Some(relative) = path.strip_prefix(&format!("{}/", root.trim_end_matches('/'))) {
            return relative.to_owned();
        }
    }
    path.find("lua/")
        .map(|i| &path[i..])
        .unwrap_or(&path)
        .trim_start_matches("./")
        .into()
}
pub fn encode(value: &str) -> String {
    let mut s = String::new();
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            s.push(b as char)
        } else {
            s.push_str(&format!("%{b:02X}"))
        }
    }
    s
}
pub fn model_url(path: &str) -> String {
    format!("/m/{}?inspect=1", encode(path))
}

#[cfg(test)]
mod source_path_tests {
    use super::relative_source_path;
    #[test]
    fn paths_are_relative_to_the_project_regardless_of_source_folder() {
        assert_eq!(
            relative_source_path("/work/model/domain/base.lua", Some("/work/model")),
            "domain/base.lua"
        );
        assert_eq!(
            relative_source_path("C:\\work\\model\\domain\\base.lua", Some("C:\\work\\model")),
            "domain/base.lua"
        );
        assert_eq!(
            relative_source_path("/work/model-other/domain/base.lua", Some("/work/model")),
            "/work/model-other/domain/base.lua"
        );
        assert_eq!(
            relative_source_path("/work/model/lua/app/base.lua", Some("/work/model")),
            "lua/app/base.lua"
        );
    }
}
