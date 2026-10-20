//! Durable SDK definitions. Only known SDK metadata crosses this boundary;
//! Lua closures, environments, metatables and arbitrary runtime tables do not.
use super::*;
use std::collections::BTreeMap;

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Location {
    path: String,
    line: u64,
    first: Option<u64>,
    last: Option<u64>,
    #[serde(default)]
    main: bool,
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
struct TypeMetadata {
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
struct TypeView {
    parent: Option<u64>,
    left: Option<u64>,
    right: Option<u64>,
    primitive: Option<u64>,
    negated: Option<u64>,
    parts: Option<Vec<u64>>,
    fields: Option<Vec<TypeFieldView>>,
}
#[derive(Clone, Default, Serialize, Deserialize)]
struct DimensionView {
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
struct Syntax {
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
    component: Option<u64>,
    projection: Option<BTreeMap<String, u64>>,
    #[serde(default)]
    components: Vec<u64>,
}
#[derive(Clone, Serialize, Deserialize)]
struct LiteralVariant {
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
struct Documentation {
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
    #[serde(default)]
    parameters: BTreeMap<String, ParameterDocumentation>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Reverse {
    mode: String,
    target: u64,
    from: u64,
    model: u64,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind")]
enum Definition {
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
        name: String,
        definition: Option<Location>,
        description: Option<String>,
        alias: bool,
        #[serde(default)]
        named: bool,
        #[serde(default)]
        filtered: bool,
        literal_variants: Option<Vec<LiteralVariant>>,
        owner: Option<DimensionView>,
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
enum Argument {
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
struct ScopeBinding {
    value: ScopeValue,
    local: bool,
}
#[derive(Clone, Serialize, Deserialize)]
struct CallableBinding {
    start: usize,
    end: usize,
    offset: u64,
    method: bool,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value")]
enum ScopeValue {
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
    fn stored(&self, _: &Store, _: Role, _: &[u8]) -> Result<Self> {
        Ok(self.clone())
    }
    fn restored(body: Self, _: &Store, _: Role, _: u64, _: &[u8]) -> Result<Self> {
        Ok(body)
    }
    fn dependencies(&self, db: &Store, _: Role, _: &[u8]) -> Result<Vec<u64>> {
        let mut ids = Vec::new();
        match self {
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
                ids.extend(namespaces.values());
                ids.extend(declarations.values());
                ids.extend(models.values());
                ids.extend(materializations.values());
                for r in reverse.values() {
                    ids.extend([r.target, r.from, r.model]);
                }
            }
            Self::Group { members } => ids.extend(members.values()),
            Self::Namespace {
                project,
                native_id,
                members,
                ..
            } => {
                ids.extend([*project, *native_id]);
                ids.extend(members.values());
            }
            Self::Dimension {
                key,
                owner,
                metadata,
                shape,
                canonical,
                ..
            } => {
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
                            o.project,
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
            Self::Metric { native_id, project } => {
                ids.push(*native_id);
                ids.extend(project);
            }
            Self::Expression { syntax: s } => {
                ids.extend(
                    [s.project, s.source, s.domain, s.native_id]
                        .into_iter()
                        .flatten(),
                );
                ids.extend([s.value, s.dtype]);
                ids.extend([s.decl, s.component].into_iter().flatten());
                ids.extend(s.components.iter());
                if let Some(p) = &s.projection {
                    ids.extend(p.values());
                }
            }
            Self::Function { path, .. } => {
                ids.push(db.file(path, None)?);
            }
            Self::Literal { .. } => {}
            Self::Fact { dtype, .. } => ids.push(*dtype),
            Self::Application {
                function_id,
                arguments,
                result,
            } => {
                ids.extend([*function_id, *result]);
                for arg in arguments {
                    arg.references(&mut ids);
                }
            }
        }
        Ok(ids)
    }
}
pub(super) fn evaluate(db: &Store, request: &serde_json::Value) -> Result<serde_json::Value> {
    use serde_json::{json, Value};
    match request["method"].as_str().unwrap_or("") {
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
            let Some(Definition::Group { members }) = db.load(Role::Definition, &id)? else {
                return Err("invalid declaration directory".into());
            };
            Ok(json!(members.values().collect::<Vec<_>>()))
        }
        "lexical_map_put" => {
            let members: BTreeMap<String, ScopeValue> =
                serde_json::from_value(request["members"].clone())
                    .map_err(|e| format!("invalid lexical map: {e}"))?;
            let id = db.identity("lexical-map", &members, false)?;
            db.save(Role::Definition, &id, &Definition::LexicalMap { members })?;
            Ok(json!(id))
        }
        "lexical_get" | "lexical_put" => {
            let path = request["path"].as_str().ok_or("missing lexical path")?;
            let offset = request["offset"].as_u64().ok_or("missing lexical offset")?;
            let ordinal = request["ordinal"]
                .as_u64()
                .filter(|n| (1..=8).contains(n))
                .ok_or("invalid lexical occurrence")?;
            let selector = format!("lexical:{}:{path}:{offset}:{ordinal}", path.len());
            if request["method"] == "lexical_get" {
                let Some(id) = db.find_selected_id(Role::Definition, &selector)? else {
                    return Ok(Value::Null);
                };
                let Some(Definition::LexicalScope { bindings, .. }) =
                    db.load(Role::Definition, &id)?
                else {
                    return Err("invalid lexical scope row".into());
                };
                serde_json::to_value(bindings).map_err(|e| e.to_string())
            } else {
                let bindings = serde_json::from_value(request["bindings"].clone())
                    .map_err(|e| format!("invalid lexical bindings: {e}"))?;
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
                Ok(json!(true))
            }
        }
        "registry_forget" => {
            let selector = request["selector"]
                .as_str()
                .ok_or("missing registry selector")?;
            db.write(|tx| {
                if tx
                    .open_table(SELECTORS)
                    .map_err(|e| e.to_string())?
                    .remove((Role::Definition as u8, selector))
                    .map_err(|e| e.to_string())?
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
            let arguments: Vec<Argument> =
                serde_json::from_value(request["arguments"].clone()).map_err(|e| e.to_string())?;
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
        "definition_put" => {
            let id = request["id"].as_u64().ok_or("missing definition ID")?;
            let definition: Definition = serde_json::from_value(request["definition"].clone())
                .map_err(|e| format!("invalid SDK definition: {e}"))?;
            db.save(Role::Definition, &id, &definition)?;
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
                        let mut members = match db.load(Role::Definition, &directory)? {
                            Some(Definition::Group { members }) => members,
                            None => BTreeMap::new(),
                            _ => return Err("invalid declaration directory".into()),
                        };
                        members.insert(id.to_string(), id);
                        db.save(Role::Definition, &directory, &Definition::Group { members })?;
                    }
                }
            }
            Ok(json!(id))
        }
        "definition_get" => {
            let id = request["id"].as_u64().ok_or("missing definition ID")?;
            serde_json::to_value(
                db.load::<_, Definition>(Role::Definition, &id)?
                    .ok_or("missing SDK definition")?,
            )
            .map_err(|e| e.to_string())
        }
        "registry_put" => {
            let selector = request["selector"]
                .as_str()
                .ok_or("missing registry selector")?;
            let id = db.selected_id(Role::Definition, selector)?;
            let definition = Definition::Group {
                members: BTreeMap::from([(
                    "registry".into(),
                    request["id"].as_u64().ok_or("missing registry ID")?,
                )]),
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
            let Some(Definition::Group { members }) = db.load(Role::Definition, &id)? else {
                return Ok(Value::Null);
            };
            Ok(json!(members.get("registry")))
        }
        _ => Err("unknown SDK definition operation".into()),
    }
}
