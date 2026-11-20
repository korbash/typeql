//! Terminal saved metrics are described from owned results. No native source or
//! expression reconstruction, physical binding, publication, or reader writes.
use super::*;
use crate::storage::cell_operation::{AccessScope, Argument, Datum, Interface, Member, Method, Operation, Scalar};
use crate::semantic_plan::{saved::Selection, values::{StaticType, Value as OwnedValue}};
pub(super) fn owned_metric_packet(
    store: &Store,
    engine: &crate::Engine,
    types: &TypePresentation,
    cell: &crate::storage::CellId,
    name: &str,
    path: &str,
    binding: &Value,
) -> Result<Option<Value>, CoreError> {
    let scope = crate::lua_boundary::DisplayScope { path: Some(path.into()), ..Default::default() };
    owned_cell_packet(store, engine, types, cell, name, &scope, binding)
}
pub(super) fn owned_cell_packet(
    store: &Store, engine: &crate::Engine, types: &TypePresentation, cell: &crate::storage::CellId,
    reference_name: &str, scope: &crate::lua_boundary::DisplayScope, binding: &Value,
) -> Result<Option<Value>, CoreError> {
    let completed = store.cell_result_required(cell)?;
    if !matches!(completed.value,OwnedValue::Metric(_) | OwnedValue::Set { .. } | OwnedValue::Error(_)) {return Ok(None);}
    // An object reference keeps its source spelling. A selected metric keeps
    // its effective Name, including any rename applied by the file's view.
    let name = if matches!(completed.value, OwnedValue::Metric(_)) {
        binding["effective_name"].as_str().unwrap_or(reference_name)
    } else {
        reference_name
    };
    let selection = engine.with(|| crate::dimension_display::select(store, cell, scope))?;
    owned_metric_view(store, engine, types, &completed, name, binding, &selection, scope.path.as_deref())
}
fn owned_metric_view(store:&Store, engine:&crate::Engine, types:&TypePresentation, completed:&crate::semantic_plan::values::Completed, name:&str, binding:&Value, selection:&Selection, path:Option<&str>)->Result<Option<Value>,CoreError> {
    if let OwnedValue::Error(cause) = &completed.value {
        return Err(cause.clone().into());
    }
    let (result_type,domain_type,mut shape,invertible,kind)=match (&completed.value,&completed.r#type) {
        (OwnedValue::Metric(plan),StaticType::Metric(dtype))=>(&dtype.result,Some(&dtype.domain),plan.shape,plan.unique,"metric"),
        (OwnedValue::Set{..},StaticType::Set(dtype))=>(dtype,None,crate::model::MetricShape::Scalar,false,"dimension"),
        _=>return Ok(None),
    };
    let result = if kind == "dimension" && binding.is_object() {
        types.describe_type(result_type, &Value::Null)?
    } else { types.owned(engine,store,result_type)? };
    let domain=domain_type.map(|domain|types.owned(engine,store,domain)).transpose()?;
    let storage = editor_storage_kind(store, result_type)?;
    if kind == "dimension" && storage == "record" { shape = crate::model::MetricShape::Row; }
    let groups = crate::semantics::storage_capabilities(result_type, &storage);
    let interface = crate::operations::Methods {
        groups: &groups, shape, storage: &storage, dimension: kind == "dimension", temporal: None,
    }.describe();
    let mut metrics = Vec::new();
    for (name, entry) in selection.response.entries().into_iter().flatten() {
        let candidate = match entry.best.as_slice() {
            [] => continue,
            [candidate] => candidate,
            _ => return Err(ambiguity_message(store, selection, name, path)?.into()),
        };
        let (key, cell) = &selection.candidates[candidate.id - 1];
        let metadata = candidate_metadata(store, key, cell)?;
        let completed = store.cell_result_required(cell)?;
        let StaticType::Metric(dtype) = &completed.r#type else { continue };
        let result_type = entry.result.as_ref().unwrap_or(&dtype.result);
        let result = types.owned(engine, store, result_type)?;
        let binding = binding_descriptor(key, cell, &json!(name), &metadata, path);
        metrics.push(json!({"name":name,"typeLabel":result["name"],"definition":metadata["definition"],"description":metadata["doc"],"binding":binding,"applicability":if entry.full{"full"}else{"partial"}}));
    }
    let mut descriptor = json!({"kind":kind,"name":name,"type":result,"domain":domain,"invertible":invertible,"metrics":metrics,"functions":interface["functions"],"commonFunctions":interface["common_functions"]});
    apply_binding(&mut descriptor, binding);
    Ok(Some(
        json!({"descriptor":descriptor,"revision":store.read_revision()}),
    ))
}

fn candidate_metadata(
    store: &Store,
    key: &crate::storage::CellNameKey,
    cell: &crate::storage::CellId,
) -> Result<Value, CoreError> {
    store.cell_candidates(&key.namespace, &key.storage_name())?
        .into_iter()
        .find(|candidate| candidate.cell == *cell)
        .map(|candidate| candidate.metadata)
        .ok_or_else(|| "missing editor candidate".into())
}

fn ambiguity_message(
    store: &Store,
    selection: &Selection,
    name: &str,
    path: Option<&str>,
) -> Result<String, CoreError> {
    let entries = selection.response.entries();
    let candidates = selection.candidates.iter().zip(&selection.declarations)
        .map(|((key, cell), declaration)| {
            let metadata = candidate_metadata(store, key, cell)?;
            let mut row = json!(declaration);
            let result = entries.and_then(|entries| entries.get(&declaration.name))
                .and_then(|entry| entry.result.as_ref());
            row["result_type"] = json!(result);
            row["cell"] = json!(cell.0);
            row["binding"] = binding_descriptor(key, cell, &row["name"], &metadata, path);
            row["definition"] = metadata["definition"].clone();
            row["doc"] = metadata["doc"].clone();
            Ok(row)
        })
        .collect::<Result<Vec<_>, CoreError>>()?;
    Ok(format!("ambiguous metric {name}: {}", json!(candidates)))
}

/// The saved evaluator is also the AST reader: request-local formulas use the
/// same selector and kernels as construction, and never publish Cells or Names.
struct Reader<'a> {
    store:&'a Store,
    evaluator:crate::semantic_plan::saved::Evaluator,
    views:std::collections::BTreeMap<crate::storage::CellId,(crate::storage::CellFormula,crate::semantic_plan::values::Completed)>,
    path:&'a str,
}
impl Reader<'_> {
    fn fetch(&self,cell:&crate::storage::CellId)->Result<(crate::storage::CellFormula,crate::semantic_plan::values::Completed),CoreError> {
        if let Some(value)=self.views.get(cell) {return Ok(value.clone())}
        Ok((self.store.cell_formula(cell)?.ok_or("missing saved AST input")?,self.store.cell_result_required(cell)?))
    }
    fn evaluate(&mut self,formula:crate::storage::CellFormula)->Result<crate::storage::CellId,CoreError> {
        let store=self.store;let views=&self.views;
        let completed=self.evaluator.evaluate(&formula,|cell| {
            if let Some(value)=views.get(cell) {return Ok(value.clone())}
            Ok((store.cell_formula(cell)?.ok_or("missing saved AST input")?,store.cell_result_required(cell)?))
        })?;
        let cell=formula.id()?;self.views.insert(cell.clone(),(formula,completed));Ok(cell)
    }
    fn scope(&mut self,qualification:&Value)->Result<Vec<crate::storage::CellInput>,CoreError> {
        use crate::storage::{CellFormula,CellInput};
        if !qualification.is_object() {return Ok(vec![])}
        let namespace=if qualification["file_namespace"]==true {file_namespace_reference(self.store,self.path,qualification)}else{qualification["namespace"].as_str().ok_or("missing qualified namespace")?.into()};
        let context=crate::scope::FileScope{imports:vec![crate::scope::Import{namespace,views:vec![]}]};
        Ok(vec![CellInput::Cell(self.evaluate(CellFormula{operation: Operation::Scope(context.clone()), inputs: vec![]})?)])
    }
    fn select(&mut self,current:crate::storage::CellId,name:Option<&str>,qualification:&Value)->Result<crate::semantic_plan::saved::Selection,CoreError> {
        use crate::storage::{CellFormula,CellInput,CellNameKey};
        let scope=CellNameKey{domain:None,namespace:crate::scope::FILE_SCOPES.into(),name:self.store.canonical_file_path(self.path)};
        let inputs=std::iter::once(CellInput::Cell(current)).chain(self.scope(qualification)?).collect();
        let access = AccessScope { key: scope, qualified: qualification.is_object() };
        let operation = match name {
            Some(name) => Operation::Member(Member { name: Some(name.into()), scope: Some(access), ..Default::default() }),
            None => Operation::Interface(Interface::new(access)),
        };
        let formula = CellFormula { operation, inputs };
        let store=self.store;let views=&self.views;
        self.evaluator.select_decision(&formula,|key|store.cell_selector_bindings(key),|cell| {
            if let Some(value)=views.get(cell) {return Ok(value.clone())}
            Ok((store.cell_formula(cell)?.ok_or("missing saved AST input")?,store.cell_result_required(cell)?))
        })
    }
    fn member(&mut self,current:crate::storage::CellId,name:&str,qualification:&Value)->Result<(crate::storage::CellId,Value),CoreError> {
        let decision=self.select(current,Some(name),qualification)?;let mut binding=Value::Null;
        if decision.names.len()==1 && !decision.formula.operation.is_projection() {
            let (key,cell)=&decision.names[0];
            if let Some(candidate)=self.store.cell_candidates(&key.namespace,&key.storage_name())?.into_iter().find(|candidate|candidate.cell==*cell) {
                binding=binding_descriptor(key,cell,&json!(name),&candidate.metadata,Some(self.path));
            }
        }
        Ok((self.evaluate(decision.formula)?,binding))
    }
    fn reference(&mut self,reference:&Value,depth:usize)->Result<(crate::storage::CellId,Value),CoreError> {
        use crate::storage::{CellFormula,CellInput,CellId};
        if depth>32 {return Err("saved AST expression budget exceeded".into())}
        match reference["operation"].as_str() {
            Some(kind @ ("unary" | "call")) => {
                let receiver = self.reference(&reference["receiver"], depth + 1)?.0;
                let mut inputs = vec![CellInput::Cell(receiver)];
                let mut arguments = Vec::new();
                for argument in reference["arguments"].as_array().into_iter().flatten() {
                    arguments.push(if let Some(literal) = ast_literal(argument)? {
                        Argument::Scalar(literal)
                    } else {
                        let index = inputs.len();
                        inputs.push(CellInput::Cell(self.reference(argument, depth + 1)?.0));
                        Argument::Input(index)
                    });
                }
                let operation = if kind == "unary" {
                    Operation::Unary(ast_operator(reference)?)
                } else {
                    match reference["method"].as_str() {
                        Some("fact") if arguments.is_empty() => Operation::Fact,
                        Some("defined") if arguments.is_empty() => Operation::Defined,
                        Some("witness") if arguments.is_empty() => Operation::Witness,
                        Some(method) => Operation::Call {
                            method: Method::from_name(method).ok_or("unknown saved AST method")?,
                            arguments,
                        },
                        None => return Err("missing saved AST method".into()),
                    }
                };
                Ok((self.evaluate(CellFormula { operation, inputs })?, Value::Null))
            }
            Some("binary") => {
                let mut inputs = Vec::new();
                let mut operands = Vec::new();
                for operand in reference["operands"].as_array().ok_or("missing binary operands")? {
                    let literal = ast_literal(operand)?;
                    if literal.is_none() {
                        inputs.push(CellInput::Cell(self.reference(operand, depth + 1)?.0));
                    }
                    operands.push(literal);
                }
                let operands = operands.try_into().map_err(|_| "binary formula has no two operand slots")?;
                let operation = Operation::Binary { operator: ast_operator(reference)?, operands };
                Ok((self.evaluate(CellFormula { operation, inputs })?, Value::Null))
            }
            Some("member")=>{
                let receiver=self.reference(&reference["receiver"],depth+1)?.0;
                self.member(receiver,reference["name"].as_str().ok_or("missing AST member")?,&Value::Null)
            },
            _=>{
                let members=reference["members"].as_array().ok_or("missing saved members")?;
                let (mut current,rest)=if let Some(cell)=reference["cell"].as_str() {(CellId(cell.into()),members.as_slice())}else {
                    let namespace=if reference["file_namespace"]==true {file_namespace_reference(self.store,self.path,reference)}else{reference["namespace"].as_str().ok_or("missing saved namespace")?.into()};
                    let name=members.first().and_then(Value::as_str).ok_or("missing saved object")?;
                    let candidates=self.store.cell_candidates(&namespace,name)?;
                    if candidates.len()!=1 {return Err("saved object name is missing or ambiguous".into())}
                    (candidates[0].cell.clone(),&members[1..])
                };
                let mut binding=Value::Null;
                for name in rest {let result=self.member(current,name.as_str().ok_or("invalid saved member")?,&reference["qualification"])?;current=result.0;binding=result.1;}
                Ok((current,binding))
            }
        }
    }
}
fn ast_literal(argument: &Value) -> Result<Option<Scalar>, CoreError> {
    let literal = &argument["literal"];
    if !literal.is_object() { return Ok(None); }
    Ok(Some(Scalar {
        kind: crate::semantic_plan::LiteralKind::parse(literal["kind"].as_str().unwrap_or(""))?,
        value: Datum::from(literal["value"].clone()),
    }))
}
fn ast_operator(reference: &Value) -> Result<crate::formula::Operator, CoreError> {
    serde_json::from_value(reference["operator"].clone()).map_err(|error| CoreError::Invalid(error.to_string()))
}
pub(super) fn read_reference(store:&Store,engine:&crate::Engine,types:&TypePresentation,reference:&Value,path:&str,name:&str)->Result<Value,CoreError> {
    let mut reader=Reader{store,evaluator:engine.with(crate::module_graph::cell_evaluator)?,views:Default::default(),path};
    let (current,binding)=reader.reference(reference,0)?;
    let decision=reader.select(current.clone(),None,&reference["qualification"])?;
    let completed=reader.fetch(&current)?.1;
    owned_metric_view(store,engine,types,&completed,name,&binding,&decision,Some(path))?.ok_or_else(||CoreError::Internal("saved AST has no metric view".into()))
}
pub(super) fn read_chain(store:&Store,engine:&crate::Engine,types:&TypePresentation,root:&crate::storage::CellId,members:&[Value],path:&str,qualification:&Value)->Result<Value,CoreError> {
    read_reference(store,engine,types,&json!({"cell":root.0,"members":members,"qualification":qualification}),path,members.last().and_then(Value::as_str).unwrap_or(""))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        semantic_plan::{
            identity::{BaseIdentity, BuiltinKind},
            values::{Completed, MetricPlan, MetricType, Source},
            Expr, Type,
        },
        storage::{CellFormula, CellName},
    };
    #[test]
    fn owned_terminal_metric_reads_need_no_native_binding_and_preserve_current_names_without_writes(
    ) {
        let owner = crate::Engine::memory().unwrap();
        let number = Type::Base(BaseIdentity::Builtin(BuiltinKind::Number));
        let domain_type = Type::Base(BaseIdentity::Declared(
            crate::semantic_plan::identity::NominalDeclKey {
                namespace: "sample".into(),
                name: "Input".into(),
            },
        ));
        let cell=owner.with(|| {
            owner.0.command("begin").unwrap();
            let declared=owner.0.store.cell_put(&CellFormula{ operation: Operation::Fixture("domain-fixture".into(), crate::storage::cell_operation::Datum::String("sample.Input".into())), inputs:vec![] }).unwrap();
            owner.0.store.cell_complete(&declared,&Completed::new(OwnedValue::Set{plan:crate::semantic_plan::values::SetPlan::Static(domain_type.clone()),source:None},StaticType::Set(domain_type.clone())).unwrap()).unwrap();
            owner.0.store.cell_bind("sample","Input",&CellName{source:None,cell:declared,metadata:json!({"definition":{"path":"/sample.lua","line":3}})}).unwrap();
            let cell=owner.0.store.cell_put(&CellFormula{ operation: Operation::Fixture("saved-metric-read-fixture".into(), crate::storage::cell_operation::Datum::Integer(7)), inputs:vec![] }).unwrap();
            let expression=Expr::Node(Box::new(crate::formula::Expression::Literal{meta:Default::default(),value:json!(7)}));
            owner.0.store.cell_complete(&cell,&Completed::new(OwnedValue::Metric(MetricPlan{shape:crate::model::MetricShape::Scalar,source:Source::Nominal{domain:domain_type.clone()},formula:expression.clone(),expression,properties:crate::metric_properties::Properties{nullable:false,unused:false,unused_origins:None},unique:false}),StaticType::Metric(MetricType{domain:domain_type.clone(),result:number.clone()})).unwrap()).unwrap();
            for name in ["first","second"] {owner.0.store.cell_bind("sample",name,&CellName{source:None,cell:cell.clone(),metadata:json!({"doc":name,"definition":{"path":"/sample.lua","line":1}})}).unwrap();}
            let scope=crate::scope::FileScope::default();let formula=CellFormula{operation: Operation::Scope(scope.clone()), inputs: vec![]};let scope_cell=owner.0.store.cell_put(&formula).unwrap();owner.0.store.cell_complete(&scope_cell,&Completed::new(OwnedValue::Scope(scope),StaticType::Scope).unwrap()).unwrap();owner.0.store.cell_bind(crate::scope::FILE_SCOPES,"/sample.lua",&CellName{source:None,cell:scope_cell,metadata:json!({})}).unwrap();
            owner.0.command("commit").unwrap();cell
        });
        let reader = Store::reader(&owner.published().unwrap()).unwrap();
        let engine = crate::Engine(std::rc::Rc::new(crate::context::CoreContext::new(
            reader.clone(),
        )));
        engine.with(|| {
            let types = TypePresentation::default();
            let before = reader.stats();
            for name in ["first", "second"] {
                let key = crate::storage::CellNameKey {domain:None,
                    namespace: "sample".into(),
                    name: name.into(),
                };
                let selected = reader
                    .cell_name(&key.namespace,&key.storage_name())
                    .unwrap()
                    .unwrap();
                let binding = binding_descriptor(
                    &key,
                    &selected.cell,
                    &json!(name),
                    &selected.metadata,
                    None,
                );
                let packet = owned_metric_packet(
                    &reader,
                    &engine,
                    &types,
                    &cell,
                    name,
                    "/sample.lua",
                    &binding,
                )
                .unwrap()
                .unwrap();
                let doc = &packet["descriptor"];
                assert_eq!(doc["type"]["name"], "Number");
                assert_eq!(doc["domain"]["name"], "Input");
                assert_eq!(
                    doc["domain"]["definition"],
                    json!({"path":"/sample.lua","line":3})
                );
                assert_eq!(doc["description"], name);
                assert_eq!(doc["binding"]["exported_name"], name);
                assert!(doc["functions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|entry| entry["name"] == "abs"));
                assert!(doc["commonFunctions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|entry| entry["name"] == "sum"));
                assert_eq!(
                    packet,
                    owned_metric_packet(
                        &reader,
                        &engine,
                        &types,
                        &cell,
                        name,
                        "/sample.lua",
                        &binding
                    )
                    .unwrap()
                    .unwrap()
                );
            }
            let after = reader.stats();
            for key in ["object_writes", "record_write_bytes", "cells_created"] {
                assert_eq!(before[key], after[key], "read changed {key}");
            }
        });

        owner.with(|| {
            owner.0.command("begin").unwrap();
            let other = Type::Base(BaseIdentity::Declared(
                crate::semantic_plan::identity::NominalDeclKey {
                    namespace: "sample".into(),
                    name: "Other".into(),
                },
            ));
            let cell = owner
                .0
                .store
                .cell_put(&CellFormula { operation: Operation::Fixture("domain-fixture".into(), crate::storage::cell_operation::Datum::String("sample.Other".into())), inputs: vec![] })
                .unwrap();
            owner
                .0
                .store
                .cell_complete(
                    &cell,
                    &Completed::new(
                        OwnedValue::Set {
                            plan: crate::semantic_plan::values::SetPlan::Static(other.clone()),
                            source: None,
                        },
                        StaticType::Set(other),
                    )
                    .unwrap(),
                )
                .unwrap();
            owner.0.store.cell_unbind("sample","Input").unwrap();
            owner
                .0
                .store
                .cell_bind(
                    "sample",
                    "Input",
                    &CellName {source:None,
                        cell,
                        metadata: json!({"definition":{"path":"/unrelated.lua","line":99}}),
                    },
                )
                .unwrap();
            owner.0.command("commit").unwrap();
        });
        let retargeted = Store::reader(&owner.published().unwrap()).unwrap();
        let engine = crate::Engine(std::rc::Rc::new(crate::context::CoreContext::new(
            retargeted.clone(),
        )));
        engine.with(|| {
            let types = TypePresentation::default();
            let described=types.owned(&engine,&retargeted,&domain_type).unwrap();assert!(described["definition"].is_null(),"a retargeted Name must not link the old type to an unrelated declaration: {described}");
        });
    }
}
