//! Durable SDK definitions. Only known SDK metadata crosses this boundary;
//! Lua closures, environments, metatables and arbitrary runtime tables do not.
use super::*;
use serde_json::Value;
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

pub(super) fn declaration_location(db: &Store, id: u64) -> Result<Option<Location>> {
    let mut todo = Some(id);
    let mut seen = std::collections::HashSet::new();
    while let Some(id) = todo.take() {
        if !seen.insert(id) { return Ok(None); }
        match db.load(Role::Definition, &id)? {
            Some(Definition::Dimension { definition, .. }) => return Ok(definition),
            Some(Definition::Expression { syntax, .. }) => {
                if let Some(declaration) = syntax.decl { todo = Some(declaration); }
                else { return Ok(syntax.definition); }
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
#[serde(tag = "kind")]
pub(super) enum Definition {
    Project {
        native_id: u64,
        name: String,
        dialect: String,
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
    Literal {
        value: serde_json::Value,
    },
    Fact {
        dtype: u64,
        value: serde_json::Value,
    },
}
impl Definition {
    pub(super) fn name_reference(&self)->Option<&CellNameKey> {match self {Self::Dimension{name_reference,..}|Self::Expression{name_reference,..}|Self::Error{name_reference,..}=>name_reference.as_ref(),_=>None}}
    /// Proven declaration provenance, never a search for an alias by CellId.
    pub(super) fn memo_reference(&self,db:&Store)->Result<Option<CellInput>> {
        if let Some(source)=self.name_reference() {return Ok(Some(CellInput::Name(source.clone())))}
        let cell=match self {
            Self::Expression{cell:Some(cell),syntax,..}=>{
                if let Some(name)=&syntax.memo_name {return Ok(Some(CellInput::Name(name.clone())));}
                if syntax.declaration {
                    let formula=db.cell_formula(&CellId(cell.clone()))?.ok_or("memo declaration has no immutable formula")?;
                    let key:crate::semantic_plan::identity::MetricDeclKey=serde_json::from_value(formula.literals["declaration"].clone()).map_err(|error|crate::CoreError::Internal(format!("memo declaration has no namespace identity: {error}")))?;
                    return Ok(Some(CellInput::Name(CellNameKey::stored(&key.namespace,&key.storage_name()))));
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
    fn stored(&self, _: &Store, _: Role, _: &[u8]) -> Result<Self> {
        Ok(self.clone())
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
fn decode_definition(db: &Store, mut value: Value) -> Result<Definition> {
    db.position_definition(&mut value, true)?;
    serde_json::from_value(value)
        .map_err(|error| crate::CoreError::Storage(format!("invalid SDK definition: {error}")))
}

pub(super) fn write_definition(db: &Store, id: u64, value: Value) -> Result<()> {
    let definition = decode_definition(db, value)?;
    db.save_batch(Role::Definition, &[(id, &definition)])
}

pub(super) fn evaluate(db: &Store, request: &serde_json::Value) -> Result<serde_json::Value> {
    use serde_json::json;
    match request["method"].as_str().unwrap_or("") {
        "definition_catalog" => Ok(json!(native_catalog(db,
            request["scope"].as_u64().ok_or("missing catalog scope")?,request["name"].as_str())?)),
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
                let definition = decode_definition(db, entry["definition"].clone())?;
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
        "definition_get" => read(db, request["id"].as_u64().ok_or("missing definition ID")?),
        _ => Err("unknown SDK definition operation".into()),
    }
}

pub(super) fn read(db: &Store, id: u64) -> Result<serde_json::Value> {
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

