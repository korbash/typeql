//! Durable SDK definitions. Only known SDK metadata crosses this boundary;
//! Lua closures, environments, metatables and arbitrary runtime tables do not.
use super::*;
use std::collections::BTreeMap;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Location {
    pub path: String,
    pub line: u64,
    first: Option<u64>,
    last: Option<u64>,
    #[serde(default)]
    main: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scope_id: Option<u64>,
}

/// Positive canonical reads only. Missing/stale/unsupported objects fall back
/// to execution rather than guessing a declaration from a display name.
pub(super) fn declaration_location(db: &Store, id: u64) -> Result<Option<Location>> {
    let mut todo = Some(id);
    let mut seen = std::collections::HashSet::new();
    while let Some(id) = todo.take() {
        if !seen.insert(id) {
            return Ok(None);
        }
        match db.load(Role::Definition, &id)? {
            Some(Definition::Dimension { definition, .. }) => return Ok(definition),
            Some(Definition::Expression { syntax, .. }) => {
                if let Some(declaration) = syntax.decl {
                    todo = Some(declaration);
                } else {
                    return Ok(syntax.definition);
                }
            }
            Some(Definition::Function { path, line, .. }) => {
                return Ok(Some(Location {
                    path,
                    line,
                    first: None,
                    last: None,
                    main: false,
                    scope_id: None,
                }));
            }
            _ => return Ok(None),
        }
    }
    Ok(None)
}
pub(super) fn binding_object(db: &Store, value: &ScopeValue) -> Result<Option<u64>> {
    let module_value = |name: &str| -> Result<Option<u64>> {
        let Some(id) = db.find_selected_id(Role::Definition, &format!("module:{name}"))? else {
            return Ok(None);
        };
        Ok(match db.load(Role::Definition, &id)? {
            Some(Definition::Module { value, .. }) => value,
            _ => None,
        })
    };
    Ok(match value {
        ScopeValue::Object(id) => Some(*id),
        ScopeValue::Module(name) => module_value(name)?,
        ScopeValue::Member { module, name } => {
            let Some(id) = module_value(module)? else {
                return Ok(None);
            };
            match db.load(Role::Definition, &id)? {
                Some(Definition::Group { members } | Definition::Namespace { members, .. }) => {
                    members.get(&format!("s:{name}")).copied()
                }
                _ => None,
            }
        }
        _ => None,
    })
}
pub(super) fn lexical_object(
    db: &Store,
    path: &str,
    offset: u64,
    name: &str,
) -> Result<super::LexicalObject> {
    use super::LexicalObject;
    let offset = db.canonical_offset(path, offset)?;
    let selector = |ordinal| format!("lexical:{}:{path}:{offset}:{ordinal}", path.len());
    // Multiple observations of one probe require runtime disambiguation.
    if let Some(id) = db.find_selected_id(Role::Definition, &selector(2))? {
        if db.load::<_, Definition>(Role::Definition, &id)?.is_some() {
            return Ok(LexicalObject::Value(None));
        }
    }
    let Some(id) = db.find_selected_id(Role::Definition, &selector(1))? else {
        return Ok(LexicalObject::Uncaptured);
    };
    if db.read_stale(id)? {
        // Existing captures wait for their writer. A never-executed function
        // body, unlike a stale capture, may be captured by the runtime.
        return Ok(LexicalObject::Stale);
    }
    let Some(Definition::LexicalScope { bindings, .. }) = db.load(Role::Definition, &id)? else {
        return Ok(LexicalObject::Stale);
    };
    if bindings.values().any(|binding| binding.value.temporary()) {
        return Ok(LexicalObject::Uncaptured);
    }
    if matches!(bindings.get(name).map(|b| &b.value), Some(ScopeValue::Module(module)) if module == "typeql")
    {
        return Ok(LexicalObject::SdkModule);
    }
    Ok(LexicalObject::Value(match bindings.get(name) {
        Some(binding) => match binding_object(db, &binding.value)? {
            Some(id) => {
                if db.read_stale(id)? {
                    #[derive(Deserialize)]
                    struct Kind {
                        kind: String,
                    }
                    let kind = db
                        .record_bytes(Role::Definition, &id)?
                        .map(|(_, bytes)| decode::<Record<Kind>>(&bytes))
                        .transpose()?;
                    if kind.is_some_and(|row| {
                        matches!(row.body.kind.as_str(), "Project" | "Group" | "Namespace")
                    }) {
                        return Ok(LexicalObject::Value(None));
                    }
                }
                Some(id)
            }
            _ => None,
        },
        None => None,
    }))
}
#[derive(Clone, Serialize, Deserialize)]
struct Property {
    source: u64,
    returns: u64,
    unique: bool,
    unused: bool,
    doc: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct TypeMetadata {
    name: String,
    base: Option<u64>,
    parent: Option<u64>,
    properties: BTreeMap<String, Property>,
}
/// Intermediate graph flushes expose a partial directory inside one command.
/// Retire replaced references only after the final directory has been written.
pub(super) fn finish_projects(db: &Store) -> Result<()> {
    let mut projects = BTreeMap::new();
    for ((project, native), facade) in db.retired_declarations.take() {
        if !projects.contains_key(&project) {
            let Some((_, bytes)) = db.record_bytes(Role::Definition, &project)? else {
                continue;
            };
            let row = decode::<Record<Definition>>(&bytes)?;
            let Definition::Project { declarations, .. } = row.body else {
                continue;
            };
            projects.insert(project, declarations);
        }
        if !projects[&project].contains_key(&native) {
            if let Ok(native) = native.parse::<u64>() {
                db.delete_object(native)?;
            }
            db.delete_object(facade)?;
        }
    }
    Ok(())
}
#[derive(Clone, Serialize, Deserialize)]
struct TypeFieldView {
    name: String,
    dtype: u64,
    path: Option<Vec<String>>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct TypeView {
    parent: Option<u64>,
    left: Option<u64>,
    right: Option<u64>,
    primitive: Option<u64>,
    negated: Option<u64>,
    parts: Option<Vec<u64>>,
    fields: Option<Vec<TypeFieldView>>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct DimensionView {
    project: Option<u64>,
    dtype: Option<u64>,
    value: Option<u64>,
    representation: Option<u64>,
    left: Option<u64>,
    right: Option<u64>,
    element_type: Option<u64>,
    scalar_type: Option<u64>,
    declared_parent: Option<u64>,
    operation: Option<String>,
    literal_identity: Option<String>,
    #[serde(default)]
    view: bool,
    #[serde(default)]
    group_result: bool,
    #[serde(default)]
    row_fields: bool,
    #[serde(default)]
    enumerated: bool,
    #[serde(default)]
    physical: bool,
    masked_fields: Option<BTreeMap<String, bool>>,
    imported_fields: Option<BTreeMap<String, bool>>,
    declared_fields: Option<BTreeMap<String, bool>>,
    #[serde(default)]
    lifted_fields: BTreeMap<String, u64>,
    #[serde(default)]
    catalog: Vec<u64>,
}
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Syntax {
    project: Option<u64>,
    value: u64,
    dtype: u64,
    source: Option<u64>,
    domain: Option<u64>,
    #[serde(default)]
    declaration: bool,
    native_id: Option<u64>,
    name: Option<String>,
    internal: Option<String>,
    doc: Option<String>,
    definition: Option<Location>,
    #[serde(default)]
    identity: bool,
    #[serde(default)]
    inverse: bool,
    #[serde(default)]
    formula: bool,
    #[serde(default)]
    imported: bool,
    #[serde(default)]
    result_local: bool,
    decl: Option<u64>,
    identity_owner: Option<u64>,
    member_namespace: Option<String>,
    namespace_receiver: Option<u64>,
    method_name: Option<String>,
    method_receiver: Option<u64>,
    raw_call: Option<bool>,
    component: Option<u64>,
    projection: Option<BTreeMap<String, u64>>,
    #[serde(default)]
    components: Vec<u64>,
}
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct LiteralVariant {
    value: serde_json::Value,
    fields: BTreeMap<String, serde_json::Value>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
struct ParameterDocumentation {
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(
        default,
        deserialize_with = "present_default",
        skip_serializing_if = "Option::is_none"
    )]
    default: Option<serde_json::Value>,
    #[serde(default)]
    optional: bool,
}
fn present_default<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<serde_json::Value>, D::Error> {
    serde_json::Value::deserialize(d).map(Some)
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Documentation {
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(default)]
    parameters: BTreeMap<String, ParameterDocumentation>,
}
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Reverse {
    mode: String,
    target: u64,
    from: u64,
    model: u64,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub(super) enum Definition {
    FileBytes {
        path: String,
        hash: Option<String>,
    },
    Environment {
        name: String,
        hash: Option<String>,
    },
    LexicalMap {
        members: BTreeMap<String, ScopeValue>,
    },
    LexicalScope {
        path: String,
        offset: u64,
        ordinal: u64,
        bindings: BTreeMap<String, ScopeBinding>,
    },
    Project {
        native_id: u64,
        name: String,
        dialect: String,
        namespaces: BTreeMap<String, u64>,
        #[serde(default)]
        namespace_order: Vec<String>,
        #[serde(default)]
        declarations: BTreeMap<String, u64>,
        #[serde(default)]
        models: BTreeMap<String, u64>,
        #[serde(default)]
        materializations: BTreeMap<String, u64>,
        #[serde(default)]
        reverse: BTreeMap<String, Reverse>,
    },
    Group {
        members: BTreeMap<String, u64>,
    },
    Registry {
        value: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        factory_id: Option<u64>,
        #[serde(default, skip_serializing)]
        inputs: Vec<u64>,
    },
    Module {
        name: String,
        path: String,
        #[serde(default)]
        requires: Vec<String>,
        value: Option<u64>,
        inputs: Vec<u64>,
        conservative: Vec<String>,
    },
    Presentation {
        target: u64,
        path: String,
        name: String,
    },
    NamespaceEntry {
        target: u64,
        namespace: String,
        name: String,
        path: String,
        semantic_id: Option<String>,
        definition: Option<Location>,
    },
    Namespace {
        project: u64,
        native_id: u64,
        name: String,
        imports: Vec<String>,
        members: BTreeMap<String, u64>,
        definitions: BTreeMap<String, Location>,
        title: Option<String>,
        description: Option<String>,
        layer: Option<String>,
    },
    Dimension {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cell: Option<String>,
        key: String,
        #[serde(default)]
        presentation_keys: Vec<String>,
        name: String,
        definition: Option<Location>,
        description: Option<String>,
        alias: bool,
        #[serde(default)]
        named: bool,
        #[serde(default)]
        filtered: bool,
        literal_variants: Option<Vec<LiteralVariant>>,
        owner: Option<Box<DimensionView>>,
        metadata: Option<TypeMetadata>,
        shape: Option<TypeView>,
        canonical: Option<u64>,
    },
    Metric {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cell: Option<String>,
        native_id: u64,
        project: Option<u64>,
    },
    Expression {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cell: Option<String>,
        syntax: Syntax,
    },
    Error {
        cell: String,
        project: u64,
        definition: Option<Location>,
        message: String,
    },
    Function {
        #[serde(default)]
        module_name: Option<String>,
        #[serde(default)]
        module_callable: bool,
        #[serde(default)]
        opaque: bool,
        #[serde(default)]
        captures: Vec<u64>,
        #[serde(default)]
        literals: BTreeMap<String, serde_json::Value>,
        native_id: Option<u64>,
        selector: String,
        path: String,
        line: u64,
        last: u64,
        parameters: Vec<String>,
        vararg: bool,
        #[serde(default)]
        fallbacks: BTreeMap<String, bool>,
        documentation: Option<Documentation>,
        #[serde(default)]
        binding: Option<CallableBinding>,
        #[serde(default)]
        upvalues: Vec<String>,
    },
    Literal {
        value: serde_json::Value,
    },
    Fact {
        dtype: u64,
        value: serde_json::Value,
    },
    Application {
        function_id: u64,
        #[serde(default, skip_serializing)]
        inputs: Vec<u64>,
        arguments: Vec<Argument>,
        result: u64,
    },
}
#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", content = "value")]
pub(super) enum Argument {
    Literal(serde_json::Value),
    Object(u64),
    List(Vec<Argument>),
    Map(BTreeMap<String, Argument>),
}
impl Argument {
    fn references(&self, ids: &mut Vec<u64>) {
        match self {
            Self::Object(id) => ids.push(*id),
            Self::List(args) => {
                for a in args {
                    a.references(ids)
                }
            }
            Self::Map(args) => {
                for a in args.values() {
                    a.references(ids)
                }
            }
            _ => (),
        }
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct ScopeBinding {
    value: ScopeValue,
    local: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    temporary_store: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct CallableBinding {
    start: usize,
    end: usize,
    offset: u64,
    method: bool,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value")]
pub(super) enum ScopeValue {
    Object(u64),
    Module(String),
    Member { module: String, name: String },
    Literal(serde_json::Value),
    Map(u64),
}
impl ScopeValue {
    fn temporary(&self) -> bool {
        matches!(self, Self::Object(id) | Self::Map(id) if crate::project_stores::temporary(*id))
    }
    fn references(&self, ids: &mut Vec<u64>) {
        match self {
            Self::Object(id) => ids.push(*id),
            Self::Map(id) => ids.push(*id),
            _ => (),
        }
    }
}
impl Codec for Definition {
    type Body = Self;
    fn stored(&self, _: &Store, _: Role, _: &[u8]) -> Result<Self> {
        Ok(self.clone())
    }
    fn restored(body: Self, _: &Store, _: Role, _: u64, _: &[u8]) -> Result<Self> {
        Ok(body)
    }
    fn dependencies(&self, db: &Store, _: Role, key: &[u8]) -> Result<Vec<u64>> {
        // Ownership is an identity reference, not a read of the whole project
        // catalogue. Native rows carry the observed scope/source dependencies.
        // Otherwise adding a query result invalidates every existing metric
        // while that same query is still restoring its inputs.
        let reference_only = read!(db, tx, {
            Ok(tx
                .open_table(REFERENCES)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .get(decode::<u64>(key)?)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                .is_some_and(|r| r.value() != 0))
        })?;
        let mut ids = Vec::new();
        match self {
            Self::Environment { .. } => {}
            Self::FileBytes { .. } => {}
            Self::LexicalMap { members } => {
                for value in members.values() {
                    value.references(&mut ids);
                }
            }
            Self::LexicalScope { path, bindings, .. } => {
                ids.push(db.file(path, None)?);
                for binding in bindings.values() {
                    binding.value.references(&mut ids);
                }
            }
            Self::Project { native_id, .. } => ids.push(*native_id),
            Self::Group { members } => {
                if !reference_only {
                    ids.extend(members.values());
                }
            }
            Self::Registry { value, inputs, .. } => {
                ids.push(*value);
                ids.extend(inputs);
            }
            // A module observes its execution inputs. Its returned descriptor
            // is a handle, whose consumers observe content when they read it.
            Self::Module { inputs, .. } => ids.extend(inputs),
            Self::Presentation { target, .. } => ids.push(*target),
            Self::NamespaceEntry { target, .. } => ids.push(*target),
            Self::Namespace {
                native_id, members, ..
            } => {
                ids.push(*native_id);
                if !reference_only {
                    ids.extend(members.values());
                }
            }
            Self::Dimension {
                key,
                definition,
                owner,
                metadata,
                shape,
                canonical,
                ..
            } => {
                if let Some(location) = definition {
                    ids.push(db.file(&location.path, None)?);
                }
                ids.extend(db.type_object_id(key)?);
                ids.extend(canonical);
                if let Some(s) = shape {
                    ids.extend(
                        [s.parent, s.left, s.right, s.primitive, s.negated]
                            .into_iter()
                            .flatten(),
                    );
                    ids.extend(s.parts.iter().flatten());
                    ids.extend(s.fields.iter().flatten().map(|field| field.dtype));
                }
                if let Some(o) = owner {
                    ids.extend(
                        [
                            o.dtype,
                            o.value,
                            o.representation,
                            o.left,
                            o.right,
                            o.element_type,
                            o.scalar_type,
                            o.declared_parent,
                        ]
                        .into_iter()
                        .flatten(),
                    );
                    ids.extend(o.catalog.iter());
                    ids.extend(o.lifted_fields.values());
                }
                if let Some(m) = metadata {
                    ids.extend([m.base, m.parent].into_iter().flatten());
                    for p in m.properties.values() {
                        ids.extend([p.source, p.returns]);
                    }
                }
            }
            Self::Metric { native_id, .. } => {
                ids.push(*native_id);
            }
            Self::Expression { syntax: s, .. } => {
                if let Some(location) = &s.definition {
                    ids.push(db.file(&location.path, None)?);
                }
                ids.extend(
                    [
                        s.source,
                        s.domain,
                        s.native_id,
                        s.namespace_receiver,
                        s.method_receiver,
                    ]
                    .into_iter()
                    .flatten(),
                );
                ids.extend([s.value, s.dtype]);
                ids.extend(
                    [s.decl, s.identity_owner, s.component]
                        .into_iter()
                        .flatten(),
                );
                ids.extend(s.components.iter());
                if let Some(p) = &s.projection {
                    ids.extend(p.values());
                }
            }
            Self::Function { path, captures, .. } => {
                ids.push(db.file(path, None)?);
                ids.extend(captures);
            }
            Self::Literal { .. } => {}
            Self::Error { definition, .. } => {
                if let Some(location) = definition {
                    ids.push(db.file(&location.path, None)?);
                }
            }
            Self::Fact { dtype, .. } => ids.push(*dtype),
            Self::Application {
                function_id,
                arguments,
                result,
                inputs,
            } => {
                ids.extend(inputs);
                ids.extend([*function_id, *result]);
                for arg in arguments {
                    arg.references(&mut ids);
                }
            }
        }
        Ok(ids)
    }
}
fn directory(db: &Store, scope: u64, name: &str) -> Result<Vec<u64>> {
    read!(db, tx, {
        tx.open_multimap_table(NAMES)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            .get((scope, name))
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            .map(|id| {
                id.map(|id| id.value())
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))
            })
            .collect()
    })
}
fn directory_insert(db: &Store, scope: u64, name: &str, id: u64) -> Result<()> {
    db.write(|tx| {
        tx.open_multimap_table(NAMES)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
            .insert((scope, name), id)
            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
        Ok(())
    })
}
/// Build relational name links while publishing a model, never while hovering.
/// Each alias is one Binding row; secondary entries share objects.by_name.
fn index_registry(db: &Store, root: u64) -> Result<()> {
    struct Writer<'a> {
        db: &'a Store,
        root: u64,
        active: std::collections::HashSet<u64>,
        directories: std::collections::HashSet<u64>,
    }
    impl Writer<'_> {
        fn prepare(&mut self, scope: u64) -> Result<()> {
            if !self.directories.insert(scope) {
                return Ok(());
            }
            self.db.write(|tx| {
                let mut names = tx
                    .open_multimap_table(NAMES)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                let keys = names
                    .range((scope, "\0")..(scope, "\u{1}"))
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .map(|row| {
                        row.map(|(key, _)| key.value().1.to_owned())
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))
                    })
                    .collect::<Result<Vec<_>>>()?;
                for key in keys {
                    names
                        .remove_all((scope, key.as_str()))
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                }
                Ok(())
            })?;
            directory_insert(self.db, scope, "\0directory", scope)
        }
        #[expect(
            clippy::too_many_arguments,
            reason = "index traversal carries the target identity and its scope coordinates together"
        )]
        fn leaf(
            &mut self,
            target: u64,
            path: &str,
            name: &str,
            dtype: Option<&str>,
            declaration: bool,
            scopes: &[(u64, usize)],
            depth: usize,
        ) -> Result<()> {
            let selector = format!("presentation:{}:{}:{path}", self.root, path.len());
            let id = self.db.selected_id(Role::Definition, &selector)?;
            self.db.save(
                Role::Definition,
                &id,
                &Definition::Presentation {
                    target,
                    path: path.into(),
                    name: name.into(),
                },
            )?;
            directory_insert(self.db, self.root, &format!("\0object:{target}"), id)?;
            for &(scope, at) in scopes {
                if depth - at > 4 {
                    continue;
                }
                if let Some(dtype) = dtype {
                    directory_insert(self.db, scope, &format!("\0type:{dtype}"), id)?;
                }
                if declaration {
                    directory_insert(self.db, scope, "\0decl", id)?;
                    directory_insert(self.db, scope, &format!("\0decl:{name}"), id)?;
                }
            }
            Ok(())
        }
        fn walk(
            &mut self,
            target: u64,
            path: &str,
            name: &str,
            scopes: &mut Vec<(u64, usize)>,
            depth: usize,
        ) -> Result<()> {
            if !self.active.insert(target) {
                return Ok(());
            }
            let Some(definition) = self.db.load::<_, Definition>(Role::Definition, &target)? else {
                return Err("missing indexed definition".into());
            };
            match definition {
                Definition::Group { members } | Definition::Namespace { members, .. } => {
                    self.prepare(target)?;
                    scopes.push((target, depth));
                    for (key, id) in members {
                        let key = key
                            .strip_prefix("s:")
                            .or_else(|| key.strip_prefix("n:"))
                            .unwrap_or(&key);
                        let path = if path.is_empty() {
                            key.into()
                        } else {
                            format!("{path}.{key}")
                        };
                        self.walk(id, &path, key, scopes, depth + 1)?;
                    }
                    scopes.pop();
                }
                Definition::Dimension {
                    key,
                    presentation_keys,
                    owner,
                    ..
                } => {
                    self.leaf(target, path, name, Some(&key), false, scopes, depth)?;
                    let selector = format!("presentation:{}:{}:{path}", self.root, path.len());
                    let id = self.db.selected_id(Role::Definition, &selector)?;
                    for key in presentation_keys {
                        for &(scope, at) in scopes.iter() {
                            if depth - at <= 4 {
                                directory_insert(self.db, scope, &format!("\0type:{key}"), id)?;
                            }
                        }
                    }
                    if let Some(owner) = owner {
                        for id in owner.catalog {
                            if let Some(Definition::Expression { syntax, .. }) =
                                self.db.load(Role::Definition, &id)?
                            {
                                if syntax.declaration {
                                    if let Some(name) = syntax.name {
                                        self.leaf(
                                            id,
                                            &format!("{path}.{name}"),
                                            &name,
                                            None,
                                            true,
                                            scopes,
                                            depth,
                                        )?;
                                    }
                                }
                            }
                        }
                    }
                }
                Definition::Expression { syntax, .. } => {
                    self.leaf(target, path, name, None, syntax.declaration, scopes, depth)?
                }
                Definition::Function { .. } => {
                    self.leaf(target, path, name, None, false, scopes, depth)?
                }
                _ => (),
            }
            self.active.remove(&target);
            Ok(())
        }
    }
    let mut writer = Writer {
        db,
        root,
        active: Default::default(),
        directories: Default::default(),
    };
    writer.walk(root, "", "", &mut Vec::new(), 0)?;
    Ok(())
}
fn registry_functions(db: &Store, root: u64) -> Result<std::collections::BTreeSet<u64>> {
    let mut todo = vec![root];
    let mut seen = std::collections::HashSet::new();
    let mut functions = std::collections::BTreeSet::new();
    while let Some(id) = todo.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(definition) = db.load::<_, Definition>(Role::Definition, &id)? else {
            continue;
        };
        if matches!(definition, Definition::Function { .. }) {
            functions.insert(id);
        }
        todo.extend(definition.dependencies(db, Role::Definition, &encode(&id)?)?);
    }
    Ok(functions)
}
pub(super) fn evaluate(db: &Store, request: &serde_json::Value) -> Result<serde_json::Value> {
    use serde_json::{json, Value};
    match request["method"].as_str().unwrap_or("") {
        "definition_location" => serde_json::to_value(declaration_location(
            db,
            request["id"].as_u64().ok_or("missing definition id")?,
        )?)
        .map_err(|e| crate::CoreError::Storage(e.to_string())),
        "definition_addresses" => {
            let root = request["root"].as_u64().ok_or("missing registry")?;
            let target = request["target"].as_u64().ok_or("missing address target")?;
            let ids = directory(db, root, &format!("\0object:{target}"))?;
            let mut paths = Vec::new();
            for id in ids {
                if let Some(Definition::Presentation { path, .. }) =
                    db.load(Role::Definition, &id)?
                {
                    paths.push(path);
                }
            }
            Ok(json!(paths))
        }
        "definition_catalog" => {
            let scope = request["scope"].as_u64().ok_or("missing catalog scope")?;
            let key = request["name"]
                .as_str()
                .map(|name| format!("\0catalog:{name}"))
                .unwrap_or_else(|| "\0catalog".into());
            Ok(json!(directory(db, scope, &key)?))
        }
        "definition_visible" => {
            let scope = request["scope"].as_u64().ok_or("missing visible scope")?;
            if directory(db, scope, "\0directory")?.is_empty() {
                return Ok(Value::Null);
            }
            let mut ids = Vec::new();
            if let Some(types) = request["types"].as_array() {
                for key in types {
                    ids.extend(directory(
                        db,
                        scope,
                        &format!("\0type:{}", key.as_str().ok_or("invalid visible type")?),
                    )?);
                }
            } else {
                let name = request["name"]
                    .as_str()
                    .map(|name| format!("\0decl:{name}"))
                    .unwrap_or_else(|| "\0decl".into());
                ids = directory(db, scope, &name)?;
            }
            let mut entries = Vec::new();
            let mut seen = std::collections::HashSet::new();
            for id in ids {
                if let Some(Definition::Presentation { target, name, path }) =
                    db.load(Role::Definition, &id)?
                {
                    if !db.read_stale(target)? && seen.insert((target, name.clone())) {
                        entries.push(json!({"id":target,"name":name,"path":path}));
                    }
                }
            }
            Ok(json!(entries))
        }
        "declarations_get" => {
            let path = request["path"].as_str().ok_or("missing declaration file")?;
            let path = std::path::Path::new(path)
                .canonicalize()
                .unwrap_or_else(|_| path.into())
                .to_string_lossy()
                .into_owned();
            let prefix = format!("declarations:{}:{path}:", path.len());
            let directories = if let Some(name) = request["name"].as_str() {
                db.find_selected_id(Role::Definition, &format!("{prefix}{name}"))?
                    .into_iter()
                    .collect::<Vec<_>>()
            } else {
                read!(db, tx, {
                    let table = tx
                        .open_table(SELECTORS)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    let mut ids = Vec::new();
                    for row in table
                        .range((Role::Definition as u8, prefix.as_str())..)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    {
                        let (key, value) =
                            row.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                        let (role, key) = key.value();
                        if role != Role::Definition as u8 || !key.starts_with(&prefix) {
                            break;
                        }
                        ids.push(value.value());
                    }
                    Ok(ids)
                })?
            };
            let mut current = Vec::new();
            for directory in directories {
                let members = match db.load(Role::Definition, &directory)? {
                    Some(Definition::Group { members }) => members,
                    None => continue,
                    _ => return Err("invalid declaration directory".into()),
                };
                for id in members.values() {
                    if db.load::<_, Definition>(Role::Definition, id)?.is_some() {
                        current.push(*id);
                    }
                }
            }
            Ok(json!(current))
        }
        "lexical_map_put" => {
            let members: BTreeMap<String, ScopeValue> =
                serde_json::from_value(request["members"].clone())
                    .map_err(|e| crate::CoreError::Storage(format!("invalid lexical map: {e}")))?;
            let id = db.identity("lexical-map", &members, false)?;
            db.save(Role::Definition, &id, &Definition::LexicalMap { members })?;
            Ok(json!(id))
        }
        "lexical_get" | "lexical_put" => {
            let path = request["path"].as_str().ok_or("missing lexical path")?;
            let offset = request["offset"].as_u64().ok_or("missing lexical offset")?;
            let offset = db.canonical_offset(path, offset)?;
            let ordinal = request["ordinal"]
                .as_u64()
                .filter(|n| (1..=8).contains(n))
                .ok_or("invalid lexical occurrence")?;
            let selector = format!("lexical:{}:{path}:{offset}:{ordinal}", path.len());
            if request["method"] == "lexical_get" {
                let Some(id) = db.find_selected_id(Role::Definition, &selector)? else {
                    return Ok(Value::Null);
                };
                db.check_roots(&[id])?;
                let bindings = match db.load(Role::Definition, &id)? {
                    Some(Definition::LexicalScope { bindings, .. }) => bindings,
                    None => return Ok(Value::Null),
                    _ => return Err("invalid lexical scope row".into()),
                };
                // A published/cold reader must capture disposable bindings,
                // but a live reader can retain its own already captured scope.
                for binding in bindings.values().filter(|b| b.value.temporary()) {
                    let id = match binding.value {
                        ScopeValue::Object(id) | ScopeValue::Map(id) => id,
                        _ => unreachable!(),
                    };
                    if binding.temporary_store.is_none()
                        || crate::project_stores::reference_store(id)? != binding.temporary_store
                    {
                        return Ok(Value::Null);
                    }
                }
                db.observe_saved_inputs(&[id])?;
                serde_json::to_value(bindings).map_err(|e| crate::CoreError::Storage(e.to_string()))
            } else {
                let mut bindings: BTreeMap<String, ScopeBinding> =
                    serde_json::from_value(request["bindings"].clone()).map_err(|e| {
                        crate::CoreError::Storage(format!("invalid lexical bindings: {e}"))
                    })?;
                for binding in bindings.values_mut() {
                    binding.temporary_store = match binding.value {
                        ScopeValue::Object(id) | ScopeValue::Map(id) => {
                            crate::project_stores::reference_store(id)?
                        }
                        _ => None,
                    };
                }
                let id = db.selected_id(Role::Definition, &selector)?;
                db.save(
                    Role::Definition,
                    &id,
                    &Definition::LexicalScope {
                        path: path.into(),
                        offset,
                        ordinal,
                        bindings,
                    },
                )?;
                if let Some(inputs) = request["inputs"].as_array() {
                    let inputs = inputs
                        .iter()
                        .map(|input| {
                            input.as_u64().ok_or_else(|| {
                                crate::CoreError::Invalid("invalid lexical input ID".into())
                            })
                        })
                        .collect::<Result<Vec<_>>>()?;
                    db.extend_dependencies(id, &inputs)?;
                }
                if request["last"] == true {
                    for extra in ordinal + 1..=8 {
                        let selector = format!("lexical:{}:{path}:{offset}:{extra}", path.len());
                        if let Some(id) = db.find_selected_id(Role::Definition, &selector)? {
                            db.delete_object(id)?;
                        }
                    }
                }
                Ok(if request["return_id"] == true {
                    json!(id)
                } else {
                    json!(true)
                })
            }
        }
        "registry_forget" => {
            let selector = request["selector"]
                .as_str()
                .ok_or("missing registry selector")?;
            db.write(|tx| {
                if tx
                    .open_table(SELECTORS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .remove((Role::Definition as u8, selector))
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    .is_some()
                {
                    db.changed.set(true);
                }
                Ok(())
            })?;
            Ok(json!(true))
        }
        "application_get" | "application_put" => {
            if db.volatile_input.get() {
                return Ok(Value::Null);
            }
            let function_id = request["function_id"]
                .as_u64()
                .ok_or("missing function ID")?;
            let arguments: Vec<Argument> = serde_json::from_value(request["arguments"].clone())
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            let bytes = canonical_key(&(function_id, &arguments))?;
            let selector = format!("application:{:x}", Sha256::digest(&bytes));
            if request["method"] == "application_get" {
                let Some(id) = db.find_selected_id(Role::Definition, &selector)? else {
                    return Ok(Value::Null);
                };
                let Some(Definition::Application {
                    function_id: stored,
                    arguments: args,
                    result,
                    ..
                }) = db.load(Role::Definition, &id)?
                else {
                    return Ok(Value::Null);
                };
                if stored != function_id || args != arguments {
                    return Err("function application hash collision".into());
                }
                if db.invalidated(result)? {
                    return Ok(Value::Null);
                }
                db.observe_saved_inputs(&[id])?;
                Ok(if request["recipe"] == true {
                    json!({"recipe":id,"result":result,"reference_result":db.reference_exports(result,&mut HashSet::new())?})
                } else {
                    json!(result)
                })
            } else {
                let id = db.selected_id(Role::Definition, &selector)?;
                db.write(|tx| {
                    tx.open_table(REFERENCES)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        .insert(id, u8::from(request["recipe"] == true))
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    Ok(())
                })?;
                db.save(
                    Role::Definition,
                    &id,
                    &Definition::Application {
                        function_id,
                        arguments,
                        inputs: request["inputs"]
                            .as_array()
                            .map(|files| files.iter().filter_map(Value::as_u64).collect())
                            .unwrap_or_default(),
                        result: request["result"]
                            .as_u64()
                            .ok_or("missing application result")?,
                    },
                )?;
                db.clear_failure(id)?;
                Ok(if request["recipe"] == true {
                    json!({"recipe":id,"result":request["result"],"reference_result":db.reference_exports(request["result"].as_u64().ok_or("missing result")?,&mut HashSet::new())?})
                } else {
                    json!(true)
                })
            }
        }
        "definition_put" | "definitions_put" => {
            let single = request["method"] == "definition_put";
            let entries = if single {
                vec![request]
            } else {
                request["definitions"]
                    .as_array()
                    .ok_or("missing definitions")?
                    .iter()
                    .collect()
            };
            let mut definitions = Vec::with_capacity(entries.len());
            for entry in entries {
                let id = entry["id"].as_u64().ok_or("missing definition ID")?;
                let reference_only = entry["reference_only"] == true;
                db.write(|tx| {
                    tx.open_table(REFERENCES)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        .insert(id, u8::from(reference_only))
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    Ok(())
                })?;
                let mut definition = entry["definition"].clone();
                db.position_definition(&mut definition, true)?;
                let definition: Definition = serde_json::from_value(definition).map_err(|e| {
                    crate::CoreError::Storage(format!("invalid SDK definition: {e}"))
                })?;
                if let Definition::Project { declarations, .. } = &definition {
                    if let Some((_, old)) = db.record_bytes(Role::Definition, &id)? {
                        if let Definition::Project {
                            declarations: previous,
                            ..
                        } = decode::<Record<Definition>>(&old)?.body
                        {
                            for (native, facade) in previous {
                                if !declarations.contains_key(&native) {
                                    if entry["partial"] == true {
                                        db.retired_declarations
                                            .borrow_mut()
                                            .insert((id, native), facade);
                                        continue;
                                    }
                                    if let Ok(native) = native.parse::<u64>() {
                                        db.delete_object(native)?;
                                    }
                                    db.delete_object(facade)?;
                                }
                            }
                        }
                    }
                }
                definitions.push((id, definition));
            }
            let rows = definitions
                .iter()
                .map(|(id, definition)| (*id, definition))
                .collect::<Vec<_>>();
            db.save_batch(Role::Definition, &rows)?;
            for (id, definition) in definitions {
                if let Definition::Dimension {
                    owner: Some(owner), ..
                } = &definition
                {
                    db.write(|tx| {
                        let mut names = tx
                            .open_multimap_table(NAMES)
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                        let keys = names
                            .range((id, "\0catalog")..(id, "\0cataloh"))
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                            .map(|row| {
                                row.map(|(key, _)| key.value().1.to_owned())
                                    .map_err(|e| crate::CoreError::Storage(e.to_string()))
                            })
                            .collect::<Result<Vec<_>>>()?;
                        for key in keys {
                            names
                                .remove_all((id, key.as_str()))
                                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                        }
                        Ok(())
                    })?;
                    for &decl in &owner.catalog {
                        directory_insert(db, id, "\0catalog", decl)?;
                        if let Some(Definition::Expression { syntax, .. }) =
                            db.load(Role::Definition, &decl)?
                        {
                            if let Some(name) = syntax.name {
                                directory_insert(db, id, &format!("\0catalog:{name}"), decl)?;
                            }
                        }
                    }
                }
                if let Definition::Expression { syntax, .. } = &definition {
                    if syntax.declaration {
                        if let (Some(location), Some(name)) = (&syntax.definition, &syntax.name) {
                            let path = std::path::Path::new(&location.path)
                                .canonicalize()
                                .unwrap_or_else(|_| (&location.path).into())
                                .to_string_lossy()
                                .into_owned();
                            let selector = format!("declarations:{}:{path}:{name}", path.len());
                            let directory = db.selected_id(Role::Definition, &selector)?;
                            // The directory is an index: a stale member must not
                            // hide its other entries while one declaration changes.
                            let previous = db
                                .record_bytes(Role::Definition, &directory)?
                                .map(|(_, bytes)| decode::<Record<Definition>>(&bytes))
                                .transpose()?;
                            let mut members =
                                match previous.filter(|row| !row.deleted).map(|row| row.body) {
                                    Some(Definition::Group { members }) => members,
                                    None => BTreeMap::new(),
                                    _ => return Err("invalid declaration directory".into()),
                                };
                            // A declaration keeps its native identity when its
                            // inferred result changes. Replace the preceding facade
                            // version instead of restoring it alongside the new one.
                            if !members.values().any(|member| *member == id) {
                                let mut current = BTreeMap::new();
                                for (key, previous) in members {
                                    let old = db
                                        .record_bytes(Role::Definition, &previous)?
                                        .map(|(_, bytes)| decode::<Record<Definition>>(&bytes))
                                        .transpose()?;
                                    if let Some(Record {
                                        body: Definition::Expression { syntax: old, .. },
                                        deleted: false,
                                        ..
                                    }) = old
                                    {
                                        if syntax.native_id.is_some()
                                            && old.native_id == syntax.native_id
                                            && old.definition == syntax.definition
                                        {
                                            continue;
                                        }
                                        current.insert(key, previous);
                                    }
                                }
                                members = current;
                            }
                            members.insert(id.to_string(), id);
                            db.save(Role::Definition, &directory, &Definition::Group { members })?;
                        }
                    }
                }
            }
            Ok(if single {
                request["id"].clone()
            } else {
                json!(true)
            })
        }
        "registry_functions" => Ok(json!(registry_functions(
            db,
            request["id"].as_u64().ok_or("Missing registry ID")?
        )?
        .into_iter()
        .map(|id| json!({"id":id}))
        .collect::<Vec<_>>())),
        "definition_get" => {
            let id = request["id"].as_u64().ok_or("missing definition ID")?;
            if db.invalidated(id)? {
                db.check_current(id)?;
            }
            let current = db.load::<_, Definition>(Role::Definition, &id)?;
            let implementation = if current.is_none() && request["implementation"] == true {
                db.record_bytes(Role::Definition, &id)?
                    .map(|(_, bytes)| decode::<Record<Definition>>(&bytes))
                    .transpose()?
                    .filter(|row| {
                        !row.deleted
                            && matches!(
                                row.body,
                                Definition::Function { .. } | Definition::Group { .. }
                            )
                    })
                    .map(|row| row.body)
            } else {
                None
            };
            let definition = match current.or(implementation) {
                Some(definition) => definition,
                None => {
                    if let Some((_, bytes)) = db.record_bytes(Role::Definition, &id)? {
                        if !decode::<Record<Definition>>(&bytes)?.deleted {
                            return Err(crate::CoreError::Preparing);
                        }
                    }
                    return Err(crate::CoreError::Invalid(format!(
                        "missing SDK definition {id}"
                    )));
                }
            };
            let mut value = serde_json::to_value(definition)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            if value["kind"] == "Function" {
                if let Some(file) = value["path"]
                    .as_str()
                    .map(|p| db.source_record(p))
                    .transpose()?
                    .flatten()
                    .filter(|f| !f.syntax.is_empty())
                {
                    value["compiler"] = json!({"binding":value["binding"],"line":value["line"],"source":file.last_good});
                }
            }
            match value["kind"].as_str() {
                Some("Expression") => {
                    db.position_owner_line(id, &mut value["syntax"]["definition"])?
                }
                Some("Dimension") => {
                    if value["definition"].is_object() {
                        db.position_owner_line(id, &mut value["definition"])?;
                    }
                }
                _ => {}
            }
            db.position_definition(&mut value, false)?;
            Ok(value)
        }
        "registry_put" => {
            if db.volatile_input.get() {
                return evaluate(
                    db,
                    &json!({"method":"registry_forget","selector":request["selector"]}),
                );
            }
            let selector = request["selector"]
                .as_str()
                .ok_or("missing registry selector")?;
            let id = db.selected_id(Role::Definition, selector)?;
            let value = request["id"].as_u64().ok_or("missing registry ID")?;
            let inputs = match request["inputs"].as_array() {
                Some(values) => values
                    .iter()
                    .map(|v| {
                        v.as_u64()
                            .ok_or(crate::CoreError::Storage("invalid registry input".into()))
                    })
                    .collect::<Result<Vec<_>>>()?,
                None => match db.load(Role::Definition, &id)? {
                    Some(Definition::Registry { value, .. }) => db
                        .dependencies_of(id)?
                        .into_iter()
                        .filter(|id| *id != value)
                        .collect(),
                    _ => Vec::new(),
                },
            };
            let definition = Definition::Registry {
                value,
                factory_id: request["factory_id"].as_u64(),
                inputs: inputs.clone(),
            };
            db.save(Role::Definition, &id, &definition)?;
            db.extend_dependencies(value, &inputs)?;
            index_registry(db, request["id"].as_u64().ok_or("missing registry ID")?)?;
            let functions = registry_functions(db, value)?;
            let paths = db
                .input_files()?
                .into_iter()
                .filter(|file| inputs.contains(&file.id))
                .map(|file| file.path)
                .collect();
            db.remove_old_functions(&paths, &functions)?;
            for group in db
                .input_group
                .borrow_mut()
                .iter_mut()
                .skip(db.input_isolation.borrow().last().copied().unwrap_or(0))
            {
                group.insert(id);
            }
            Ok(json!(true))
        }
        "registry_inputs" => {
            let selector = request["selector"]
                .as_str()
                .ok_or("missing registry selector")?;
            let Some(id) = db.find_selected_id(Role::Definition, selector)? else {
                return Ok(json!([]));
            };
            let ids = db.dependencies_of(id)?;
            read!(db, tx, {
                let files = tx
                    .open_table(super::FILES)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                let mut paths = Vec::new();
                for id in ids {
                    if let Some(file) = files
                        .get(id)
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                    {
                        paths.push(decode::<super::FileRecord>(file.value())?.path);
                    }
                }
                paths.sort();
                Ok(json!(paths))
            })
        }
        "context_compute" => {
            let selector = request["selector"]
                .as_str()
                .ok_or("missing registry selector")?;
            let id = db.find_selected_id(Role::Definition, selector)?;
            db.context_compute(id, None)?;
            Ok(json!(true))
        }
        "registry_get" => {
            let selector = request["selector"]
                .as_str()
                .ok_or("missing registry selector")?;
            let Some(id) = db.find_selected_id(Role::Definition, selector)? else {
                return Ok(Value::Null);
            };
            let Some(Definition::Registry { value, .. }) = db.load(Role::Definition, &id)? else {
                return Ok(Value::Null);
            };
            db.observe_saved_inputs(&[id])?;
            for group in db
                .input_group
                .borrow_mut()
                .iter_mut()
                .skip(db.input_isolation.borrow().last().copied().unwrap_or(0))
            {
                group.insert(id);
            }
            Ok(json!(value))
        }
        _ => Err("unknown SDK definition operation".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lexical_reads_recheck_unchanged_inputs_but_reject_changed_results() {
        let db = Store::memory().unwrap();
        let input = db.allocate().unwrap();
        db.save(
            Role::Definition,
            &input,
            &Definition::Literal { value: json!(1) },
        )
        .unwrap();
        evaluate(
            &db,
            &json!({"method":"lexical_put","path":"/capture.lua","offset":0,"ordinal":1,
            "bindings":{"input":{"value":{"kind":"Object","value":input},"local":true}}}),
        )
        .unwrap();
        db.invalidate(&[input]).unwrap();
        let request = json!({"method":"lexical_get","path":"/capture.lua","offset":0,"ordinal":1});
        assert_eq!(
            evaluate(&db, &request).unwrap()["input"]["value"]["value"],
            input
        );
        db.save(
            Role::Definition,
            &input,
            &Definition::Literal { value: json!(2) },
        )
        .unwrap();
        assert!(evaluate(&db, &request).unwrap().is_null());
    }
    #[test]
    fn sdk_module_capture_does_not_require_a_model_declaration() {
        let db = Store::memory().unwrap();
        evaluate(
            &db,
            &json!({"method":"lexical_put","path":"/sdk.lua","offset":0,"ordinal":1,
            "bindings":{"sdk":{"value":{"kind":"Module","value":"typeql"},"local":true},
                "model":{"value":{"kind":"Module","value":"project"},"local":true}}}),
        )
        .unwrap();
        assert!(matches!(
            lexical_object(&db, "/sdk.lua", 0, "sdk").unwrap(),
            super::super::LexicalObject::SdkModule
        ));
        assert!(matches!(
            lexical_object(&db, "/sdk.lua", 0, "model").unwrap(),
            super::super::LexicalObject::Value(None)
        ));
    }
    #[test]
    fn replacing_a_capture_discards_iterations_that_no_longer_execute() {
        let db = Store::memory().unwrap();
        for ordinal in 1..=3 {
            evaluate(&db, &json!({"method":"lexical_put","path":"/loop.lua","offset":0,"ordinal":ordinal,"bindings":{
                "name":{"value":{"kind":"Literal","value":ordinal},"local":true}
            }})).unwrap();
        }
        db.commit().unwrap();
        db.reset_request();
        db.begin().unwrap();
        evaluate(&db, &json!({"method":"lexical_put","path":"/loop.lua","offset":0,"ordinal":1,"bindings":{},"last":true})).unwrap();
        let first = evaluate(
            &db,
            &json!({"method":"lexical_get","path":"/loop.lua","offset":0,"ordinal":1}),
        )
        .unwrap();
        assert_eq!(first, json!({}));
        for ordinal in 2..=3 {
            assert!(evaluate(
                &db,
                &json!({"method":"lexical_get","path":"/loop.lua","offset":0,"ordinal":ordinal})
            )
            .unwrap()
            .is_null());
        }
    }

    #[test]
    fn lexical_imports_resolve_only_current_module_exports() {
        let db = Store::memory().unwrap();
        let member = db.allocate().unwrap();
        let group = db.allocate().unwrap();
        db.save(
            Role::Definition,
            &member,
            &Definition::Literal { value: json!(42) },
        )
        .unwrap();
        db.save(
            Role::Definition,
            &group,
            &Definition::Group {
                members: BTreeMap::from([("s:answer".into(), member)]),
            },
        )
        .unwrap();
        let module = db.selected_id(Role::Definition, "module:sample").unwrap();
        db.save(
            Role::Definition,
            &module,
            &Definition::Module {
                name: "sample".into(),
                path: "/sample.lua".into(),
                requires: Vec::new(),
                value: Some(group),
                inputs: Vec::new(),
                conservative: Vec::new(),
            },
        )
        .unwrap();
        assert_eq!(
            binding_object(&db, &ScopeValue::Module("sample".into())).unwrap(),
            Some(group)
        );
        let binding = ScopeValue::Member {
            module: "sample".into(),
            name: "answer".into(),
        };
        assert_eq!(binding_object(&db, &binding).unwrap(), Some(member));
        db.invalidate(&[module]).unwrap();
        assert_eq!(binding_object(&db, &binding).unwrap(), None);
    }

    #[test]
    fn a_project_container_tracks_member_ids_without_reading_member_contents() {
        let db = Store::memory().unwrap();
        let member = db.allocate().unwrap();
        let project = db.allocate().unwrap();
        let container: Definition = serde_json::from_value(json!({
            "kind":"Project","native_id":999,"name":"example","dialect":"snowflake",
            "namespaces":{},"declarations":{},"models":{"s:Item":member},
            "materializations":{},"reverse":{}
        }))
        .unwrap();
        db.save(
            Role::Definition,
            &member,
            &Definition::Literal { value: json!(1) },
        )
        .unwrap();
        db.save(Role::Definition, &project, &container).unwrap();
        let before = db.semantic_version(project).unwrap();
        db.commit().unwrap();
        db.reset_request();
        db.begin().unwrap();
        db.save(
            Role::Definition,
            &member,
            &Definition::Literal { value: json!(2) },
        )
        .unwrap();
        assert!(!db.invalidated(project).unwrap());
        db.save(Role::Definition, &project, &container).unwrap();
        assert_eq!(db.semantic_version(project).unwrap(), before);
        let mut replaced = container.clone();
        if let Definition::Project { models, .. } = &mut replaced {
            models.insert("s:Other".into(), member);
        }
        db.save(Role::Definition, &project, &replaced).unwrap();
        assert_ne!(db.semantic_version(project).unwrap(), before);
    }

    #[test]
    fn definition_read_checks_an_unchanged_proof_before_rejecting_it() {
        let db = Store::memory().unwrap();
        let id = db.allocate().unwrap();
        let body = Definition::Literal { value: json!(42) };
        db.save(Role::Definition, &id, &body).unwrap();
        db.commit().unwrap();
        db.reset_request();
        db.begin().unwrap();
        db.invalidate(&[id]).unwrap();
        assert!(db.invalidated(id).unwrap());
        let result = evaluate(&db, &json!({"method":"definition_get","id":id})).unwrap();
        assert_eq!(result["value"], 42);
        assert!(!db.invalidated(id).unwrap());
    }
    use serde_json::json;
    #[test]
    fn an_existing_stale_definition_is_preparing_not_an_unknown_object() {
        let db = Store::memory().unwrap();
        let input = db.allocate().unwrap();
        let id = db.allocate().unwrap();
        db.save(
            Role::Definition,
            &input,
            &Definition::Literal { value: json!(1) },
        )
        .unwrap();
        db.save(
            Role::Definition,
            &id,
            &Definition::Literal { value: json!(42) },
        )
        .unwrap();
        db.extend_dependencies(id, &[input]).unwrap();
        db.commit().unwrap();
        db.reset_request();
        db.begin().unwrap();
        db.save(
            Role::Definition,
            &input,
            &Definition::Literal { value: json!(2) },
        )
        .unwrap();
        assert!(matches!(
            evaluate(&db, &json!({"method":"definition_get","id":id})),
            Err(crate::CoreError::Preparing)
        ));
        assert!(matches!(
            evaluate(&db, &json!({"method":"definition_get","id":id+1})),
            Err(crate::CoreError::Invalid(_))
        ));
    }

    #[test]
    fn growing_a_project_does_not_invalidate_its_unchanged_metrics() {
        let db = Store::memory().unwrap();
        let native = db.allocate().unwrap();
        db.save(Role::Metric, &native, &"first".to_owned()).unwrap();
        let project = db.allocate().unwrap();
        let metric = db.allocate().unwrap();
        let mut body = json!({"kind":"Project","native_id":999,"name":"example","dialect":"snowflake","namespaces":{},"declarations":{},"models":{},"materializations":{},"reverse":{}});
        evaluate(
            &db,
            &json!({"method":"definition_put","id":project,"definition":body}),
        )
        .unwrap();
        evaluate(&db,&json!({"method":"definition_put","id":metric,"definition":{"kind":"Metric","native_id":native,"project":project}})).unwrap();
        let original_metric_hash = db.semantic_version(metric).unwrap();
        body["name"] = json!("expanded project");
        evaluate(
            &db,
            &json!({"method":"definition_put","id":project,"definition":body}),
        )
        .unwrap();
        assert!(db
            .load::<_, Definition>(Role::Definition, &metric)
            .unwrap()
            .is_some());
        assert_eq!(db.semantic_version(metric).unwrap(), original_metric_hash);
        // Change the native input in a subsequent unit; an unfinished
        // publication cohort deliberately protects its own assembled rows.
        db.commit().unwrap();
        db.reset_request();
        db.begin().unwrap();
        db.save(Role::Metric, &native, &"changed".to_owned())
            .unwrap();
        assert!(db
            .load::<_, Definition>(Role::Definition, &metric)
            .unwrap()
            .is_none());
        evaluate(&db,&json!({"method":"definition_put","id":metric,"definition":{"kind":"Metric","native_id":native,"project":project}})).unwrap();
        assert_ne!(db.semantic_version(metric).unwrap(), original_metric_hash);
    }
    #[test]
    fn presentation_reads_select_only_matching_bindings_and_track_renamed_members() {
        let db = Store::memory().unwrap();
        let root = db.allocate().unwrap();
        let group = db.allocate().unwrap();
        let target = db.allocate().unwrap();
        let other = db.allocate().unwrap();
        for (id, key, name) in [(target, "0", "Chosen"), (other, "1", "Unrelated")] {
            evaluate(
                &db,
                &json!({"method":"definition_put","id":id,"definition":{
                    "kind":"Dimension","key":key,"name":name,"named":true,"alias":false
                }}),
            )
            .unwrap();
        }
        evaluate(&db,&json!({"method":"definition_put","id":group,"definition":{"kind":"Group","members":{"s:Chosen":target,"s:Unrelated":other}}})).unwrap();
        evaluate(&db,&json!({"method":"definition_put","id":root,"definition":{"kind":"Group","members":{"s:base":group}}})).unwrap();
        evaluate(
            &db,
            &json!({"method":"registry_put","selector":"fixture","id":root}),
        )
        .unwrap();
        let before = db.reads.get();
        let rows = evaluate(
            &db,
            &json!({"method":"definition_visible","scope":group,"types":["0"]}),
        )
        .unwrap();
        assert_eq!(rows[0]["id"], target);
        assert_eq!(rows.as_array().unwrap().len(), 1);
        assert!(db.reads.get() - before <= 2);
        assert_eq!(
            evaluate(
                &db,
                &json!({"method":"definition_addresses","root":root,"target":target})
            )
            .unwrap(),
            json!(["base.Chosen"])
        );
        evaluate(&db,&json!({"method":"definition_put","id":group,"definition":{"kind":"Group","members":{"s:Renamed":target}}})).unwrap();
        evaluate(
            &db,
            &json!({"method":"registry_put","selector":"fixture","id":root}),
        )
        .unwrap();
        assert_eq!(
            evaluate(
                &db,
                &json!({"method":"definition_addresses","root":root,"target":target})
            )
            .unwrap(),
            json!(["base.Renamed"])
        );
        assert_eq!(
            evaluate(
                &db,
                &json!({"method":"definition_visible","scope":group,"types":["1"]})
            )
            .unwrap(),
            json!([])
        );
    }
}
