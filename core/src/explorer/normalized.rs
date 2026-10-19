//! Explorer plans are small object rows. Collections are ordered member rows;
//! a ready view reads its own members, not the workspace or other sessions.
use super::*;
use crate::storage::{Codec, Role, Store as Database};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::rc::Rc;

type Id = u64;
type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct Root {
    signature: String,
    version: String,
    graph: Option<Id>,
    pending: Option<(String, Id)>,
    sessions: BTreeMap<String, Id>,
}
#[derive(Clone, Serialize, Deserialize)]
struct List {
    count: usize,
}
#[derive(Clone, Serialize, Deserialize)]
struct Member {
    owner: Id,
    position: usize,
    target: Id,
    dictionary: Option<usize>,
}
#[derive(Clone, Serialize, Deserialize)]
struct SavedGraph {
    metadata: Graph,
    nodes: Id,
    edges: Id,
    type_edges: Id,
    namespaces: Id,
}
#[derive(Clone, Serialize, Deserialize)]
struct SavedDocument {
    metadata: Document,
    types: Id,
    metrics: Id,
    callables: Option<Id>,
    source: Option<Id>,
    references: BTreeMap<String, Id>,
    related: Option<BTreeMap<String, Id>>,
    scope_groups: Option<Id>,
}
#[derive(Clone, Serialize, Deserialize)]
struct SavedRelated {
    link: Link,
    nearest: Option<bool>,
    extra: BTreeMap<String, Value>,
    metrics: Id,
}
#[derive(Clone, Serialize, Deserialize)]
struct SavedScopeGroup {
    key: String,
    title: String,
    metrics: Id,
}
#[derive(Clone, Default, Serialize, Deserialize)]
struct SavedSession {
    document: Id,
    graph: Id,
    scopes: BTreeMap<String, Id>,
    views: BTreeMap<String, Id>,
    dictionaries: BTreeMap<String, Id>,
}
#[derive(Clone, Serialize, Deserialize)]
struct SavedResolution {
    known: bool,
    conflict: bool,
    candidates: Id,
}
#[derive(Clone, Serialize, Deserialize)]
struct SavedScope {
    id: String,
    document: Id,
    resolutions: BTreeMap<String, SavedResolution>,
    declarations: BTreeMap<String, Id>,
    identities: BTreeMap<String, String>,
    navigation: Id,
    navigation_id: String,
}
#[derive(Clone, Serialize, Deserialize)]
struct SavedGroup {
    id: String,
    source: String,
    target: String,
    metrics: Id,
}
#[derive(Clone, Serialize, Deserialize)]
struct SavedView {
    metadata: views::View,
    options: views::Options,
    scope: Id,
    scope_key: String,
    navigation_id: String,
    dictionary: Option<Id>,
    nodes: Id,
    edges: Id,
    groups: Id,
    choices: Id,
    connections: Id,
    containers: Id,
    namespace_metrics: BTreeMap<String, (Id, Id)>,
}
#[derive(Clone, Serialize, Deserialize)]
struct SavedDictionary {
    id: String,
    rows: Id,
}
#[derive(Clone, Serialize, Deserialize)]
struct SavedRegistration {
    dimensions: Id,
    declarations: Id,
    aliases: BTreeMap<String, String>,
    namespaces: Id,
}

/// All variants are derived Plan objects in the existing objects table.
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "plan_kind", content = "fields")]
enum Part {
    Collection(List),
    Member(Member),
    Graph(SavedGraph),
    Document(SavedDocument),
    Related(SavedRelated),
    ScopeGroup(SavedScopeGroup),
    Session(SavedSession),
    Node(Node),
    Edge(Edge),
    Link(Link),
    Namespace(Value),
    Scope(SavedScope),
    View(SavedView),
    Group(SavedGroup),
    Dictionary(SavedDictionary),
    Navigation(navigation::Navigation),
    Registration(SavedRegistration),
    Dimension(Dimension),
    Declaration(Declaration),
}
struct Repository<'a> {
    db: &'a Database,
    rows: std::cell::RefCell<HashMap<Id, Rc<Part>>>,
}
impl<'a> Repository<'a> {
    fn new(db: &'a Database) -> Self {
        Self {
            db,
            rows: Default::default(),
        }
    }
    fn row(&self, id: Id) -> Result<Rc<Part>> {
        if let Some(row) = self.rows.borrow().get(&id) {
            return Ok(row.clone());
        }
        let row: Rc<Part> = Rc::new(
            self.db
                .load(Role::ExplorerPart, &id)?
                .ok_or_else(|| format!("missing explorer object {id}"))?,
        );
        self.rows.borrow_mut().insert(id, row.clone());
        Ok(row)
    }
    fn put(&self, row: Part) -> Result<Id> {
        self.db.intern(Role::ExplorerPart, &row)
    }
    fn member_key(owner: Id, position: usize) -> String {
        format!("explorer-member:{owner}:{position}")
    }
    fn members(&self, list: Id) -> Result<Vec<Member>> {
        let row = self.row(list)?;
        let Part::Collection(header) = row.as_ref() else {
            return Err("expected explorer collection".into());
        };
        (0..header.count)
            .map(|position| {
                let id = self
                    .db
                    .find_selected_id(Role::ExplorerPart, &Self::member_key(list, position))?
                    .ok_or("missing explorer member")?;
                let row = self.row(id)?;
                let Part::Member(member) = row.as_ref() else {
                    return Err("expected explorer member".into());
                };
                if member.owner != list || member.position != position {
                    return Err("explorer member identity mismatch".into());
                }
                Ok(member.clone())
            })
            .collect()
    }
    fn list(&self, values: Vec<(Id, Option<usize>)>) -> Result<Id> {
        let id = self.db.allocate()?;
        self.append(id, 0, values)?;
        Ok(id)
    }
    fn append(&self, id: Id, offset: usize, values: Vec<(Id, Option<usize>)>) -> Result<()> {
        let count = offset + values.len();
        for (i, (target, dictionary)) in values.into_iter().enumerate() {
            let position = offset + i;
            let member = self
                .db
                .selected_id(Role::ExplorerPart, &Self::member_key(id, position))?;
            self.db.save(
                Role::ExplorerPart,
                &member,
                &Part::Member(Member {
                    owner: id,
                    position,
                    target,
                    dictionary,
                }),
            )?;
        }
        self.db
            .save(Role::ExplorerPart, &id, &Part::Collection(List { count }))
    }
    fn dictionary_number(
        dictionary: Option<&transport::Dictionary>,
        value: &Value,
    ) -> Option<usize> {
        dictionary.and_then(|d| {
            d.index
                .get(&crate::storage::canonical_key(value).ok()?)
                .copied()
        })
    }
    fn nodes(&self, nodes: &[Node], d: Option<&transport::Dictionary>) -> Result<Id> {
        self.list(
            nodes
                .iter()
                .map(|v| {
                    Ok((
                        self.put(Part::Node(v.clone()))?,
                        Self::dictionary_number(d, &json!(v)),
                    ))
                })
                .collect::<Result<_>>()?,
        )
    }
    fn edges(&self, edges: &[Edge], d: Option<&transport::Dictionary>) -> Result<Id> {
        self.list(
            edges
                .iter()
                .map(|v| {
                    Ok((
                        self.put(Part::Edge(v.clone()))?,
                        Self::dictionary_number(d, &json!(v)),
                    ))
                })
                .collect::<Result<_>>()?,
        )
    }
    fn links(&self, links: &[Link]) -> Result<Id> {
        self.list(
            links
                .iter()
                .map(|v| Ok((self.put(Part::Link(v.clone()))?, None)))
                .collect::<Result<_>>()?,
        )
    }
    fn namespaces(&self, ns: &[Value]) -> Result<Id> {
        self.list(
            ns.iter()
                .map(|v| Ok((self.put(Part::Namespace(v.clone()))?, None)))
                .collect::<Result<_>>()?,
        )
    }
    fn read_nodes(&self, id: Id) -> Result<Vec<Node>> {
        self.members(id)?
            .into_iter()
            .map(|m| match self.row(m.target)?.as_ref() {
                Part::Node(v) => Ok(v.clone()),
                _ => Err("expected graph node".into()),
            })
            .collect()
    }
    fn read_edges(&self, id: Id) -> Result<Vec<Edge>> {
        self.members(id)?
            .into_iter()
            .map(|m| match self.row(m.target)?.as_ref() {
                Part::Edge(v) => Ok(v.clone()),
                _ => Err("expected graph edge".into()),
            })
            .collect()
    }
    fn read_links(&self, id: Id) -> Result<Vec<Link>> {
        self.members(id)?
            .into_iter()
            .map(|m| match self.row(m.target)?.as_ref() {
                Part::Link(v) => Ok(v.clone()),
                _ => Err("expected display link".into()),
            })
            .collect()
    }
    fn read_namespaces(&self, id: Id) -> Result<Vec<Value>> {
        self.members(id)?
            .into_iter()
            .map(|m| match self.row(m.target)?.as_ref() {
                Part::Namespace(v) => Ok(v.clone()),
                _ => Err("expected namespace metadata".into()),
            })
            .collect()
    }
    fn graph(&self, graph: &Graph) -> Result<Id> {
        let mut metadata = graph.clone();
        metadata.nodes.clear();
        metadata.edges.clear();
        metadata.type_edges.clear();
        metadata.namespaces.clear();
        self.put(Part::Graph(SavedGraph {
            metadata,
            nodes: self.nodes(&graph.nodes, None)?,
            edges: self.edges(&graph.edges, None)?,
            type_edges: self.edges(&graph.type_edges, None)?,
            namespaces: self.namespaces(&graph.namespaces)?,
        }))
    }
    fn read_graph(&self, id: Id, namespaces_only: bool) -> Result<Graph> {
        let row = self.row(id)?;
        let Part::Graph(v) = row.as_ref() else {
            return Err("expected explorer graph".into());
        };
        let mut graph = v.metadata.clone();
        graph.namespaces = self.read_namespaces(v.namespaces)?;
        if !namespaces_only {
            graph.nodes = self.read_nodes(v.nodes)?;
            graph.edges = self.read_edges(v.edges)?;
            graph.type_edges = self.read_edges(v.type_edges)?;
        }
        Ok(graph)
    }
    fn document(&self, document: &Document) -> Result<Id> {
        let mut metadata = document.clone();
        metadata.types.clear();
        metadata.metrics.clear();
        metadata.callables = None;
        metadata.source = None;
        metadata.references.clear();
        metadata.related = None;
        metadata.scope_groups = None;
        let docs = |values: &[Document]| {
            self.list(
                values
                    .iter()
                    .map(|d| Ok((self.document(d)?, None)))
                    .collect::<Result<_>>()?,
            )
        };
        let references = document
            .references
            .iter()
            .map(|(k, v)| Ok((k.clone(), self.document(v)?)))
            .collect::<Result<_>>()?;
        let related = document
            .related
            .as_ref()
            .map(|groups| {
                groups
                    .iter()
                    .map(|(key, values)| {
                        let items = values
                            .iter()
                            .map(|value| {
                                Ok((
                                    self.put(Part::Related(SavedRelated {
                                        link: value.link.clone(),
                                        nearest: value.nearest,
                                        extra: value.extra.clone(),
                                        metrics: self.links(&value.metrics)?,
                                    }))?,
                                    None,
                                ))
                            })
                            .collect::<Result<_>>()?;
                        Ok((key.clone(), self.list(items)?))
                    })
                    .collect::<Result<BTreeMap<_, _>>>()
            })
            .transpose()?;
        let scope_groups = document
            .scope_groups
            .as_ref()
            .map(|groups| {
                self.list(
                    groups
                        .iter()
                        .map(|g| {
                            Ok((
                                self.put(Part::ScopeGroup(SavedScopeGroup {
                                    key: g.key.clone(),
                                    title: g.title.clone(),
                                    metrics: self.links(&g.metrics)?,
                                }))?,
                                None,
                            ))
                        })
                        .collect::<Result<_>>()?,
                )
            })
            .transpose()?;
        self.put(Part::Document(SavedDocument {
            metadata,
            types: self.links(&document.types)?,
            metrics: docs(&document.metrics)?,
            callables: document.callables.as_ref().map(|ds| docs(ds)).transpose()?,
            source: document
                .source
                .as_ref()
                .map(|l| self.put(Part::Link(l.clone())))
                .transpose()?,
            references,
            related,
            scope_groups,
        }))
    }
    fn read_document(&self, id: Id) -> Result<Document> {
        let row = self.row(id)?;
        let Part::Document(v) = row.as_ref() else {
            return Err("expected explorer document".into());
        };
        let mut doc = v.metadata.clone();
        doc.types = self.read_links(v.types)?;
        let docs = |id| {
            self.members(id)?
                .into_iter()
                .map(|m| self.read_document(m.target))
                .collect::<Result<Vec<_>>>()
        };
        doc.metrics = docs(v.metrics)?;
        doc.callables = v.callables.map(docs).transpose()?;
        doc.source = v
            .source
            .map(|id| -> Result<Link> {
                match self.row(id)?.as_ref() {
                    Part::Link(l) => Ok(l.clone()),
                    _ => Err("expected source link".into()),
                }
            })
            .transpose()?;
        doc.references = v
            .references
            .iter()
            .map(|(k, id)| Ok((k.clone(), self.read_document(*id)?)))
            .collect::<Result<_>>()?;
        doc.related = v
            .related
            .as_ref()
            .map(|groups| {
                groups
                    .iter()
                    .map(|(key, list)| {
                        let values = self
                            .members(*list)?
                            .into_iter()
                            .map(|m| {
                                let row = self.row(m.target)?;
                                let Part::Related(r) = row.as_ref() else {
                                    return Err("expected related type".into());
                                };
                                Ok(Related {
                                    link: r.link.clone(),
                                    nearest: r.nearest,
                                    extra: r.extra.clone(),
                                    metrics: self.read_links(r.metrics)?,
                                })
                            })
                            .collect::<Result<_>>()?;
                        Ok((key.clone(), values))
                    })
                    .collect::<Result<_>>()
            })
            .transpose()?;
        doc.scope_groups = v
            .scope_groups
            .map(|list| {
                self.members(list)?
                    .into_iter()
                    .map(|m| {
                        let row = self.row(m.target)?;
                        let Part::ScopeGroup(g) = row.as_ref() else {
                            return Err("expected scope group".into());
                        };
                        Ok(ScopeGroup {
                            key: g.key.clone(),
                            title: g.title.clone(),
                            metrics: self.read_links(g.metrics)?,
                        })
                    })
                    .collect::<Result<_>>()
            })
            .transpose()?;
        Ok(doc)
    }
    fn registration(&self, data: &Registration) -> Result<Id> {
        let dimensions = self.list(
            data.dimensions
                .iter()
                .map(|v| Ok((self.put(Part::Dimension(v.clone()))?, None)))
                .collect::<Result<_>>()?,
        )?;
        let declarations = self.list(
            data.declarations
                .iter()
                .map(|v| Ok((self.put(Part::Declaration(v.clone()))?, None)))
                .collect::<Result<_>>()?,
        )?;
        self.put(Part::Registration(SavedRegistration {
            dimensions,
            declarations,
            aliases: data
                .aliases
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            namespaces: self.namespaces(&data.namespaces)?,
        }))
    }
    fn read_registration(&self, id: Id) -> Result<Registration> {
        let row = self.row(id)?;
        let Part::Registration(r) = row.as_ref() else {
            return Err("expected explorer registration".into());
        };
        let dimensions = self
            .members(r.dimensions)?
            .into_iter()
            .map(|m| match self.row(m.target)?.as_ref() {
                Part::Dimension(v) => Ok(v.clone()),
                _ => Err("expected dimension registration".into()),
            })
            .collect::<Result<_>>()?;
        let declarations = self
            .members(r.declarations)?
            .into_iter()
            .map(|m| match self.row(m.target)?.as_ref() {
                Part::Declaration(v) => Ok(v.clone()),
                _ => Err("expected declaration registration".into()),
            })
            .collect::<Result<_>>()?;
        Ok(Registration {
            dimensions,
            declarations,
            aliases: r
                .aliases
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            namespaces: self.read_namespaces(r.namespaces)?,
        })
    }
    fn dictionary(&self, dictionary: &transport::Dictionary, previous: Option<Id>) -> Result<Id> {
        let old = previous.map(|id| self.row(id)).transpose()?;
        let old = old.as_deref().and_then(|r| match r {
            Part::Dictionary(d) if d.id == dictionary.id => Some(d),
            _ => None,
        });
        let (rows, offset) = if let Some(old) = old {
            let header = self.row(old.rows)?;
            let Part::Collection(list) = header.as_ref() else {
                return Err("expected dictionary rows".into());
            };
            if list.count > dictionary.rows.len() {
                return Err("dictionary rows cannot shrink".into());
            }
            (old.rows, list.count)
        } else {
            (self.db.allocate()?, 0)
        };
        if old.is_none() || offset < dictionary.rows.len() {
            let values = dictionary.rows[offset..]
                .iter()
                .map(|v| {
                    let part = if v.get("source").is_some() && v.get("target").is_some() {
                        Part::Edge(parse(v)?)
                    } else {
                        Part::Node(parse(v)?)
                    };
                    Ok((self.put(part)?, None))
                })
                .collect::<Result<_>>()?;
            self.append(rows, offset, values)?;
        }
        if let Some(id) = previous.filter(|_| old.is_some()) {
            return Ok(id);
        }
        self.put(Part::Dictionary(SavedDictionary {
            id: dictionary.id.clone(),
            rows,
        }))
    }
    fn read_dictionary(&self, id: Id) -> Result<transport::Dictionary> {
        let row = self.row(id)?;
        let Part::Dictionary(d) = row.as_ref() else {
            return Err("expected transport dictionary".into());
        };
        let rows = self.render_list(d.rows, false)?;
        let index = rows
            .iter()
            .enumerate()
            .map(|(i, v)| Ok((crate::storage::canonical_key(v)?, i)))
            .collect::<Result<_>>()?;
        Ok(transport::Dictionary {
            id: d.id.clone(),
            rows,
            index,
            views: HashMap::new(),
        })
    }
    fn scope(&self, scope: &views::Scoped, version: &str, order: &[String]) -> Result<Id> {
        let resolutions = scope
            .visibility
            .resolutions
            .iter()
            .map(|(k, v)| {
                Ok((
                    k.clone(),
                    SavedResolution {
                        known: v.known,
                        conflict: v.conflict,
                        candidates: self.links(&v.candidates)?,
                    },
                ))
            })
            .collect::<Result<_>>()?;
        let declarations = scope
            .visibility
            .declarations
            .iter()
            .map(|(k, v)| Ok((k.clone(), self.links(v)?)))
            .collect::<Result<_>>()?;
        self.put(Part::Scope(SavedScope {
            id: scope.id.clone(),
            document: self.document(&scope.document)?,
            resolutions,
            declarations,
            identities: scope
                .visibility
                .identities
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            navigation: self.put(Part::Navigation(scope.navigation.as_ref().clone()))?,
            navigation_id: format!("{}:{}", version, key(&json!(order))),
        }))
    }
    fn view(
        &self,
        view: &views::View,
        options: &views::Options,
        scope: Id,
        dictionary: Option<(Id, &transport::Dictionary)>,
    ) -> Result<Id> {
        let d = dictionary.map(|(_, d)| d);
        let groups = self.list(
            view.drawing
                .groups
                .iter()
                .map(|g| {
                    Ok((
                        self.put(Part::Group(SavedGroup {
                            id: g.id.clone(),
                            source: g.source.clone(),
                            target: g.target.clone(),
                            metrics: self.edges(&g.metrics, d)?,
                        }))?,
                        None,
                    ))
                })
                .collect::<Result<_>>()?,
        )?;
        let namespace_metrics = view
            .namespace_metrics
            .iter()
            .map(|(key, v)| {
                Ok((
                    key.clone(),
                    (self.edges(&v.visible, d)?, self.edges(&v.additions, d)?),
                ))
            })
            .collect::<Result<_>>()?;
        let mut metadata = view.clone();
        metadata.drawing.nodes.clear();
        metadata.drawing.edges.clear();
        metadata.drawing.groups.clear();
        metadata.choices.clear();
        metadata.connections.clear();
        metadata.containers.clear();
        metadata.namespace_metrics.clear();
        let scope_row = self.row(scope)?;
        let Part::Scope(saved_scope) = scope_row.as_ref() else {
            return Err("expected view scope".into());
        };
        self.put(Part::View(SavedView {
            metadata,
            options: options.clone(),
            scope,
            scope_key: saved_scope.id.clone(),
            navigation_id: saved_scope.navigation_id.clone(),
            dictionary: dictionary.map(|(id, _)| id),
            nodes: self.nodes(&view.drawing.nodes, d)?,
            edges: self.edges(&view.drawing.edges, d)?,
            groups,
            choices: self.nodes(&view.choices, d)?,
            connections: self.edges(&view.connections, d)?,
            containers: self.nodes(&view.containers, d)?,
            namespace_metrics,
        }))
    }
    fn render(&self, id: Id, compact: bool) -> Result<Value> {
        Ok(match self.row(id)?.as_ref() {
            Part::Node(v) => json!(v),
            Part::Edge(v) => json!(v),
            Part::Link(v) => json!(v),
            Part::Group(g) => {
                json!({"id":g.id,"source":g.source,"target":g.target,"metrics":self.render_list(g.metrics,compact)?})
            }
            _ => return Err("expected explorer display item".into()),
        })
    }
    fn render_list(&self, id: Id, compact: bool) -> Result<Vec<Value>> {
        self.members(id)?
            .into_iter()
            .map(|m| {
                if compact {
                    m.dictionary
                        .map(|n| json!(n))
                        .ok_or("view needs a transport dictionary".into())
                } else {
                    self.render(m.target, false)
                }
            })
            .collect()
    }
    fn scope_payload(&self, id: Id, compact: bool) -> Result<Value> {
        let row = self.row(id)?;
        let Part::Scope(s) = row.as_ref() else {
            return Err("expected explorer scope".into());
        };
        let resolutions=s.resolutions.iter().map(|(k,v)|Ok((k.clone(),json!({"known":v.known,"conflict":v.conflict,"candidates":self.read_links(v.candidates)?})))).collect::<Result<serde_json::Map<_,_>>>()?;
        let declarations = s
            .declarations
            .iter()
            .map(|(k, id)| Ok((k.clone(), json!(self.read_links(*id)?))))
            .collect::<Result<serde_json::Map<_, _>>>()?;
        let mut payload = json!({"id":s.id,"document":self.read_document(s.document)?,"resolutions":resolutions,"declarations":declarations,"identities":s.identities});
        if !compact {
            let row = self.row(s.navigation)?;
            let Part::Navigation(n) = row.as_ref() else {
                return Err("expected navigation".into());
            };
            payload["navigation"] = n.payload();
        }
        Ok(payload)
    }
    fn view_payload(&self, id: Id, request: &Value, version: &str) -> Result<Option<Value>> {
        let row = self.row(id)?;
        let Part::View(v) = row.as_ref() else {
            return Err("expected explorer view".into());
        };
        let options: views::Options = parse(&request["options"])?;
        options.validate()?;
        if crate::storage::canonical_key(&options)? != crate::storage::canonical_key(&v.options)? {
            return Ok(None);
        }
        let compact = request["compact"] == true;
        if compact && v.dictionary.is_none() {
            return Ok(None);
        }
        let mut payload = json!(v.metadata);
        payload["nodes"] = json!(self.render_list(v.nodes, compact)?);
        payload["edges"] = json!(self.render_list(v.edges, compact)?);
        payload["groups"] = json!(self
            .members(v.groups)?
            .into_iter()
            .map(|m| self.render(m.target, compact))
            .collect::<Result<Vec<_>>>()?);
        for (field, list) in [
            ("choices", v.choices),
            ("connections", v.connections),
            ("containers", v.containers),
        ] {
            payload[field] = json!(self.render_list(list, compact)?);
        }
        payload["namespaceMetrics"]=json!(v.namespace_metrics.iter().map(|(k,(a,b))|Ok((k.clone(),json!({"visible":self.render_list(*a,compact)?,"additions":self.render_list(*b,compact)?})))).collect::<Result<BTreeMap<_,_>>>()?);
        payload["version"] = json!(version);
        payload["scopeId"] = json!(v.scope_key);
        if request["knownScope"] != v.scope_key {
            payload["scope"] = self.scope_payload(v.scope, compact)?;
        }
        if compact {
            let dictionary = self.row(v.dictionary.unwrap())?;
            let Part::Dictionary(d) = dictionary.as_ref() else {
                return Err("expected dictionary".into());
            };
            let header = self.row(d.rows)?;
            let Part::Collection(list) = header.as_ref() else {
                return Err("expected dictionary rows".into());
            };
            let offset = if request["dictionaryId"] == d.id {
                request["knownRows"]
                    .as_u64()
                    .filter(|n| *n <= list.count as u64)
                    .unwrap_or(0) as usize
            } else {
                0
            };
            let mut delta = Vec::with_capacity(list.count - offset);
            for position in offset..list.count {
                let id = self
                    .db
                    .find_selected_id(Role::ExplorerPart, &Self::member_key(d.rows, position))?
                    .ok_or("missing dictionary item")?;
                let row = self.row(id)?;
                let Part::Member(m) = row.as_ref() else {
                    return Err("expected dictionary member".into());
                };
                delta.push(self.render(m.target, false)?);
            }
            payload["dictionary"] =
                json!({"id":d.id,"offset":offset,"size":list.count,"rows":delta});
            payload["navigationId"] = json!(v.navigation_id);
        }
        Ok(Some(payload))
    }
    fn save_session(&self, session: &Session, previous: Option<Id>, version: &str) -> Result<Id> {
        let old = previous.map(|id| self.row(id)).transpose()?;
        let old = old.as_deref().and_then(|r| match r {
            Part::Session(s) => Some(s.clone()),
            _ => None,
        });
        let mut saved = if let Some(old) = old {
            old
        } else {
            SavedSession {
                document: self.document(&session.document)?,
                graph: self.graph(&session.graph)?,
                ..Default::default()
            }
        };
        for (key, dictionary) in &session.dictionaries {
            saved.dictionaries.insert(
                key.clone(),
                self.dictionary(dictionary, saved.dictionaries.get(key).copied())?,
            );
        }
        for (key, scope) in &session.scopes {
            if !saved.scopes.contains_key(key) {
                let order = session
                    .view_inputs
                    .values()
                    .find(|o| super::key(&json!([o.order, o.disabled])) == *key)
                    .and_then(|o| o.order.as_deref())
                    .unwrap_or(&[]);
                saved
                    .scopes
                    .insert(key.clone(), self.scope(scope, version, order)?);
            }
        }
        for (key, view) in &session.views {
            let options = session
                .view_inputs
                .get(key)
                .ok_or("missing view parameters")?;
            let scope_key = super::key(&json!([options.order, options.disabled]));
            let scope = *saved.scopes.get(&scope_key).ok_or("missing view scope")?;
            let dictionary = session
                .dictionaries
                .get(&scope_key)
                .and_then(|d| saved.dictionaries.get(&scope_key).map(|id| (*id, d)));
            saved
                .views
                .insert(key.clone(), self.view(view, options, scope, dictionary)?);
        }
        if saved.views.len() > 64 {
            saved.views.retain(|key, _| session.views.contains_key(key));
        }
        if saved.scopes.len() > 16 {
            saved
                .scopes
                .retain(|key, _| session.scopes.contains_key(key));
            saved
                .dictionaries
                .retain(|key, _| session.dictionaries.contains_key(key));
        }
        self.put(Part::Session(saved))
    }
    fn read_session(&self, id: Id) -> Result<Session> {
        let row = self.row(id)?;
        let Part::Session(s) = row.as_ref() else {
            return Err("expected explorer session".into());
        };
        let dictionaries = s
            .dictionaries
            .iter()
            .map(|(k, id)| Ok((k.clone(), self.read_dictionary(*id)?)))
            .collect::<Result<_>>()?;
        Ok(Session {
            document: self.read_document(s.document)?,
            graph: self.read_graph(s.graph, false)?,
            scopes: HashMap::new(),
            views: HashMap::new(),
            view_inputs: HashMap::new(),
            dictionaries,
        })
    }
}

impl Codec for Part {
    type Body = Self;
    fn stored(&self, _: &Database, _: Role, _: &[u8]) -> Result<Self> {
        Ok(self.clone())
    }
    fn restored(b: Self, _: &Database, _: Role, _: u64, _: &[u8]) -> Result<Self> {
        Ok(b)
    }
    fn dependencies(&self, db: &Database, _: Role, key: &[u8]) -> Result<Vec<Id>> {
        let mut ids = Vec::new();
        match self {
            Self::Collection(list) => {
                let owner: Id = rmp_serde::from_slice(key).map_err(|e| e.to_string())?;
                for i in 0..list.count {
                    ids.extend(
                        db.find_selected_id(Role::ExplorerPart, &Repository::member_key(owner, i))?,
                    );
                }
            }
            Self::Member(m) => ids.push(m.target),
            Self::Graph(g) => ids.extend([g.nodes, g.edges, g.type_edges, g.namespaces]),
            Self::Document(d) => {
                ids.extend([d.types, d.metrics]);
                ids.extend(d.callables);
                ids.extend(d.source);
                ids.extend(d.references.values().copied());
                ids.extend(d.scope_groups);
                if let Some(r) = &d.related {
                    ids.extend(r.values().copied());
                }
            }
            Self::Related(r) => ids.push(r.metrics),
            Self::ScopeGroup(g) => ids.push(g.metrics),
            Self::Session(s) => {
                ids.extend([s.document, s.graph]);
                ids.extend(
                    s.scopes
                        .values()
                        .chain(s.views.values())
                        .chain(s.dictionaries.values())
                        .copied(),
                );
            }
            Self::Scope(s) => {
                ids.extend([s.document, s.navigation]);
                ids.extend(s.resolutions.values().map(|r| r.candidates));
                ids.extend(s.declarations.values().copied());
            }
            Self::View(v) => {
                ids.extend([
                    v.scope,
                    v.nodes,
                    v.edges,
                    v.groups,
                    v.choices,
                    v.connections,
                    v.containers,
                ]);
                ids.extend(v.dictionary);
                for (a, b) in v.namespace_metrics.values() {
                    ids.extend([*a, *b]);
                }
            }
            Self::Group(g) => ids.push(g.metrics),
            Self::Dictionary(d) => ids.push(d.rows),
            Self::Registration(r) => ids.extend([r.dimensions, r.declarations, r.namespaces]),
            Self::Dimension(d) => {
                if let Some(id) = db.type_object_id(&d.dtype)? {
                    ids.push(id);
                }
            }
            Self::Declaration(d) => {
                ids.extend(db.type_object_id(&d.domain)?);
                ids.extend(db.type_object_id(&d.result)?);
            }
            _ => (),
        }
        Ok(ids)
    }
}
impl Codec for Root {
    type Body = Self;
    fn stored(&self, _: &Database, _: Role, _: &[u8]) -> Result<Self> {
        Ok(self.clone())
    }
    fn restored(b: Self, _: &Database, _: Role, _: u64, _: &[u8]) -> Result<Self> {
        Ok(b)
    }
    fn dependencies(&self, _: &Database, _: Role, _: &[u8]) -> Result<Vec<Id>> {
        Ok(self
            .graph
            .into_iter()
            .chain(self.pending.as_ref().map(|(_, id)| *id))
            .chain(self.sessions.values().copied())
            .collect())
    }
}
impl Codec for super::Store {
    type Body = Root;
    fn stored(&self, db: &Database, _: Role, _: &[u8]) -> Result<Root> {
        let repo = Repository::new(db);
        let previous = self.saved.as_ref();
        let same = previous.is_some_and(|r| r.version == self.version);
        let graph = if same {
            previous.and_then(|r| r.graph)
        } else {
            Some(repo.graph(&self.graph)?)
        };
        let pending = if let Some((signature, data)) = &self.pending {
            let id = previous
                .and_then(|p| p.pending.as_ref())
                .filter(|(s, _)| s == signature)
                .map(|(_, id)| *id);
            Some((
                signature.clone(),
                if let Some(id) = id {
                    id
                } else {
                    repo.registration(data)?
                },
            ))
        } else {
            None
        };
        let mut sessions = if same {
            previous.map(|r| r.sessions.clone()).unwrap_or_default()
        } else {
            BTreeMap::new()
        };
        for (key, session) in &self.sessions {
            let id = repo.save_session(session, sessions.get(key).copied(), &self.version)?;
            sessions.insert(key.clone(), id);
        }
        if sessions.len() > 32 {
            sessions.retain(|key, _| self.sessions.contains_key(key));
        }
        Ok(Root {
            signature: self.signature.clone(),
            version: self.version.clone(),
            graph,
            pending,
            sessions,
        })
    }
    fn restored(root: Root, db: &Database, _: Role, _: u64, _: &[u8]) -> Result<Self> {
        let repo = Repository::new(db);
        let hint = db.explorer_hint.borrow();
        let namespaces_only = matches!(hint.0.as_str(), "view" | "resource" | "navigation");
        let graph = if matches!(hint.0.as_str(), "prepare" | "publish") {
            Graph::default()
        } else {
            root.graph
                .map(|id| repo.read_graph(id, namespaces_only))
                .transpose()?
                .unwrap_or_default()
        };
        let mut sessions = HashMap::new();
        if let Some(key) = &hint.1 {
            if let Some(id) = root.sessions.get(key) {
                sessions.insert(key.clone(), repo.read_session(*id)?);
            }
        }
        let pending = root
            .pending
            .as_ref()
            .map(|(s, id)| -> Result<_> { Ok((s.clone(), repo.read_registration(*id)?)) })
            .transpose()?;
        Ok(Self {
            signature: root.signature.clone(),
            version: root.version.clone(),
            pending,
            graph,
            sessions,
            navigation: HashMap::new(),
            saved: Some(root),
        })
    }
    fn stored_dependencies(
        root: &Root,
        db: &Database,
        r: Role,
        k: &[u8],
    ) -> Result<Option<Vec<Id>>> {
        root.dependencies(db, r, k).map(Some)
    }
}

pub(super) fn fast(request: &Value) -> Result<Option<Value>> {
    crate::context::with(|c| {
        if c.explorer.is_changed() {
            return Ok(None);
        }
        *c.store.explorer_hint.borrow_mut() = (
            request["method"].as_str().unwrap_or("").to_owned(),
            request["session"].as_str().map(str::to_owned),
        );
        let Some(root) = c.store.load::<_, Root>(Role::Explorer, "current")? else {
            return Ok((request["method"] == "ready").then(|| json!({"ready":false})));
        };
        let repo = Repository::new(&c.store);
        match request["method"].as_str().unwrap_or("") {
            "ready" => Ok(Some(
                json!({"ready":!root.version.is_empty(),"version":root.version}),
            )),
            "view" => {
                if request["version"] != root.version {
                    return Ok(Some(json!({"reset":true})));
                }
                let session = request["session"]
                    .as_str()
                    .ok_or("missing explorer session")?;
                let Some(id) = root.sessions.get(session) else {
                    return Ok(Some(json!({"reset":true})));
                };
                let row = repo.row(*id)?;
                let Part::Session(s) = row.as_ref() else {
                    return Err("expected explorer session".into());
                };
                if let Some(id) = s.views.get(&key(&request["options"])) {
                    return repo.view_payload(*id, request, &root.version);
                }
                Ok(None)
            }
            _ => Ok(None),
        }
    })
}
