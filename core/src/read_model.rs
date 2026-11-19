//! Reads of the last published revision (architecture §6.4, §7). Every request
//! first waits for the one workspace rebuild covering all saves made before it;
//! a reader then pins a redb read transaction and never runs Lua. Editor queries
//! are answered on the builder thread after that wait (one queue per workspace);
//! reports and owner reads use the same published revision in parallel.
//!
//! A position the published revision cannot resolve (an uncaptured or stale
//! scope, an unknown member) has no descriptor; the client gets an empty reply.
use crate::{storage::Store, CoreError};
use serde_json::{json, Value};
use std::{collections::{BTreeMap, HashSet}, sync::Arc};
mod owned_metrics;
use owned_metrics::owned_metric_packet;

#[derive(Clone)]
pub struct PublishedModel {
    pub(crate) database: Arc<redb::Database>,
    pub(crate) explorer: Option<Arc<crate::explorer::Store>>,
    pub(crate) configuration: Option<(String, String)>,
}
impl PublishedModel {
    pub fn query(&self, request: &Value) -> Result<Value, CoreError> {
        let store = Store::reader(self)?;
        if request["kind"] == "diagnostics" {
            return store.cell_errors(request["path"].as_str());
        }
        if request["kind"] == "saved_source" {
            let path = request["path"]
                .as_str()
                .ok_or("missing saved source path")?;
            return store.saved_source(path);
        }
        if request["kind"] == "query_input_counts" {
            return store.query_input_counts(request["path"].as_str().ok_or("missing query path")?);
        }
        // `typeql/inspect`: the candidates of one namespace (architecture §3.4).
        if request["kind"] == "inspect" {
            if let Some(id) = request["cell"].as_str() {
                let id = crate::storage::CellId(id.into());
                let Some(formula) = store.cell_formula(&id)? else {
                    return Ok(Value::Null);
                };
                return Ok(
                    json!({"formula":formula,"result":store.cell_result_required(&id)?,"users":store.cell_users(&id)?,"refcount":store.cell_refcount(&id)?}),
                );
            }
            let namespace = request["namespace"]
                .as_str()
                .ok_or("missing inspected namespace")?;
            let mut names = serde_json::Map::new();
            for (name, binding) in store.cell_members(namespace)? {
                let metadata = &binding.metadata;
                let location = if metadata["diagnostic"].is_object() {
                    &metadata["diagnostic"]
                } else {
                    &metadata["definition"]
                };
                let mut place = json!({"path":location["path"],"line":location["line"]});
                if let Some(range) = location.get("range") { place["range"] = range.clone(); }
                let candidate = json!({"cell":binding.cell.0,"location":place,
                    "declared_by":metadata["declared_by"],"message":if namespace.starts_with("@error/"){json!(store.cell_error_message(&binding)?)}else{Value::Null}});
                names.entry(name).or_insert_with(||json!([])).as_array_mut().ok_or("invalid candidate list")?.push(candidate);
            }
            return Ok(match request["name"].as_str() {
                Some(name) => names.remove(name).unwrap_or_else(|| json!([])),
                None => Value::Object(names),
            });
        }
        if request["kind"] == "inspect_names" {
            return Ok(json!(store.cell_names()?));
        }
        if request["kind"] == "inspect_cells" {
            let mut cells = std::collections::BTreeMap::<
                String,
                std::collections::BTreeMap<String, String>,
            >::new();
            for (scope, name, binding) in store.cell_names()? {
                let location = binding.metadata["facade"]
                    .as_u64()
                    .map(|id| store.declaration_location(id))
                    .transpose()?
                    .flatten();
                let path = location
                    .as_ref()
                    .map(|l| l.path.as_str())
                    .or_else(|| binding.metadata["definition"]["path"].as_str())
                    .or_else(|| binding.metadata["path"].as_str());
                let module = path
                    .map(|path| store.module_namespace(path))
                    .unwrap_or_else(|| scope.clone());
                cells
                    .entry(module)
                    .or_default()
                    .insert(format!("{scope}::{name}"), binding.cell.0);
            }
            return Ok(json!(cells));
        }
        if request["kind"] == "module_closure" {
            return store.module_closure(request["module"].as_str(),request["path"].as_str());
        }
        if request["kind"] == "module_inventory" {
            return Ok(json!({"modules":store.module_inventory()?}));
        }
        let missing = || json!({"descriptor":null,"revision":store.read_revision()});
        let engine = crate::Engine(std::rc::Rc::new(crate::context::CoreContext::new(
            store.clone(),
        )));
        if request["kind"] == "schema" {
            let errors = store.cell_errors(None)?;
            if errors.as_array().is_some_and(|errors| !errors.is_empty()) {
                return Err(errors.to_string().into());
            }
            return engine.with(|| inspect_schema(&store));
        }
        if request["kind"] == "inspect_model" {
            let selector = serde_json::from_value(request["selector"].clone()).map_err(|error|CoreError::Invalid(error.to_string()))?;
            return engine.with(|| inspect_model(&store, &engine, selector));
        }
        if request["kind"] == "explorer" {
            let packet = match request["args"][0].as_str() {
                Some("--graph") => json!({"method":"graph"}),
                Some("--explorer") => serde_json::from_str::<Value>(
                    request["args"][1]
                        .as_str()
                        .ok_or("missing Explorer packet")?,
                )
                .map_err(|e| CoreError::Invalid(e.to_string()))?,
                Some("--compile") => {
                    let packet:Value=serde_json::from_str(request["args"][1].as_str().ok_or("missing compile packet")?).map_err(|e|CoreError::Invalid(e.to_string()))?;
                    if packet["selector"].get("locator").is_some() {return Err("Ссылки на выражения из редактора временно недоступны.".into())}
                    let result=engine.with(||crate::dimension_display::compile(&store,&engine,&packet))?;
                    return Ok(json!({"result":result,"revision":store.read_revision()}));
                }
                _ => return Ok(Value::Null),
            };
            if packet["method"]=="display" {
                let result=engine.with(||crate::dimension_display::read(&store,&engine,&packet))?;
                return Ok(json!({"result":result,"revision":store.read_revision()}));
            }
            if packet["selector"].get("locator").is_some() {
                return Err("Ссылки на выражения из редактора временно недоступны.".into());
            }
            if packet["selector"].get("saved").is_some() {
                let result = engine.with(|| open_saved(&store, &engine, packet))?;
                return Ok(json!({"result":result,"revision":store.read_revision()}));
            }
            if !matches!(
                packet["method"].as_str(),
                Some(
                    "resource"
                        | "navigation"
                        | "graph"
                        | "select"
                        | "resolve"
                        | "drawing"
                        | "namespace_metrics"
                        | "namespace_visibility"
                        | "namespace_tree"
                        | "names"
                        | "neighborhood"
                        | "missing"
                        | "namespace_edges"
                        | "counts"
                        | "groups"
                        | "hierarchy"
                        | "merge"
                        | "fixture_view"
                )
            ) {
                return Ok(Value::Null);
            }
            let Some(snapshot) = &self.explorer else {
                return Ok(Value::Null);
            };
            *engine.0.explorer.borrow_mut() =
                crate::explorer::State::from_snapshot(snapshot.clone());
            let result = engine.with(|| crate::explorer::evaluate(&packet))?;
            return Ok(json!({"result":result,"revision":store.read_revision()}));
        }
        // Current Name/Cell projections and their ephemeral SDK views belong
        // to this explicit reader Engine for the whole query, including saved
        // definition reads. Nothing is borrowed from a builder's context.
        // An object replaced since publication has no answer, not an error.
        if let Some(path) = request["path"].as_str() {
            if store.module_unavailable(path)? { return Ok(missing()); }
        }
        match engine.with(|| read_expression(&store, &engine, request)) {
            Err(CoreError::Invalid(message))
                if message.starts_with("stale ")
                    || message.starts_with("missing SDK definition") =>
            {
                Ok(missing())
            }
            other => other,
        }
    }
}
#[derive(serde::Deserialize)]
#[serde(untagged)]
enum InspectModel {
    File { path: String },
    Name { namespace: String, name: String },
}
fn inspect_model(store: &Store, engine: &crate::Engine, selector: InspectModel) -> Result<Value, CoreError> {
    use crate::lua_boundary::DisplayScope;
    use crate::semantic_plan::values::{StaticType, Value as OwnedValue};
    use crate::storage::CellNameKey;
    let mut scope = DisplayScope::default();
    let cell = match selector {
        InspectModel::File { path } => crate::dimension_display::returned_dimension(store, &path, &mut scope)?,
        InspectModel::Name { namespace, name } => {
            let mut bindings = store.cell_members(&namespace)?.into_iter().filter_map(|(stored, binding)| {
                let key = CellNameKey::stored(&namespace, &stored);
                (key.name == name).then_some((key, binding))
            });
            let (key, binding) = bindings.next().ok_or("unknown saved name")?;
            if bindings.next().is_some() { return Err("saved name has multiple declaration domains".into()); }
            let completed = store.cell_result_required(&binding.cell)?;
            if let OwnedValue::Error(cause) = completed.value { return Err(cause.into()); }
            let path = binding.metadata["definition"]["path"].as_str().unwrap_or("");
            if matches!(completed.r#type, StaticType::Metric(_)) {
                let types = TypePresentation::current(engine, store, path)?;
                let descriptor = binding_descriptor(&key, &binding.cell, &json!(name), &binding.metadata, Some(path));
                let packet = owned_metric_packet(store, engine, &types, &binding.cell, &name, path, &descriptor)?
                    .ok_or("saved name is not an inspectable metric")?;
                return Ok(packet["descriptor"].clone());
            }
            scope.path = Some(path.into());
            scope.namespace = Some(namespace);
            binding.cell
        }
    };
    let view = crate::dimension_display::project(store, engine, &cell, &scope)?;
    serde_json::to_value(view).map_err(|error| CoreError::Internal(error.to_string()))
}

fn inspect_schema(store: &Store) -> Result<Value, CoreError> {
    use crate::{
        semantic_plan::{
            identity::BuiltinKind,
            values::{StaticType, Value as OwnedValue},
            Type,
        },
        storage::bindings::{columns, Contract},
        type_presentation,
    };
    let null = Type::builtin(BuiltinKind::Null);
    let mut tables = Vec::new();
    let mut evaluator = crate::module_graph::cell_evaluator()?;
    for (_, binding) in store.physical_bindings()? {
        let Contract::Representation(rep) = binding.contract else {
            continue;
        };
        let Some((database, table)) = rep.storage.table() else {
            continue;
        };
        let StaticType::Set(domain) = store.cell_result_required(&rep.domain.cell(store)?)?.r#type else {
            return Err("physical representation has no dimension type".into());
        };
        let selection = rep.selection.cell(store)?;
        let formula = store.cell_formula(&selection)?.ok_or("missing physical selection")?;
        let decision = evaluator.select_decision(
            &formula,
            |key| store.cell_selector_bindings(key),
            |id| {
                let formula = store.cell_formula(id)?.ok_or("missing physical selection input")?;
                Ok((formula, store.cell_result_required(id)?))
            },
        )?;
        let metrics = columns(store, &selection)?;
        if metrics.len() != decision.names.len() {
            return Err("physical selection is missing column bindings".into());
        }
        let mut fields = Vec::new();
        for ((name, cell), (key, selected)) in metrics.into_iter().zip(decision.names) {
            let binding = store
                .cell_candidates(&key.namespace, &key.storage_name())?
                .into_iter()
                .find(|binding| binding.cell == cell && selected == cell)
                .ok_or("missing selected physical column")?;
            let result = store.cell_result_required(&cell)?;
            let (OwnedValue::Metric(plan), StaticType::Metric(dtype)) = (result.value, result.r#type) else {
                return Err("physical column must be a metric".into());
            };
            let data_type = crate::semantics::scalar(&dtype.result, &null, false)?.dtype;
            let mut field = json!({
                "name": name,
                "column": name.to_uppercase(),
                "kind": dtype.result.storage_kind()?,
                "type": type_presentation::owned(&data_type, &[])?.name,
                "returns": type_presentation::owned(&dtype.result, &[])?.name,
                "nullable": plan.properties.nullable,
                "unique": plan.unique,
                "ignored": plan.properties.unused
            });
            if let Some(doc) = binding.metadata["doc"].as_str() {
                field["doc"] = json!(doc);
            }
            fields.push(field);
        }
        let name = type_presentation::owned(&domain, &[])?.name.clone();
        tables.push((table.to_owned(), database.to_owned(), name, fields));
    }
    tables.sort_by(|a, b| (&a.0, &a.1, &a.2).cmp(&(&b.0, &b.1, &b.2)));
    Ok(json!(tables.into_iter().map(|(table, schema, name, fields)| json!({
        "table": table, "schema": schema, "name": name, "fields": fields
    })).collect::<Vec<_>>()))
}

/// A projection of the current saved Name/Cell. No SDK object restoration,
/// physical bindings, expression evaluation or persistent inspection cells.
fn open_saved(store:&Store, engine:&crate::Engine, packet:Value)->Result<Value,CoreError> {
    use crate::explorer::model::{Document,Link,Definition};
    use crate::semantic_plan::values::{StaticType,Value as OwnedValue};
    let selector=&packet["selector"];
    let address=typeql_protocol::protocol::SavedAddress::parse(&selector["saved"]).map_err(CoreError::Invalid)?;
    if packet["method"]!="open" || selector.as_object().is_none_or(|fields|fields.keys().any(|key|key!="saved" && key!="generation")) {
        return Err("Эта операция для сохранённого Cell/Name пока недоступна.".into());
    }
    let key=crate::storage::CellNameKey{namespace:address.namespace.clone(),name:address.name.clone(),domain:address.domain.clone()};
    let candidates=store.cell_candidates(&key.namespace,&key.storage_name())?;
    if candidates.len()!=1 || candidates[0].cell.0!=address.cell {
        return Err("Сохранённое имя удалено или изменено. Откройте новую ссылку из редактора.".into());
    }
    let candidate=&candidates[0];
    let formula=store.cell_formula(&candidate.cell)?.ok_or("Сохранённая ячейка отсутствует")?;
    let completed=store.cell_result_required(&candidate.cell)?;
    let (kind,result,domain)=match &completed.r#type {
        StaticType::Metric(dtype)=>("metric",&dtype.result,Some(&dtype.domain)),
        StaticType::Set(dtype)=>("dimension",dtype,None),
        _=>return Err("Сохранённое имя не является метрикой или множеством.".into()),
    };
    let presentation=TypePresentation::current(engine,store,candidate.metadata["definition"]["path"].as_str().unwrap_or(""))?;
    let type_link=|dtype:&crate::semantic_plan::Type|->Result<Link,CoreError> {
        let form=presentation.owned(engine,store,dtype)?;
        Ok(Link{name:form["name"].as_str().unwrap_or("?").into(),kind:Some("dimension".into()),definition:serde_json::from_value::<Definition>(form["definition"].clone()).ok(),..Link::default()})
    };
    let result=type_link(result)?;
    let definition=serde_json::from_value::<Definition>(candidate.metadata["definition"].clone()).ok();
    let mut doc=Document{link:Link{name:address.name.clone(),namespace:Some(address.namespace.clone()),display_name:Some(format!("{}.{}",address.namespace,address.name)),
        semantic_id:Some(address.cell.clone()),kind:Some(kind.into()),named:Some(true),definition,
        description:candidate.metadata["doc"].as_str().map(str::to_owned),..Link::default()},
        type_label:result.name.clone(),types:vec![result],source:domain.map(type_link).transpose()?,..Document::default()};
    doc.link.extra.insert("version".into(),json!(1));
    doc.link.extra.insert("functions".into(),json!([]));
    doc.link.extra.insert("commonFunctions".into(),json!([]));
    doc.link.extra.insert("saved".into(),json!(address));
    doc.link.extra.insert("cellFormula".into(),json!(formula));
    if let OwnedValue::Metric(plan)=&completed.value {
        doc.link.extra.insert("nullable".into(),json!(plan.properties.nullable));
        doc.link.extra.insert("invertible".into(),json!(plan.unique));
    } else if matches!(completed.r#type, StaticType::Set(crate::semantic_plan::Type::Cube(_))) {
        let scope = crate::lua_boundary::DisplayScope {path:candidate.metadata["definition"]["path"].as_str().map(str::to_owned),..Default::default()};
        let display = crate::dimension_display::project(store, engine, &candidate.cell, &scope)?;
        doc.metrics = display.columns.iter().map(|column| {
            let name = column.name.clone();
            let target = column.r#type["name"].as_str().ok_or("cube metric has no visible type")?.to_owned();
            let binding = &column.binding;
            Ok(Document {
                link: Link {
                    name,
                    semantic_id: Some(column.cell.0.clone()),
                    kind: Some("metric".into()),
                    definition: serde_json::from_value(binding["definition"].clone()).ok(),
                    namespace: binding["namespace"].as_str().map(str::to_owned),
                    description: binding["description"].as_str().map(str::to_owned),
                    extra: BTreeMap::from([
                        ("version".into(), json!(1)),
                        ("nullable".into(), json!(column.nullable)),
                        ("applicability".into(), json!(column.applicability)),
                        ("functions".into(), json!([])),
                        ("commonFunctions".into(), json!([])),
                    ]),
                    ..Link::default()
                },
                type_label: target.clone(),
                types: vec![Link {
                    name: target, kind: Some("dimension".into()),
                    definition: serde_json::from_value(column.r#type["definition"].clone()).ok(),
                    ..Link::default()
                }],
                source: Some(doc.link.clone()),
                ..Document::default()
            })
        }).collect::<Result<Vec<_>, CoreError>>()?;
    }
    let mut projected=json!({"method":"open","document":doc,"objectUrl":address.url()});
    for key in ["options","documentUrl"] {if let Some(value)=packet.get(key) {projected[key]=value.clone();}}
    let version=store.read_revision().to_string();
    *engine.0.explorer.borrow_mut()=crate::explorer::State::for_revision(version.clone());
    // This is presentation, not the construction transport: revision strings
    // and formula literals must never be promoted as scratch semantic type keys.
    let mut opened=crate::explorer::evaluate(&projected)?;
    opened["document"]["generation"]=json!(version);
    Ok(opened)
}
fn file_namespace_reference(store:&Store,path:&str,reference:&Value)->String {
    let base=crate::file_namespace_name(&store.canonical_file_path(path),"");
    let suffix=reference["suffix"].as_str().unwrap_or("");
    if reference["named"]==true || !suffix.is_empty() {format!("file-named:{}",json!([base,suffix]))} else {base}
}
fn read_expression(
    store: &Store,
    engine: &crate::Engine,
    request: &Value,
) -> Result<Value, CoreError> {
    let missing = || json!({"descriptor":null,"revision":store.read_revision()});
    fn saved_modules(store:&Store,value:&mut Value)->Result<bool,CoreError> {
        if let Some(module)=value["module"].as_str() {
            let Some(namespace)=store.saved_namespace_return(module)? else {return Ok(false)};
            value["namespace"]=json!(namespace);value["name_reference"]=json!(true);
        }
        match value {
            Value::Array(values)=>for value in values {if !saved_modules(store,value)? {return Ok(false)}},
            Value::Object(values)=>for value in values.values_mut() {if !saved_modules(store,value)? {return Ok(false)}},
            _=>{}
        }
        Ok(true)
    }
    let mut current=request.clone();
    if !saved_modules(store,&mut current["namespace_reference"])? {return Ok(missing())}
    let request=&current;
    let path = request["path"].as_str().ok_or("missing read path")?;

    let expression = request["expression"]
        .as_str()
        .ok_or("missing read expression")?;
    let parts: Vec<_> = expression.split('.').collect();
    if !request["namespace_reference"].is_object() && parts
        .iter()
        .any(|p| p.is_empty() || !p.chars().all(|c| c == '_' || c.is_alphanumeric()))
    {
        return Ok(missing());
    }

    let types = TypePresentation::current(engine, store, path)?;
    let mut binding = Value::Null;
    if request["namespace_reference"]["literal"].is_object() {
        use crate::semantic_plan::{Type,identity::{BaseIdentity,BuiltinKind}};
        let literal=&request["namespace_reference"]["literal"];
        let kind=match literal["kind"].as_str() {Some("number")=>BuiltinKind::Number,Some("string")=>BuiltinKind::String,Some("boolean")=>BuiltinKind::Bool,Some("nil")=>BuiltinKind::Null,_=>return Ok(missing())};
        let dtype=Type::Base(BaseIdentity::Builtin(kind));
        let form=types.owned(engine,store,&dtype)?;
        return Ok(json!({"descriptor":{"kind":"fact","name":expression,"type":form},"revision":store.read_revision()}));
    }
    if request["namespace_reference"]["operation"].is_string() {
        return owned_metrics::read_reference(store,engine,&types,&request["namespace_reference"],path,expression);
    }
    if let Some(name)=request["namespace_reference"]["lua_global"].as_str() {
        return Ok(json!({"descriptor":{"kind":"function","name":name,"parameters":[],"variadic":true},"revision":store.read_revision()}));
    }
    let declaration = &request["declaration"];
    let id = if let (Some(name), Some(line)) = (declaration["name"].as_str(), declaration["range"]["start"]["line"].as_u64()) {
        // Positions identify a published export for editor presentation only;
        // they never supply DSL visibility or immutable Cell identity.
        let mut matches = std::collections::BTreeSet::new();
        for key in store.source_export_names(path)? {
          for binding in store.cell_candidates(&key.namespace,&key.storage_name())? {
            let namespace = &key.namespace;
            let location = &binding.metadata["definition"];
            if !namespace.starts_with('@') && key.name == name
                && location["line"].as_u64() == Some(line + 1)
                && location["path"].as_str().is_some_and(|p| store.canonical_file_path(p) == store.canonical_file_path(path)) {
                matches.insert((key.clone(), binding.cell));
            }
          }
        }
        if matches.len() != 1 { return Ok(missing()); }
        let (key, cell) = matches.into_iter().next().unwrap();
        let (namespace,name)=(&key.namespace,&key.name);
        if let Some(candidate) = store.cell_candidates(namespace,&key.storage_name())?.into_iter().find(|candidate|candidate.cell==cell) {
            binding = binding_descriptor(&key, &candidate.cell, &json!(name), &candidate.metadata, None);
        }
        if let Some(packet)=owned_metric_packet(store,engine,&types,&cell,name,path,&binding)? {return Ok(packet);}
        let Some(id) = engine.namespace_member_view(namespace, name)? else { return Ok(missing()) };
        id
    } else {
        let reference=&request["namespace_reference"];
        // SDK calls supply addresses of current saved Names, never declaration
        // positions. Repeated file_namespace calls share the same address.
        let mut namespaces=std::collections::BTreeSet::new();
        if reference["file_namespace"]==true {
            let name=file_namespace_reference(store,path,reference);
            if !store.cell_candidates(crate::storage::PROJECT_NAMESPACES,&name)?.is_empty() {namespaces.insert(name);}
        } else if reference["name_reference"]==true {
            // A literal import addresses a global Name; it does not construct
            // a namespace or require a provider. namespace_member below reads
            // the current saved candidate and returns empty for a missing Name.
            if let Some(name)=reference["namespace"].as_str() {
                if reference["sdk"]==true && name=="@sdk" || !store.cell_candidates(crate::storage::PROJECT_NAMESPACES,name)?.is_empty() {namespaces.insert(name.to_owned());}
            }
        }
        if namespaces.len()!=1 {return Ok(missing())}
        let namespace=namespaces.iter().next().unwrap().as_str();
        let members=reference["members"].as_array().ok_or("missing namespace members")?;
        if members.is_empty() {
            let mut entries=Vec::new();
            if reference["sdk"]==true {
                for callable in request["sdk_callables"].as_array().into_iter().flatten() {
                    entries.push(json!({"name":callable["name"],"kind":"Function","typeLabel":"Lua function"}));
                }
            }
            for name in engine.namespace_names(namespace, Vec::new())? {
                let name = name.as_str();
                if reference["sdk"]==true && !request["sdk_exports"].as_array().into_iter().flatten().any(|export|export.as_str()==Some(name)) {continue}
                let candidates=store.cell_candidates(namespace,name)?;
                if candidates.len()==1 {let completed=store.cell_result_required(&candidates[0].cell)?;
                    if let crate::semantic_plan::values::StaticType::Metric(dtype)=&completed.r#type {
                        let dtype=types.owned(engine,store,&dtype.result)?;entries.push(json!({"name":name,"kind":"Expression","typeLabel":dtype["name"]}));continue;
                    }
                }
                if let Some(id)=engine.namespace_member_view(namespace, name)? {let child=describe(store,engine,&types,id,name,path,&mut HashSet::new())?;entries.push(json!({"name":name,"kind":store.read_definition(id)?["kind"],"typeLabel":child["type"]["name"]}));}
            }
            return Ok(json!({"descriptor":{"kind":"namespace","name":if reference["sdk"]==true{"typeql"}else{namespace},"members":entries},"revision":store.read_revision()}));
        }
        let Some(name)=members[0].as_str() else {return Ok(missing())};
        if reference["sdk"]==true && !request["sdk_exports"].as_array().into_iter().flatten().any(|export|export.as_str()==Some(name)) {return Ok(missing())}
        if reference["sdk"]==true && members.len()==1 {
            if let Some(callable)=request["sdk_callables"].as_array().into_iter().flatten().find(|callable|callable["name"]==name) {
                return Ok(json!({"descriptor":callable,"revision":store.read_revision()}));
            }
        }
        let candidates=store.cell_candidates(namespace,name)?;
        if members.len()==1 && candidates.len()==1 {
            let candidate=&candidates[0];
            let binding=binding_descriptor(&crate::storage::CellNameKey{domain:None,namespace:namespace.into(),name:name.into()},&candidate.cell,&json!(name),&candidate.metadata,None);
            if let Some(packet)=owned_metric_packet(store,engine,&types,&candidate.cell,name,path,&binding)? {return Ok(packet);}
        }
        if members.len()>1 {
            if candidates.len()!=1 {return Ok(missing());}
            return owned_metrics::read_chain(store,engine,&types,&candidates[0].cell,&members[1..],path,&reference["qualification"]);
        }
        if candidates.len()==1 {binding=binding_descriptor(&crate::storage::CellNameKey{domain:None,namespace:namespace.into(),name:name.into()},&candidates[0].cell,&json!(name),&candidates[0].metadata,None);}
        let Some(current)=engine.namespace_member_view(namespace, name)? else { return Ok(missing()) };
        current
    };
    let object = store.read_definition(id)?;
    if object["kind"] == "Error" {
        return Err(object["message"]
            .as_str()
            .unwrap_or("invalid formula")
            .into());
    }
    if let Some(cell)=object["cell"].as_str() {
        if let Some(packet)=owned_metric_packet(store,engine,&types,&crate::storage::CellId(cell.into()),parts.last().copied().unwrap_or(""),path,&binding)? {return Ok(packet);}
    }
    let mut seen = HashSet::new();
    let mut descriptor = if request["operation"] == "hover"
        && matches!(
            object["kind"].as_str(),
            Some("Project" | "Group" | "Namespace")
        ) {
        Value::Null
    } else {
        describe(
            &store,
            &engine,
            &types,
            id,
            parts.last().copied().unwrap_or(""),
            path,
            &mut seen,
        )?
    };
    apply_binding(&mut descriptor,&binding);
    if matches!(object["kind"].as_str(),Some("Dimension"|"Expression")) {
        let qualification=&request["namespace_reference"]["qualification"];
        let mut scope=crate::lua_boundary::DisplayScope { path: Some(path.into()), ..Default::default() };
        if qualification.is_object() {
            scope.namespace=if qualification["file_namespace"]==true {Some(file_namespace_reference(store,path,qualification))}else{qualification["namespace"].as_str().map(str::to_owned)};
        }
        let selection=engine.with(|| crate::context::with(|c| {
            let graph=c.module_graph.borrow();
            let receiver=match object["cell"].as_str() {
                Some(cell)=>crate::storage::CellId(cell.into()),
                None=>graph.reference_cell(&json!(id))?,
            };
            graph.editor_candidates(&receiver,&scope)
        }))?;
        let mut metrics=Vec::new();
        for name in selection["response"]["value"]["names"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            let entry=&selection["response"]["value"]["entries"][name];
            let best=entry["best"].as_array().ok_or("missing completion candidates")?;
            if best.len()>1 {return Err(format!("ambiguous metric {name}: {}",selection["candidates"]).into());}
            if best.is_empty() {continue}
            let Some(candidate)=selection["candidates"].as_array().into_iter().flatten().find(|c|c["id"]==best[0]["id"]) else {continue};
            let Some(reference)=candidate["reference"].as_u64() else {continue};
            let child=describe(store,engine,&types,reference,name,path,&mut HashSet::new())?;
            let result=if candidate["result_type"].is_object() || candidate["result_type"].is_string() {types.owned(engine,store,&serde_json::from_value(candidate["result_type"].clone()).map_err(|e|CoreError::Invalid(e.to_string()))?)?}else{child["type"].clone()};
            metrics.push(json!({"name":name,"typeLabel":result["name"],"definition":candidate["definition"],"description":candidate["doc"],"binding":candidate["binding"],"applicability":if entry["full"]==true{"full"}else{"partial"}}));
        }
        descriptor["metrics"]=json!(metrics);
    }
    Ok(json!({"id":id,"object":object,"descriptor":descriptor,"revision":store.read_revision()}))
}
/// Presentation of the already selected Name, never an alias search by Cell.
/// The effective spelling comes from the executed saved Scope views, without changing object spellings.
pub(crate) fn binding_descriptor(key:&crate::storage::CellNameKey, cell:&crate::storage::CellId, effective:&Value, metadata:&Value, imported_in:Option<&str>)->Value {
    json!({"cell":cell.0,"namespace":key.namespace,"domain":key.domain,"exported_name":key.name,"effective_name":effective,
        "imported_in":imported_in,"definition":metadata["definition"],"description":metadata["doc"]})
}
fn apply_binding(descriptor:&mut Value,binding:&Value) {
    if descriptor.is_object() && binding.is_object() {
        descriptor["binding"]=binding.clone();
        descriptor["definition"]=binding["definition"].clone();
        descriptor["description"]=binding["description"].clone();
    }
}

/// One transient inventory per pinned request, from current file Scope and Names.
/// Lua locals and declaration source names never supply visible aliases.
#[derive(Default)]
pub(crate) struct TypePresentation {
    aliases: Vec<crate::type_presentation::Alias>,
    definitions: Vec<Value>,
}
impl TypePresentation {
    pub(crate) fn current(engine: &crate::Engine, _store: &Store, path: &str) -> Result<Self, CoreError> {
        let rows = engine.with(|| crate::context::with(|context| context.module_graph.borrow().visible_types(path)))?;
        let mut types = Self::default();
        for (name, dtype, definition) in rows {
            types.definitions.push(definition);
            types.aliases.push(crate::type_presentation::Alias { dtype, name, index: types.definitions.len() });
        }
        crate::type_presentation::sort_aliases(&mut types.aliases);
        Ok(types)
    }
    pub(crate) fn owned(&self,_engine:&crate::Engine,store:&Store,dtype:&crate::semantic_plan::Type)->Result<Value,CoreError> {
        use crate::semantic_plan::{Type,identity::BaseIdentity,values::StaticType};
        // Definition fallback only: visible alias spelling is still chosen by
        // describe from the exact saved file Scope. No global alias search.
        let named_definition=|namespace:&str,name:&str|->Result<Value,CoreError> {
            let Some(binding)=store.cell_name(namespace,name)? else{return Ok(Value::Null)};
            let StaticType::Set(actual)=store.cell_result_required(&binding.cell)?.r#type else{return Ok(Value::Null)};
            if crate::storage::canonical_key(&actual)?!=crate::storage::canonical_key(dtype)? {return Ok(Value::Null);}
            Ok(binding.metadata["definition"].clone())
        };
        let definition=match dtype {
            Type::Base(BaseIdentity::Builtin(kind))=>named_definition("@sdk",kind.name())?,
            Type::Base(BaseIdentity::Declared(declaration)) | Type::OpaqueSubset{declaration,..}=>named_definition(&declaration.namespace,&declaration.name)?,
            Type::Set(_)=> {
                let mut definition=Value::Null;
                for (_,binding) in store.cell_members("@sdk")? {
                    if let StaticType::Set(candidate)=store.cell_result_required(&binding.cell)?.r#type {
                        if crate::storage::canonical_key(&candidate)?==crate::storage::canonical_key(dtype)? {definition=binding.metadata["definition"].clone();break;}
                    }
                }
                definition
            }
            _=>Value::Null,
        };
        self.describe_type(dtype, &definition)
    }
    fn describe(&self, _engine: &crate::Engine, dtype: &Value) -> Result<Value, CoreError> {
        let Some(key) = dtype["key"].as_str() else { return Ok(Value::Null); };
        self.describe_type(&crate::sets::TypeWire::default().dtype(key)?, &dtype["definition"])
    }
    fn describe_type(&self, dtype: &crate::semantic_plan::Type, fallback: &Value) -> Result<Value, CoreError> {
        let form = crate::type_presentation::owned(dtype, &self.aliases)?;
        let definition = form.alias_index.and_then(|index| self.definitions.get(index - 1)).unwrap_or(fallback);
        Ok(json!({"key":dtype.wire_key()?,"name":form.name,"definition":definition}))
    }
}

/// Use the declared identity representation to present available methods.
fn editor_storage_kind(store: &Store, dtype: &crate::semantic_plan::Type) -> Result<String, CoreError> {
    use crate::{semantic_plan::{Type, values::StaticType}, storage::{CellId, CellInput}};
    fn kind(store: &Store, dtype: &Type, active: &mut HashSet<CellId>) -> Result<String, CoreError> {
        dtype.storage_kind_with(&mut |declaration| {
            let Some(binding) = store.cell_name(&declaration.namespace, &declaration.name)? else {
                return Ok(None);
            };
            let Some(formula) = store.cell_formula(&binding.cell)? else { return Ok(None) };
            if formula.operation != "dimension"
                || formula.literals["namespace"].as_str() != Some(&declaration.namespace)
                || formula.literals["source"].as_str() != Some(&declaration.name)
            {
                return Ok(None);
            }
            let Some(CellInput::Cell(input)) = formula.inputs.first() else { return Ok(None) };
            let StaticType::Set(representation) = store.cell_result_required(input)?.r#type else {
                return Ok(None);
            };
            if !active.insert(binding.cell.clone()) {
                return Ok(None);
            }
            let result = kind(store, &representation, active).map(Some);
            active.remove(&binding.cell);
            result
        })
    }
    kind(store, dtype, &mut HashSet::new())
}

fn describe(
    store: &Store,
    engine: &crate::Engine,
    types: &TypePresentation,
    id: u64,
    name: &str,
    path:&str,
    seen: &mut HashSet<u64>,
) -> Result<Value, CoreError> {
    if !seen.insert(id) || seen.len() > 256 {
        return Ok(Value::Null);
    }
    let object = store.read_definition(id)?;
    // Saved metrics always use their owned descriptor, including namespace
    // lists reached through another value family. The remaining native branch
    // serves legacy values that have no available Metric CellResult.
    if let Some(cell)=object["cell"].as_str() {
        let cell=crate::storage::CellId(cell.into());
        if store.cell_result(&cell)?.is_some() {
            if let Some(packet)=owned_metric_packet(store,engine,types,&cell,name,path,&Value::Null)? {return Ok(packet["descriptor"].clone());}
        }
    }
    let kind = object["kind"].as_str().unwrap_or("");
    let (dtype, definition, description) = match kind {
        "Dimension" => {
            let mut dtype = object.clone();
            if object["cell"].is_string() {
                // The Name supplies the declaration link. A linked type name
                // in the heading requires an alias visible in this file.
                dtype["definition"] = Value::Null;
            }
            (dtype, object["definition"].clone(), object["description"].clone())
        }
        "Expression" => {
            let Some(dtype) = object["syntax"]["dtype"].as_u64() else {
                return Ok(Value::Null);
            };
            (
                store.read_definition(dtype)?,
                published_location(store, &object)?,
                object["syntax"]["doc"].clone(),
            )
        }
        "Function" => {
            return Ok(
                json!({"kind":"function","name":name,"parameters":object["parameters"],"variadic":object["vararg"],"definition":{"path":object["path"],"line":object["line"]},"description":object["documentation"]["description"],"fallbacks":object["fallbacks"],"documentation":object["documentation"]}),
            )
        }
        "Group" | "Namespace" => {
            let mut members = Vec::new();
            for (key, id) in object["members"].as_object().into_iter().flatten() {
                if let (Some(name), Some(id)) = (key.strip_prefix("s:"), id.as_u64()) {
                    let child = store.read_definition(id)?;
                    let label = if matches!(child["kind"].as_str(), Some("Dimension" | "Expression")) {
                        describe(store, engine, types, id, name, path, seen)?["type"]["name"].clone()
                    } else {child["name"].clone()};
                    members.push(json!({"name":name,"kind":child["kind"],"typeLabel":label}));
                }
            }
            return Ok(json!({"kind":"namespace","name":name,"members":members}));
        }
        _ => return Ok(Value::Null),
    };
    let metrics: Vec<Value> = Vec::new();
    let mut storage = if let Some(cell) = object["cell"].as_str().filter(|_| kind == "Dimension") {
        let cell = crate::storage::CellId(cell.into());
        let completed = store.cell_result_required(&cell)?;
        let crate::semantic_plan::values::StaticType::Set(dtype) = completed.r#type else {
            return Err(CoreError::Internal("saved dimension has no type".into()));
        };
        let kind = editor_storage_kind(store, &dtype)?;
        json!({"kind":kind,"capabilities":crate::semantics::storage_capabilities(&dtype, &kind)})
    } else {
        engine
            .with(|| crate::set_requests::evaluate(&json!({"method":"storage","left":dtype["key"]})))
            .map(|v| v["value"].clone())
            .unwrap_or(Value::Null)
    };
    let metric = if kind == "Expression" {
        object["syntax"]["value"].as_u64()
    } else {
        dtype["owner"]["value"]
            .as_u64()
            .and_then(|id| store.read_definition(id).ok())
            .and_then(|m| m["native_id"].as_u64())
    };
    let mut shape = metric
        .and_then(|id| {
            engine
                .with(|| crate::context::with(|c| c.catalog.borrow().metrics.get(&id)))
                .ok()
                .flatten()
        })
        .map(|m| serde_json::to_value(m.shape).unwrap())
        .unwrap_or_else(|| {
            json!(if storage["kind"] == "record" {
                "row"
            } else {
                "scalar"
            })
        });
    if dtype["owner"]["row_fields"] == true || dtype["owner"]["group_result"] == true {
        shape = json!("row");
        storage["kind"] = json!("record");
        if let Some(groups) = storage["capabilities"].as_array_mut() {
            for group in ["typeql.record", "typeql.row_transform"] {
                if !groups.contains(&json!(group)) {
                    groups.push(json!(group));
                }
            }
        }
    }
    let interface=crate::operations::evaluate(&json!({"method":"interface","shape":shape,"kind":storage["kind"],"groups":storage["capabilities"],"dimension_kind":if kind=="Expression"{"metric"}else{"dimension"}})).unwrap_or(Value::Null);
    let mut descriptor = json!({"kind":if kind=="Expression"{"metric"}else{"dimension"},"name":name,"type":types.describe(engine, &dtype)?,"definition":definition,"description":description,"metrics":metrics,"functions":interface["functions"],"commonFunctions":interface["common_functions"],"raw":object});
    if kind == "Expression" {
        if let Some(id) = object["syntax"]["domain"]
            .as_u64()
            .or(object["syntax"]["source"].as_u64())
        {
            let source = store.read_definition(id)?;
            let source = if source["kind"] == "Dimension" {
                source
            } else {
                source["syntax"]["dtype"]
                    .as_u64()
                    .map(|id| store.read_definition(id))
                    .transpose()?
                    .unwrap_or(Value::Null)
            };
            descriptor["domain"] = types.describe(engine, &source)?;
        }
        descriptor["invertible"] = object["syntax"]["inverse"].clone();
        if let Some(id) = metric {
            if let Ok(native) =
                engine.request(json!({"operation":"catalog","method":"metric_get","id":id}))
            {
                if let Some(expression) =
                    native["formula"].as_u64().or(native["expression"].as_u64())
                {
                    if let Ok(formula) = engine.with(|| crate::presentation::formula(expression as usize)) {
                        descriptor["formula"] = formula;
                    }
                }
            }
        }
    }
    Ok(descriptor)
}

fn published_location(store: &Store, object: &Value) -> Result<Value, CoreError> {
    let mut object = object.clone();
    let mut seen = HashSet::new();
    loop {
        if object["kind"] == "Expression" {
            if let Some(id) = object["syntax"]["decl"].as_u64() {
                if !seen.insert(id) {
                    return Ok(Value::Null);
                }
                object = store.read_definition(id)?;
                continue;
            }
            return Ok(object["syntax"]["definition"].clone());
        }
        return Ok(object["definition"].clone());
    }
}

#[cfg(test)]
mod saved_explorer_tests {
    use super::*;
    use crate::{storage::{CellFormula,CellName},semantic_plan::{Type,Expr,identity::{BaseIdentity,BuiltinKind},values::{Completed,StaticType,MetricType,MetricPlan,Source,Value as OwnedValue}}};
    fn number()->Type {Type::Base(BaseIdentity::Builtin(BuiltinKind::Number))}
    #[test]
    fn saved_metric_links_distinguish_domains_and_never_fall_back_after_removal() {
        let store=Store::memory().unwrap();
        let engine=crate::Engine(std::rc::Rc::new(crate::context::CoreContext::new(store.clone())));
        let cell=engine.with(|| {
            engine.0.command("begin").unwrap();
            let cell=store.cell_put(&CellFormula{operation:"saved-metric-link-fixture".into(),inputs:vec![],literals:json!(7)}).unwrap();
            let expr=Expr::Node(Box::new(crate::formula::Expression::Literal{meta:Default::default(),value:json!(7)}));
            store.cell_complete(&cell,&Completed::new(OwnedValue::Metric(MetricPlan{shape:crate::model::MetricShape::Scalar,source:Source::Nominal{domain:number()},expression:expr.clone(),formula:expr,properties:crate::metric_create::Properties{nullable:false,unused:false,unused_origins:None},unique:false}),StaticType::Metric(MetricType{domain:number(),result:number()})).unwrap()).unwrap();
            for domain in ["left","right"] {
                store.cell_bind("sample",&format!("score\0{domain}"),&CellName{source:None,cell:cell.clone(),metadata:json!({"doc":domain})}).unwrap();
            }
            engine.0.command("commit").unwrap();cell
        });
        let open=|domain:Option<&str>| {
            let mut saved=json!({"cell":cell.0,"namespace":"sample","name":"score"});
            if let Some(domain)=domain {saved["domain"]=json!(domain);}
            json!({"kind":"explorer","args":["--explorer",json!({"method":"open","selector":{"saved":saved}}).to_string()]})
        };
        for domain in ["left","right"] {
            let packet=engine.published().unwrap().query(&open(Some(domain))).unwrap();
            assert_eq!(packet["result"]["document"]["description"],domain);
            assert_eq!(packet["result"]["document"]["saved"]["domain"],domain);
            typeql_protocol::contract::validate("ExplorerOpened",&packet["result"]).unwrap();
        }
        assert!(engine.published().unwrap().query(&open(None)).is_err());
        engine.with(|| {engine.0.command("begin").unwrap();store.cell_unbind("sample","score\0left").unwrap();engine.0.command("commit").unwrap();});
        assert!(engine.published().unwrap().query(&open(Some("left"))).unwrap_err().to_string().contains("удалено или изменено"));
        assert_eq!(engine.published().unwrap().query(&open(Some("right"))).unwrap()["result"]["document"]["description"],"right");
    }
    #[test]
    fn saved_revision_zero_and_one_are_presentation_strings_in_a_read_only_context() {
        let owner=crate::Engine::memory().unwrap();
        owner.with(|| {owner.0.command("begin").unwrap();owner.0.command("commit").unwrap();});
        let reader=Store::reader(&owner.published().unwrap()).unwrap();
        let engine=crate::Engine(std::rc::Rc::new(crate::context::CoreContext::new(reader.clone())));
        engine.with(|| {
            let before=reader.stats();
            for version in ["0","1"] {
                *engine.0.explorer.borrow_mut()=crate::explorer::State::for_revision(version.into());
                let opened=crate::explorer::evaluate(&json!({"method":"open","document":{"version":1,"name":"logical","kind":"dimension","types":[{"name":"Number"}],"typeLabel":"Number","metrics":[],"functions":[],"commonFunctions":[]}})).unwrap();
                assert_eq!(opened["version"],version);
                assert_eq!(opened["resource"]["version"],version);
                typeql_protocol::contract::validate("ExplorerOpened",&opened).unwrap();
            }
            let after=reader.stats();
            for key in ["object_writes","record_write_bytes","cells_created"] {assert_eq!(before[key],after[key],"read wrote {key}");}
        });
    }
    #[test]
    fn saved_explorer_reads_logical_result_and_exact_current_name_without_bindings() {
        let store=Store::memory().unwrap();
        let engine=crate::Engine(std::rc::Rc::new(crate::context::CoreContext::new(store.clone())));
        let cell=engine.with(|| {
            engine.0.command("begin").unwrap();
            let formula=CellFormula{operation:"saved-explorer-fixture".into(),inputs:vec![],literals:json!(7)};
            let cell=store.cell_put(&formula).unwrap();
            let expression=Expr::Node(Box::new(crate::formula::Expression::Literal{meta:Default::default(),value:json!(7)}));
            store.cell_complete(&cell,&Completed::new(OwnedValue::Metric(MetricPlan{shape:crate::model::MetricShape::Scalar,source:Source::Nominal{domain:number()},expression:expression.clone(),formula:expression,properties:crate::metric_create::Properties{nullable:false,unused:false,unused_origins:None},unique:false}),StaticType::Metric(MetricType{domain:number(),result:number()})).unwrap()).unwrap();
            for (name,line,doc) in [("first",3,"First export"),("second",9,"Second export")] {
                store.cell_bind("sample",name,&CellName{source:None,cell:cell.clone(),metadata:json!({"definition":{"path":"/sample.lua","line":line},"doc":doc})}).unwrap();
            }
            engine.0.command("commit").unwrap();cell
        });
        let open=|name:&str| json!({"kind":"explorer","args":["--explorer",json!({"method":"open","selector":{"saved":{"cell":cell.0,"namespace":"sample","name":name}},"options":{"kind":"graph","direction":"out","depth":1}}).to_string()]});
        let published=engine.published().unwrap();
        let before=published.query(&json!({"kind":"inspect_cells"})).unwrap();
        for (name,line,doc) in [("first",3,"First export"),("second",9,"Second export")] {
            let opened=published.query(&open(name)).unwrap();
            let document=&opened["result"]["document"];
            assert_eq!(document["name"],name);
            assert_eq!(document["saved"]["cell"],cell.0);
            assert_eq!(document["definition"]["line"],line);
            assert_eq!(document["description"],doc);
            assert_eq!(document["typeLabel"],"Number");
            assert_eq!(document["source"]["name"],"Number");
            assert_eq!(document["cellFormula"]["operation"],"saved-explorer-fixture");
            typeql_protocol::contract::validate("ExplorerOpened",&opened["result"]).unwrap();
            assert_eq!(opened,published.query(&open(name)).unwrap(),"saved reads are stable");
        }
        assert_eq!(before,published.query(&json!({"kind":"inspect_cells"})).unwrap());
        let mut invalid=open("first");let mut packet:Value=serde_json::from_str(invalid["args"][1].as_str().unwrap()).unwrap();
        packet["selector"]["path"]=json!("sample.first");invalid["args"][1]=json!(packet.to_string());
        assert!(published.query(&invalid).is_err());
        let compile=json!({"kind":"explorer","args":["--compile",json!({"selector":{"saved":{"cell":cell.0,"namespace":"sample","name":"first"}}}).to_string()]});
        assert!(published.query(&compile).unwrap_err().to_string().contains("SQL"));
        engine.with(|| {
            engine.0.command("begin").unwrap();
            store.cell_unbind("sample","first").unwrap();
            // The same Cell remains live under another Name: removal must still fail.
            engine.0.command("commit").unwrap();
        });
        assert!(engine.published().unwrap().query(&open("first")).unwrap_err().to_string().contains("удалено или изменено"));
        engine.with(|| {
            engine.0.command("begin").unwrap();
            let other=store.cell_put(&CellFormula{operation:"saved-other".into(),inputs:vec![],literals:json!(8)}).unwrap();
            let result=store.cell_result_required(&cell).unwrap();store.cell_complete(&other,&result).unwrap();
            store.cell_bind("sample","first",&CellName{source:None,cell:other,metadata:json!({})}).unwrap();
            engine.0.command("commit").unwrap();
        });
        assert!(engine.published().unwrap().query(&open("first")).unwrap_err().to_string().contains("удалено или изменено"));
        engine.with(|| {
            engine.0.command("begin").unwrap();store.cell_unbind("sample","second").unwrap();store.cell_collect_garbage().unwrap();engine.0.command("commit").unwrap();
        });
        assert!(engine.published().unwrap().query(&open("second")).is_err());
        assert!(engine.published().unwrap().query(&json!({"kind":"inspect","cell":cell.0})).unwrap().is_null(),"unreferenced saved Cell was not removed");
    }
}
