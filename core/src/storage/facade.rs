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
    value: Option<u64>,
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
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display_view: Option<crate::scope::Import>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        display_dimension: Option<CellInput>,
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
        #[serde(default,skip_serializing_if="Option::is_none")]
        name_reference: Option<CellNameKey>,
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
        #[serde(default,skip_serializing_if="Option::is_none")]
        name_reference: Option<CellNameKey>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cell: Option<String>,
        syntax: Syntax,
    },
    Error {
        #[serde(default,skip_serializing_if="Option::is_none")]
        name_reference: Option<CellNameKey>,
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
impl Definition {
    pub(super) fn name_reference(&self)->Option<&CellNameKey> {match self {Self::Dimension{name_reference,..}|Self::Expression{name_reference,..}|Self::Error{name_reference,..}=>name_reference.as_ref(),_=>None}}
    /// Proven declaration provenance, never a search for an alias by CellId.
    pub(super) fn memo_reference(&self,db:&Store)->Result<Option<CellInput>> {
        if let Some(source)=self.name_reference() {return Ok(Some(CellInput::Name(source.clone())))}
        let cell=match self {
            Self::NamespaceEntry{namespace,name,..}=>return Ok(Some(CellInput::Name(CellNameKey{domain:None,namespace:namespace.clone(),name:name.clone()}))),
            Self::Expression{cell:Some(cell),syntax,..}=>{
                if let Some(name)=&syntax.memo_name {return Ok(Some(CellInput::Name(name.clone())));}
                if syntax.declaration {
                    let formula=db.cell_formula(&CellId(cell.clone()))?.ok_or("memo declaration has no immutable formula")?;
                    let key:crate::semantic_plan::identity::MetricDeclKey=serde_json::from_value(formula.literals["declaration"].clone()).map_err(|error|crate::CoreError::Internal(format!("memo declaration has no namespace identity: {error}")))?;
                    return Ok(Some(CellInput::Name(CellNameKey{domain:None,namespace:key.namespace,name:key.name})));
                }
                cell.clone()
            }
            Self::Dimension{cell:Some(cell),key,..}=>{
                use crate::semantic_plan::identity::BaseIdentity;
                if let Ok(identity)=BaseIdentity::from_key(key) {
                    let name=match identity {BaseIdentity::Declared(key)=>CellNameKey{domain:None,namespace:key.namespace,name:key.name},BaseIdentity::Builtin(kind)=>CellNameKey{domain:None,namespace:"@sdk".into(),name:kind.name().into()}};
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
    fn stored(&self, db: &Store, _: Role, _: &[u8]) -> Result<Self> {
        let mut value=self.clone();
        match &mut value {
            Self::Project{namespaces,namespace_order,declarations,models,materializations,reverse,..}=>{
                namespaces.clear();namespace_order.clear();declarations.clear();models.clear();materializations.clear();reverse.clear();
            }
            Self::Namespace{name,members,definitions,..}=>{
                for (name,_) in db.cell_members(name)? {members.remove(&format!("s:{name}"));definitions.remove(&name);}
            }
            _=>{}
        }
        Ok(value)
    }
    fn restored(body: Self, _: &Store, _: Role, _: u64, _: &[u8]) -> Result<Self> {
        Ok(body)
    }

}
/// Native physical declarations keep their explicit owner catalogue until 5.1.
/// This is the input metadata itself, never a second persisted catalogue index.
fn native_catalog(db:&Store,scope:u64,name:Option<&str>)->Result<Vec<u64>> {
    let Some(Definition::Dimension{owner:Some(owner),..})=db.load(Role::Definition,&scope)? else {return Ok(vec![])};
    let mut result=Vec::new();
    for id in owner.catalog {
        if let Some(name)=name {
            if !matches!(db.load(Role::Definition,&id)?,Some(Definition::Expression{syntax,..}) if syntax.name.as_deref()==Some(name)) {continue;}
        }
        result.push(id);
    }
    Ok(result)
}
/// Current Names supply logical members; retained containers hold ordinary Lua
/// code/data only. Walking them is a read, with no Presentation objects/index.
fn members(db:&Store,id:u64)->Result<Option<BTreeMap<String,u64>>> {
    Ok(match db.load(Role::Definition,&id)? {
        Some(Definition::Namespace{name,members:mut values,..})=>{
            for (name,binding) in db.cell_members(&name)? {
                if let Some(id)=binding.metadata["facade"].as_u64() {values.insert(format!("s:{name}"),id);}
            }
            Some(values)
        }
        Some(Definition::Group{members})=>Some(members),
        Some(Definition::Project{..})=>Some(db.cell_members(PROJECT_NAMESPACES)?.into_iter()
            .filter_map(|(name,binding)|binding.metadata["facade"].as_u64().map(|id|(format!("s:{name}"),id))).collect()),
        _=>None,
    })
}
fn label(key:&str)->&str {key.strip_prefix("s:").or_else(||key.strip_prefix("n:")).unwrap_or(key)}
fn addresses(db:&Store,root:u64,target:u64)->Result<Vec<String>> {
    fn visit(db:&Store,id:u64,target:u64,path:String,active:&mut HashSet<u64>,out:&mut Vec<String>)->Result<()> {
        if id==target && !path.is_empty() {out.push(path.clone());}
        if !active.insert(id) {return Ok(())}
        if let Some(members)=members(db,id)? {
            for (name,id) in members {let name=label(&name);let path=if path.is_empty(){name.into()}else{format!("{path}.{name}")};visit(db,id,target,path,active,out)?;}
        }
        for member in native_catalog(db,id,None)? {
            if member==target {if let Some(Definition::Expression{syntax,..})=db.load(Role::Definition,&member)? {
                if let Some(name)=syntax.name {out.push(if path.is_empty(){name}else{format!("{path}.{name}")});}
            }}
        }
        active.remove(&id);Ok(())
    }
    let mut paths=Vec::new();visit(db,root,target,String::new(),&mut HashSet::new(),&mut paths)?;
    paths.sort();paths.dedup();Ok(paths)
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
        "definition_addresses" => Ok(json!(addresses(db,
            request["root"].as_u64().ok_or("missing registry")?,
            request["target"].as_u64().ok_or("missing address target")?)?)),
        "definition_visible" => {
            let scope=request["scope"].as_u64().ok_or("missing visible scope")?;
            let Some(members)=members(db,scope)? else {return Ok(Value::Null)};
            let mut visible=BTreeMap::new();
            for (name,id) in members {
                let name=label(&name);
                let selected=if let Some(types)=request["types"].as_array() {
                    matches!(db.load(Role::Definition,&id)?,Some(Definition::Dimension{key,..}) if types.iter().any(|value|value.as_str()==Some(key.as_str())))
                } else {request["name"].as_str().is_none_or(|wanted|wanted==name)};
                if selected {visible.insert((id,name.to_owned()),json!({"id":id,"name":name,"path":name}));}
                if !request["types"].is_array() {
                    for member in native_catalog(db,id,request["name"].as_str())? {
                        if let Some(Definition::Expression{syntax,..})=db.load(Role::Definition,&member)? {if let Some(field)=syntax.name {
                            visible.entry((member,field.clone())).or_insert_with(||json!({"id":member,"name":field,"path":format!("{name}.{field}")}));
                        }}
                    }
                }
            }
            Ok(json!(visible.into_values().collect::<Vec<_>>()))
        },
        "definition_catalog" => Ok(json!(native_catalog(db,
            request["scope"].as_u64().ok_or("missing catalog scope")?,request["name"].as_str())?)),
        "declarations_get" => {
            let path=db.canonical_file_path(request["path"].as_str().ok_or("missing declaration file")?);
            let mut current=BTreeSet::new();
            for (owner,_) in db.regions_for_file(&path)? {
                match decode::<source::RegionOwner>(&owner)? {
                    source::RegionOwner::Name{key,declared_by} => {
                        if request["name"].as_str().is_some_and(|name|name!=key.name) {continue;}
                        for candidate in db.cell_candidates(&key.namespace,&key.storage_name())? {
                            if candidate.metadata["declared_by"].as_str().unwrap_or("")==declared_by {
                                if let Some(id)=candidate.metadata["facade"].as_u64() {current.insert(id);}
                            }
                        }
                    }
                    source::RegionOwner::Object(id) => {
                        if let Some(Definition::Expression{syntax,cell:None,..})=db.load(Role::Definition,&id)? {
                            if syntax.declaration && request["name"].as_str().is_none_or(|name|syntax.name.as_deref()==Some(name)) {current.insert(id);}
                        }
                    }
                }
            }
            Ok(json!(current))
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

    use serde_json::json;


    #[test]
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
        let before = db.stats();
        let rows = query(json!({"method":"definition_visible","scope":group,"types":["0"]}));
        assert_eq!(rows[0]["id"], target);
        assert_eq!(rows.as_array().unwrap().len(), 1);
        assert_eq!(db.stats()["writes"],before["writes"]);
        assert_eq!(db.stats()["object_writes"],before["object_writes"]);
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
