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
    let Some(Definition::LexicalScope { bindings, .. }) = db.load(Role::Definition, &id)? else {
        return Ok(LexicalObject::Uncaptured);
    };
    // A disposable table's captured shape is safe; its private members are not.
    if bindings
        .get(name)
        .is_some_and(|b| b.container == Some(true) && b.value.temporary())
    {
        return Ok(LexicalObject::Container);
    }
    if bindings.values().any(|binding| binding.value.temporary()) {
        return Ok(LexicalObject::Uncaptured);
    }
    if matches!(bindings.get(name).map(|b| &b.value), Some(ScopeValue::Module(module)) if module == "typeql")
    {
        return Ok(LexicalObject::SdkModule);
    }
    let id = bindings
        .get(name)
        .map(|b| binding_object(db, &b.value))
        .transpose()?
        .flatten();
    Ok(LexicalObject::Value(id))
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
    #[serde(default,skip_serializing_if="Option::is_none")]
    memo_name: Option<CellNameKey>,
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
    },
    Module {
        name: String,
        path: String,
        code: String,
        exports: Vec<CellNameKey>,
        #[serde(default)]
        barrier_reads: Vec<super::cells::users::ModuleRead>,
        #[serde(default)]
        requires: Vec<String>,
        value: Option<u64>,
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
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct ScopeBinding {
    value: ScopeValue,
    local: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    temporary_store: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    container: Option<bool>,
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
}
impl Definition {
    /// Proven declaration provenance, never a search for an alias by CellId.
    pub(super) fn memo_reference(&self,db:&Store)->Result<Option<CellInput>> {
        let cell=match self {
            Self::NamespaceEntry{namespace,name,..}=>return Ok(Some(CellInput::Name(CellNameKey{namespace:namespace.clone(),name:name.clone()}))),
            Self::Expression{cell:Some(cell),syntax}=>{
                if let Some(name)=&syntax.memo_name {return Ok(Some(CellInput::Name(name.clone())));}
                if syntax.declaration {
                    if let (Some(domain),Some(name))=(syntax.domain,syntax.name.as_ref()) {
                        if let Some((_,bytes))=db.record_bytes(Role::Definition,&domain)? {
                            if let Self::Dimension{cell:Some(domain),..}=decode::<Record<Self>>(&bytes)?.body {
                                return Ok(Some(CellInput::Name(CellNameKey{namespace:domain,name:name.clone()})));
                            }
                        }
                    }
                }
                cell.clone()
            }
            Self::Dimension{cell:Some(cell),key,..}=>{
                use crate::semantic_plan::identity::BaseIdentity;
                if let Ok(identity)=BaseIdentity::from_key(key) {
                    let name=match identity {BaseIdentity::Declared(key)=>CellNameKey{namespace:key.namespace,name:key.name},BaseIdentity::Builtin(kind)=>CellNameKey{namespace:"@sdk".into(),name:kind.name().into()}};
                    if db.cell_candidates(&name.namespace,&name.name)?.iter().any(|value|value.cell.0==*cell){return Ok(Some(CellInput::Name(name)))}
                }
                cell.clone()
            }
            Self::Metric{cell:Some(cell),..}|Self::Error{cell,..}=>cell.clone(),
            Self::Dimension{key,..}=>return crate::context::with(|c|{
                if !std::ptr::eq(db,c.store.as_ref()){return Err(crate::CoreError::Invalid("memo output belongs to another store".into()))}
                Ok(Some(CellInput::Cell(c.module_graph.borrow().type_cell(key)?)))
            }),
            _=>return Ok(None),
        };
        Ok(Some(CellInput::Cell(CellId(cell))))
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
fn member_presentations(
    db: &Store,
    scope: u64,
    name: Option<&str>,
    target: Option<u64>,
) -> Result<Vec<(u64, String, String)>> {
    let mut entries = Vec::new();
    let key = name
        .map(|name| format!("\0catalog:{name}"))
        .unwrap_or_else(|| "\0catalog".into());
    let owners = target.map_or("\0catalog", |_| "\0members");
    for id in directory(db, scope, owners)? {
        let Some(Definition::Presentation {
            target: owner,
            path,
            ..
        }) = db.load(Role::Definition, &id)?
        else {
            continue;
        };
        for id in directory(db, owner, &key)? {
            if target.is_some_and(|target| target != id) {
                continue;
            }
            if let Some(Definition::Expression { syntax, .. }) = db.load(Role::Definition, &id)? {
                if syntax.declaration {
                    if let Some(name) = syntax.name {
                        entries.push((id, name.clone(), format!("{path}.{name}")));
                    }
                }
            }
        }
    }
    Ok(entries)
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
        match definition {
            Definition::Group { members } | Definition::Namespace { members, .. } => todo.extend(members.values().copied()),
            Definition::Module { value: Some(value), .. } | Definition::Registry { value, .. } => todo.push(value),
            _ => {}
        }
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
            if let Some(Definition::Expression { syntax, .. }) =
                db.load(Role::Definition, &target)?
            {
                if syntax.declaration {
                    paths.extend(
                        member_presentations(db, root, syntax.name.as_deref(), Some(target))?
                            .into_iter()
                            .map(|(_, _, path)| path),
                    );
                }
            }
            paths.dedup();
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
            let name = request["name"].as_str();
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
                let name = name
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
                    entries.push((target, name, path));
                }
            }
            if !request["types"].is_array() {
                entries.extend(member_presentations(db, scope, name, None)?);
            }
            let mut visible = Vec::new();
            for (target, name, path) in entries {
                if seen.insert((target, name.clone())) {
                    visible.push(json!({"id":target,"name":name,"path":path}));
                }
            }
            Ok(json!(visible))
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
            let id = db.intern_handle("lexical-map", &members)?;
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
                db.save_batch(
                    Role::Definition,
                    &[(
                        &id,
                        &Definition::LexicalScope {
                            path: path.into(),
                            offset,
                            ordinal,
                            bindings,
                        },
                    )],
                )?;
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
                Ok(json!(result))
            } else {
                let id = db.selected_id(Role::Definition, &selector)?;
                db.save(
                    Role::Definition,
                    &id,
                    &Definition::Application {
                        function_id,
                        arguments,
                        result: request["result"]
                            .as_u64()
                            .ok_or("missing application result")?,
                    },
                )?;
                Ok(json!(true))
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
            if let Some(value)=crate::context::with(|c| std::ptr::eq(c.store.as_ref(),db).then(||c.views.borrow().get(&id).cloned()).flatten()) { return Ok(value); }
            let definition = db.record_bytes(Role::Definition, &id)?
                .map(|(_, bytes)| decode::<Record<Definition>>(&bytes))
                .transpose()?.filter(|row| !row.deleted).map(|row| row.body)
                .ok_or_else(|| crate::CoreError::Invalid(format!("missing SDK definition {id}")))?;
            let mut value = serde_json::to_value(definition)
                .map_err(|e| crate::CoreError::Storage(e.to_string()))?;
            if value["kind"] == "Project" {
                value = db.cell_project_view(value)?;
            }
            if value["kind"] == "Namespace" {
                value = db.cell_namespace_view(value)?;
            }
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
            let selector = request["selector"]
                .as_str()
                .ok_or("missing registry selector")?;
            let id = db.selected_id(Role::Definition, selector)?;
            let value = request["id"].as_u64().ok_or("missing registry ID")?;
            let definition = Definition::Registry {
                value,
                factory_id: request["factory_id"].as_u64(),
            };
            db.save(Role::Definition, &id, &definition)?;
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
            db.observe_module_sources(selector)?;
            Ok(json!(value))
        }
        _ => Err("unknown SDK definition operation".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
                code: String::new(),
                exports: Vec::new(),
                barrier_reads: vec![],
                requires: Vec::new(),
                value: Some(group),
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
        db.delete_object(module).unwrap();
        assert_eq!(binding_object(&db, &binding).unwrap(), None);
    }




    use serde_json::json;


    #[test]
    #[ignore = "step 4: restore presentation member selection through current names and lexical scopes"]
    fn presentation_reads_select_only_matching_bindings_and_track_renamed_members() {
        let db = Store::memory().unwrap();
        let root = db.allocate().unwrap();
        let group = db.allocate().unwrap();
        let target = db.allocate().unwrap();
        let other = db.allocate().unwrap();
        let member = db.allocate().unwrap();
        let query = |request| evaluate(&db, &request).unwrap();
        let put = |id, definition| {
            query(json!({"method":"definition_put","id":id,"definition":definition}))
        };
        put(
            member,
            json!({"kind":"Expression","syntax":{"value":target,"dtype":other,"source":target,"domain":target,"name":"shared","declaration":true}}),
        );
        for (id, key, name) in [(target, "0", "Chosen"), (other, "1", "Unrelated")] {
            // The same member can be visible through an inherited/lifted catalogue.
            put(
                id,
                json!({"kind":"Dimension","key":key,"name":name,"named":true,"alias":false,"owner":{"catalog":[member]}}),
            );
        }
        put(
            group,
            json!({"kind":"Namespace","project":0,"native_id":0,"name":"exports","imports":[],"definitions":{},"members":{"s:Chosen":target,"s:Unrelated":other}}),
        );
        put(root, json!({"kind":"Group","members":{"s:base":group}}));
        query(json!({"method":"registry_put","selector":"fixture","id":root}));
        let before = db.reads.get();
        let rows = query(json!({"method":"definition_visible","scope":group,"types":["0"]}));
        assert_eq!(rows[0]["id"], target);
        assert_eq!(rows.as_array().unwrap().len(), 1);
        assert!(db.reads.get() - before <= 2);
        let addresses =
            |id| query(json!({"method":"definition_addresses","root":root,"target":id}));
        assert_eq!(addresses(target), json!(["base.Chosen"]));
        assert_eq!(
            addresses(member),
            json!(["base.Chosen.shared", "base.Unrelated.shared"])
        );
        let path = "base.Chosen.shared";
        let selector = format!("presentation:{root}:{}:{path}", path.len());
        assert!(db
            .find_selected_id(Role::Definition, &selector)
            .unwrap()
            .is_none());
        let visible = query(json!({"method":"definition_visible","scope":group,"name":"shared"}));
        assert_eq!(visible.as_array().unwrap().len(), 1);
        assert_eq!(visible[0]["id"], member);
        put(
            root,
            json!({"kind":"Group","members":{"s:alias":group,"s:base":group}}),
        );
        query(json!({"method":"registry_put","selector":"fixture","id":root}));
        assert_eq!(addresses(member).as_array().unwrap().len(), 4);
        put(
            group,
            json!({"kind":"Group","members":{"s:Renamed":target}}),
        );
        query(json!({"method":"registry_put","selector":"fixture","id":root}));
        let mut paths = addresses(member).as_array().unwrap().clone();
        paths.sort_by_key(|path| path.as_str().unwrap().to_owned());
        assert_eq!(
            paths,
            vec![json!("alias.Renamed.shared"), json!("base.Renamed.shared")]
        );
        assert_eq!(
            query(json!({"method":"definition_visible","scope":group,"types":["1"]})),
            json!([])
        );
        put(
            target,
            json!({"kind":"Dimension","key":"0","name":"Chosen","named":true,"alias":false,"owner":{"catalog":[]}}),
        );
        query(json!({"method":"registry_put","selector":"fixture","id":root}));
        assert_eq!(addresses(member), json!([]));
        assert_eq!(
            query(json!({"method":"definition_visible","scope":group,"name":"shared"})),
            json!([])
        );
    }
}
