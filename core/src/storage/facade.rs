//! Durable SDK definitions. Only known SDK metadata crosses this boundary;
//! Lua closures, environments, metatables and arbitrary runtime tables do not.
use super::*;
use std::collections::BTreeMap;
pub(super) const PROJECT_DECLARATIONS: TableDefinition<(u64, u64), u64> =
    TableDefinition::new("projects.declarations");

#[derive(Clone, Serialize, Deserialize)]
pub struct Location {
    pub path: String,
    pub line: u64,
    first: Option<u64>,
    last: Option<u64>,
    #[serde(default)]
    main: bool,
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
            Some(Definition::Expression { syntax }) => {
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
                }))
            }
            _ => return Ok(None),
        }
    }
    Ok(None)
}
pub(super) fn lexical_object(
    db: &Store,
    path: &str,
    offset: u64,
    name: &str,
) -> Result<Option<u64>> {
    let offset = db.canonical_offset(path, offset)?;
    let selector = |ordinal| format!("lexical:{}:{path}:{offset}:{ordinal}", path.len());
    // Multiple observations of one probe require runtime disambiguation.
    if let Some(id) = db.find_selected_id(Role::Definition, &selector(2))? {
        if db.load::<_, Definition>(Role::Definition, &id)?.is_some() {
            return Ok(None);
        }
    }
    let Some(id) = db.find_selected_id(Role::Definition, &selector(1))? else {
        return Ok(None);
    };
    let Some(Definition::LexicalScope { bindings, .. }) = db.load(Role::Definition, &id)? else {
        return Ok(None);
    };
    Ok(bindings.get(name).and_then(|binding| match binding.value {
        ScopeValue::Object(id) => Some(id),
        _ => None,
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
    native_id: u64,
    name: String,
    kind: String,
    base: Option<u64>,
    parent: Option<u64>,
    properties: BTreeMap<String, Property>,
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
        source_hash: Option<String>,
        #[serde(default)]
        source_fingerprint: Option<String>,
        #[serde(default)]
        requires: Vec<String>,
        value: u64,
        inputs: Vec<u64>,
        #[serde(default)]
        declarations: Vec<u64>,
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
        native_id: u64,
        project: Option<u64>,
    },
    Expression {
        syntax: Syntax,
    },
    Function {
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
    Handle(u64),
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
    fn stored(&self, db: &Store, _: Role, key: &[u8]) -> Result<Self> {
        let mut definition = self.clone();
        if db.reference_only(decode::<u64>(key)?)? {
            if let Self::Project { declarations, .. } = &mut definition {
                // The per-declaration directory is authoritative for SDK
                // projects; their metadata never carries a second full map.
                declarations.clear();
            }
        }
        Ok(definition)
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
            Self::Project {
                native_id,
                namespaces,
                declarations,
                models,
                materializations,
                reverse,
                ..
            } => {
                ids.push(*native_id);
                if !reference_only {
                    ids.extend(namespaces.values());
                    ids.extend(declarations.values());
                    ids.extend(models.values());
                    ids.extend(materializations.values());
                    for r in reverse.values() {
                        ids.extend([r.target, r.from, r.model]);
                    }
                }
            }
            Self::Group { members } => {
                if !reference_only {
                    ids.extend(members.values());
                }
            }
            Self::Registry { value, inputs, .. } => {
                ids.push(*value);
                ids.extend(inputs);
            }
            Self::Module {
                value,
                inputs,
                declarations,
                ..
            } => {
                ids.push(*value);
                ids.extend(inputs);
                ids.extend(declarations);
            }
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
            Self::Expression { syntax: s } => {
                if let Some(location) = &s.definition {
                    ids.push(db.file(&location.path, None)?);
                }
                ids.extend([s.source, s.domain, s.native_id].into_iter().flatten());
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
                            if let Some(Definition::Expression { syntax }) =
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
                Definition::Expression { syntax } => {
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
        "definition_semantic_id" => {
            let target = request["target"]
                .as_u64()
                .ok_or("missing semantic target")?;
            for id in directory(db, target, "\0ns:identity")? {
                if let Some(Definition::NamespaceEntry {
                    semantic_id: Some(id),
                    ..
                }) = db.load(Role::Definition, &id)?
                {
                    return Ok(json!(id));
                }
            }
            Ok(Value::Null)
        }
        "namespace_index_put" => {
            let scope = request["scope"]
                .as_u64()
                .ok_or("missing namespace index scope")?;
            let prefix = "\0ns:";
            db.write(|tx| {
                let mut names = tx
                    .open_multimap_table(NAMES)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                let keys = names
                    .range((scope, prefix)..(scope, "\0ns;"))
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
            for row in request["entries"]
                .as_array()
                .ok_or("missing namespace links")?
            {
                let target = row["id"].as_u64().ok_or("missing namespace link target")?;
                let path = row["path"].as_str().ok_or("missing namespace link path")?;
                let relation = row["relation"]
                    .as_str()
                    .ok_or("missing namespace link relation")?;
                let selector = format!("namespace-link:{scope}:{relation}:{target}:{path}");
                let id = db.selected_id(Role::Definition, &selector)?;
                let name = row["name"].as_str().ok_or("missing namespace link name")?;
                let namespace = row["namespace"].as_str().ok_or("missing namespace name")?;
                db.save(
                    Role::Definition,
                    &id,
                    &Definition::NamespaceEntry {
                        target,
                        namespace: namespace.into(),
                        name: name.into(),
                        path: path.into(),
                        semantic_id: row["semantic_id"].as_str().map(str::to_owned),
                        definition: serde_json::from_value(row["definition"].clone())
                            .map_err(|e| crate::CoreError::Storage(e.to_string()))?,
                    },
                )?;
                directory_insert(db, scope, &format!("\0ns:{relation}"), id)?;
                if row["semantic_id"].is_string() {
                    directory_insert(db, target, "\0ns:identity", id)?;
                }
                if relation == "metadata" {
                    directory_insert(db, scope, &format!("\0ns:metadata:{target}"), id)?;
                } else {
                    for key in [
                        name.to_owned(),
                        format!("{namespace}.{name}"),
                        path.trim_start_matches("namespaces.").into(),
                    ] {
                        directory_insert(db, scope, &format!("\0ns:{relation}:name:{key}"), id)?;
                    }
                    if let Some(sid) = row["semantic_id"].as_str() {
                        directory_insert(
                            db,
                            scope,
                            &format!("\0ns:{relation}:semantic:{sid}"),
                            id,
                        )?;
                    }
                }
            }
            directory_insert(db, scope, "\0ns:ready", scope)?;
            Ok(json!(true))
        }
        "namespace_index_get" => {
            let scope = request["scope"]
                .as_u64()
                .ok_or("missing namespace index scope")?;
            if directory(db, scope, "\0ns:ready")?.is_empty() {
                return Ok(Value::Null);
            }
            let relation = request["relation"].as_str().unwrap_or("scoped");
            let key = if let Some(target) = request["target"].as_u64() {
                format!("\0ns:metadata:{target}")
            } else if let Some(name) = request["name"].as_str() {
                format!("\0ns:{relation}:name:{name}")
            } else if let Some(id) = request["semantic_id"].as_str() {
                format!("\0ns:{relation}:semantic:{id}")
            } else {
                format!("\0ns:{relation}")
            };
            let mut entries = Vec::new();
            for id in directory(db, scope, &key)? {
                if let Some(Definition::NamespaceEntry {
                    target,
                    namespace,
                    name,
                    path,
                    semantic_id,
                    definition,
                }) = db.load(Role::Definition, &id)?
                {
                    entries.push(json!({"id":target,"namespace":namespace,"name":name,"path":path,"semantic_id":semantic_id,"definition":definition}));
                }
            }
            Ok(json!(entries))
        }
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
                    if seen.insert((target, name.clone())) {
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
            let name = request["name"].as_str().ok_or("missing declaration name")?;
            let selector = format!("declarations:{}:{path}:{name}", path.len());
            let Some(id) = db.find_selected_id(Role::Definition, &selector)? else {
                return Ok(json!([]));
            };
            let members = match db.load(Role::Definition, &id)? {
                Some(Definition::Group { members }) => members,
                None => return Ok(json!([])),
                _ => return Err("invalid declaration directory".into()),
            };
            let mut current = Vec::new();
            for id in members.values() {
                if db.load::<_, Definition>(Role::Definition, id)?.is_some() {
                    current.push(*id);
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
                let bindings = match db.load(Role::Definition, &id)? {
                    Some(Definition::LexicalScope { bindings, .. }) => bindings,
                    None => return Ok(Value::Null),
                    _ => return Err("invalid lexical scope row".into()),
                };
                db.observe_saved_inputs(&[id])?;
                serde_json::to_value(bindings).map_err(|e| crate::CoreError::Storage(e.to_string()))
            } else {
                let bindings =
                    serde_json::from_value(request["bindings"].clone()).map_err(|e| {
                        crate::CoreError::Storage(format!("invalid lexical bindings: {e}"))
                    })?;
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
                if request["members"].is_array() {
                    db.replace_project_members(id, &request["members"])?;
                }
                if let Some(outputs) = request["outputs"].as_array() {
                    db.replace_outputs(
                        id,
                        &outputs.iter().filter_map(Value::as_u64).collect::<Vec<_>>(),
                    )?;
                }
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
                        if let Some(Definition::Expression { syntax }) =
                            db.load(Role::Definition, &decl)?
                        {
                            if let Some(name) = syntax.name {
                                directory_insert(db, id, &format!("\0catalog:{name}"), decl)?;
                            }
                        }
                    }
                }
                if let Definition::Expression { syntax } = &definition {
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
                                        body: Definition::Expression { syntax: old },
                                        deleted: false,
                                        ..
                                    }) = old
                                    {
                                        if syntax.native_id.is_some()
                                            && old.native_id == syntax.native_id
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
        "project_declarations" => {
            let project = request["project"].as_u64().ok_or("missing project")?;
            read!(db, tx, {
                let table = tx
                    .open_table(PROJECT_DECLARATIONS)
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                if let Some(native) = request["native"].as_u64() {
                    return Ok(table
                        .get((project, native))
                        .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                        .map(|r| json!(r.value()))
                        .unwrap_or(Value::Null));
                }
                let mut declarations = serde_json::Map::new();
                for row in table
                    .range((project, 0)..=(project, u64::MAX))
                    .map_err(|e| crate::CoreError::Storage(e.to_string()))?
                {
                    let (key, id) = row.map_err(|e| crate::CoreError::Storage(e.to_string()))?;
                    declarations.insert(key.value().1.to_string(), json!(id.value()));
                }
                Ok(Value::Object(declarations))
            })
        }
        "definition_get" | "definition_handle" => {
            let id = request["id"].as_u64().ok_or("missing definition ID")?;
            let definition = if request["method"] == "definition_handle" {
                // A construction argument addresses a project, not its current
                // catalogue. Restoring that identity must not require the
                // recipe's own outputs to become current first.
                let (_, bytes) = db
                    .record_bytes(Role::Definition, &id)?
                    .ok_or("missing SDK construction handle")?;
                let row: Record<Definition> = decode(&bytes)?;
                if row.deleted || !matches!(row.body, Definition::Project { .. }) {
                    return Err("invalid SDK construction handle".into());
                }
                row.body
            } else {
                db.load::<_, Definition>(Role::Definition, &id)?
                    .ok_or_else(|| {
                        crate::CoreError::Invalid(format!("missing current SDK definition {id}"))
                    })?
            };
            let mut value = serde_json::to_value(definition)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            if matches!(value["kind"].as_str(), Some("Project" | "Namespace")) {
                db.project_members(
                    value["native_id"].as_u64().ok_or("invalid project")?,
                    &mut value,
                )?;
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
    use serde_json::json;
    #[test]
    fn construction_handles_restore_project_identity_without_reviving_values() {
        let db = Store::memory().unwrap();
        let project = db.allocate().unwrap();
        evaluate(
            &db,
            &json!({"method":"definition_put","id":project,"reference_only":true,"definition":{
                "kind":"Project","native_id":999,"name":"example","dialect":"snowflake",
                "namespaces":{},"declarations":{},"models":{},"materializations":{},"reverse":{}
            }}),
        )
        .unwrap();
        db.invalidate(&[project]).unwrap();
        assert!(evaluate(&db, &json!({"method":"definition_get","id":project})).is_err());
        let handle = evaluate(&db, &json!({"method":"definition_handle","id":project})).unwrap();
        assert_eq!(handle["native_id"], 999);
        assert!(db.invalidated(project).unwrap());
        let literal = db.allocate().unwrap();
        evaluate(&db, &json!({"method":"definition_put","id":literal,"definition":{"kind":"Literal","value":1}})).unwrap();
        assert!(evaluate(&db, &json!({"method":"definition_handle","id":literal})).is_err());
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
