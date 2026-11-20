use super::{
    model::{Document, Edge, Graph, Link, Node},
    navigation::{Members, Space},
    views::Options,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};

#[derive(Deserialize, Serialize)]
#[serde(
    tag = "method",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ExplorerRead {
    Resource {
        order: Option<Vec<String>>,
        known_version: Option<String>,
        known_navigation: Option<String>,
    },
    Navigation {
        order: Vec<String>,
    },
    Resolve {
        nodes: Vec<Node>,
        order: Option<Vec<String>>,
        #[serde(default)]
        disabled: HashSet<String>,
        link: Link,
        #[serde(default)]
        all_declarations: bool,
    },
    Drawing {
        graph: Graph,
        order: Option<Vec<String>>,
        options: Options,
    },
    NamespaceMetrics {
        graph: Graph,
        options: Options,
        names: Vec<String>,
    },
    NamespaceVisibility {
        namespaces: Vec<Space>,
        enabled: Vec<String>,
    },
    NamespaceTree {
        namespace: Space,
        #[serde(default)]
        visible: Members,
        graph_metrics: Option<BTreeSet<String>>,
        #[serde(default)]
        query: String,
    },
    Names {
        items: Vec<Link>,
        order: Vec<String>,
    },
    Missing {
        nodes: Vec<Node>,
        edges: Vec<Edge>,
        enabled: Vec<String>,
        available: Vec<String>,
    },
    FixtureView {
        document: Document,
        graph: Graph,
        options: Options,
        #[serde(default)]
        object_url: String,
        reference: Option<String>,
        document_url: Option<String>,
        known_scope: Option<String>,
    },
}

