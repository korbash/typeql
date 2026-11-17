//! Terminal saved metrics are described from owned results. No native source or
//! expression reconstruction, physical binding, publication, or reader writes.
use super::*;
use crate::semantic_plan::values::{StaticType, Value as OwnedValue};
pub(super) fn owned_metric_packet(
    store: &Store,
    engine: &crate::Engine,
    types: &TypePresentation,
    cell: &crate::storage::CellId,
    name: &str,
    path: &str,
    binding: &Value,
) -> Result<Option<Value>, CoreError> {
    let completed = store.cell_result_required(cell)?;
    if !matches!(completed.value,OwnedValue::Metric(_) | OwnedValue::Error(_)) {return Ok(None);}
    let selection=engine.request(json!({"operation":"module_graph","method":"editor_candidates","receiver_cell":cell.0,"scope":{"path":path}}))?;
    owned_metric_view(store, engine, types, &completed, name, binding, &selection)
}
fn owned_metric_view(store:&Store, engine:&crate::Engine, types:&TypePresentation, completed:&crate::semantic_plan::values::Completed, name:&str, binding:&Value, selection:&Value)->Result<Option<Value>,CoreError> {
    if let OwnedValue::Error(cause) = &completed.value {
        return Err(cause.clone().into());
    }
    let (OwnedValue::Metric(plan), StaticType::Metric(dtype)) =
        (&completed.value, &completed.r#type)
    else {
        return Ok(None);
    };
    let result = types.owned(engine, store, &dtype.result)?;
    let domain = types.owned(engine, store, &dtype.domain)?;
    let storage = engine.with(|| {
        crate::set_requests::evaluate(&json!({"method":"storage","left":result["key"]}))
    })?["value"]
        .clone();
    let interface = crate::operations::evaluate(
        &json!({"method":"interface","shape":plan.shape,"kind":storage["kind"],"groups":storage["capabilities"],"dimension_kind":"metric"}),
    )?;
    let mut metrics = Vec::new();
    for name in selection["response"]["value"]["names"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        let entry = &selection["response"]["value"]["entries"][name];
        let best = entry["best"]
            .as_array()
            .ok_or("missing completion candidates")?;
        if best.len() != 1 {
            continue;
        }
        let Some(candidate) = selection["candidates"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|candidate| candidate["id"] == best[0]["id"])
        else {
            continue;
        };
        let Some(cell) = candidate["cell"].as_str() else {
            continue;
        };
        let completed = store.cell_result_required(&crate::storage::CellId(cell.into()))?;
        let StaticType::Metric(dtype) = &completed.r#type else {
            continue;
        };
        let result = types.owned(engine, store, &dtype.result)?;
        metrics.push(json!({"name":name,"typeLabel":result["name"],"definition":candidate["definition"],"description":candidate["doc"],"binding":candidate["binding"],"applicability":if entry["full"]==true{"full"}else{"partial"}}));
    }
    let mut descriptor = json!({"kind":"metric","name":name,"type":result,"domain":domain,"invertible":plan.unique,"metrics":metrics,"functions":interface["functions"],"commonFunctions":interface["common_functions"]});
    apply_binding(&mut descriptor, binding);
    Ok(Some(
        json!({"descriptor":descriptor,"revision":store.read_revision()}),
    ))
}

/// Evaluate only the existing dotted chain grammar as request-local views.
/// Formula hashes address this local map; no model cells or Names are published.
pub(super) fn read_chain(store:&Store,engine:&crate::Engine,types:&TypePresentation,root:&crate::storage::CellId,members:&[Value],path:&str)->Result<Value,CoreError> {
    use crate::storage::{CellFormula,CellInput,CellNameKey};
    let mut views=std::collections::BTreeMap::new();
    let mut evaluator=engine.with(crate::module_graph::cell_evaluator)?;
    let fetch=|views:&std::collections::BTreeMap<crate::storage::CellId,(CellFormula,crate::semantic_plan::values::Completed)>,cell:&crate::storage::CellId| {
        if let Some(value)=views.get(cell) {return Ok(value.clone());}
        Ok((store.cell_formula(cell)?.ok_or("missing chain input formula")?,store.cell_result_required(cell)?))
    };
    let scope=CellNameKey{domain:None,namespace:crate::scope::FILE_SCOPES.into(),name:store.canonical_file_path(path)};
    let mut current=root.clone();let mut binding=Value::Null;
    for member in members {
        let name=member.as_str().ok_or("invalid chain member")?;
        let formula=CellFormula{operation:"member".into(),inputs:vec![CellInput::Cell(current)],literals:json!({"lookup":{"name":name,"method":"resolve","file_scope":scope}})};
        let decision=evaluator.select_decision(&formula,|key|store.cell_selector_bindings(key),|cell|fetch(&views,cell))?;
        binding=Value::Null;
        if decision.names.len()==1 && decision.formula.literals["projection"]!=true {
            let (key,cell)=&decision.names[0];
            if let Some(candidate)=store.cell_candidates(&key.namespace,&key.storage_name())?.into_iter().find(|candidate|candidate.cell==*cell) {
                binding=binding_descriptor(key,cell,&json!(name),&candidate.metadata,Some(path));
            }
        }
        let completed=evaluator.evaluate(&decision.formula,|cell|fetch(&views,cell),crate::semantics::binary_type)?;
        current=decision.formula.id()?;views.insert(current.clone(),(decision.formula,completed));
    }
    let formula=CellFormula{operation:"lookup-read".into(),inputs:vec![CellInput::Cell(current.clone())],literals:json!({"lookup":{"method":"interface","file_scope":scope}})};
    let decision=evaluator.select_decision(&formula,|key|store.cell_selector_bindings(key),|cell|fetch(&views,cell))?;
    let mut candidates=Vec::new();
    for (index,(key,cell)) in decision.candidates.iter().enumerate() {
        let candidate=store.cell_candidates(&key.namespace,&key.storage_name())?.into_iter().find(|candidate|candidate.cell==*cell).ok_or("missing chain candidate")?;
        let mut row=decision.declarations[index].clone();row["cell"]=json!(cell.0);
        row["binding"]=binding_descriptor(key,cell,&row["name"],&candidate.metadata,Some(path));
        row["definition"]=candidate.metadata["definition"].clone();row["doc"]=candidate.metadata["doc"].clone();candidates.push(row);
    }
    let completed=&views.get(&current).ok_or("missing chain view")?.1;
    Ok(owned_metric_view(store,engine,types,completed,members.last().and_then(Value::as_str).unwrap_or(""),&binding,&json!({"response":decision.response,"candidates":candidates}))?.ok_or_else(||CoreError::Internal("chain member has no metric view".into()))?)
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
            let declared=owner.0.store.cell_put(&CellFormula{operation:"domain-fixture".into(),inputs:vec![],literals:json!("sample.Input")}).unwrap();
            owner.0.store.cell_complete(&declared,&Completed::new(OwnedValue::Set{plan:crate::semantic_plan::values::SetPlan::Static(domain_type.clone()),source:None},StaticType::Set(domain_type.clone())).unwrap()).unwrap();
            owner.0.store.cell_bind("sample","Input",&CellName{source:None,cell:declared,metadata:json!({"definition":{"path":"/sample.lua","line":3}})}).unwrap();
            let cell=owner.0.store.cell_put(&CellFormula{operation:"saved-metric-read-fixture".into(),inputs:vec![],literals:json!(7)}).unwrap();
            let expression=Expr::Node(Box::new(crate::formula::Expression::Literal{meta:Default::default(),value:json!(7)}));
            owner.0.store.cell_complete(&cell,&Completed::new(OwnedValue::Metric(MetricPlan{shape:crate::model::MetricShape::Scalar,source:Source::Nominal{domain:domain_type.clone()},formula:expression.clone(),expression,properties:crate::metric_create::Properties{nullable:false,unused:false,unused_origins:None},unique:false}),StaticType::Metric(MetricType{domain:domain_type.clone(),result:number.clone()})).unwrap()).unwrap();
            for name in ["first","second"] {owner.0.store.cell_bind("sample",name,&CellName{source:None,cell:cell.clone(),metadata:json!({"doc":name,"definition":{"path":"/sample.lua","line":1}})}).unwrap();}
            let scope=crate::scope::FileScope::default();let formula=CellFormula{operation:"scope".into(),inputs:vec![],literals:json!(scope)};let scope_cell=owner.0.store.cell_put(&formula).unwrap();owner.0.store.cell_complete(&scope_cell,&Completed::new(OwnedValue::Scope(scope),StaticType::Scope).unwrap()).unwrap();owner.0.store.cell_bind(crate::scope::FILE_SCOPES,"/sample.lua",&CellName{source:None,cell:scope_cell,metadata:json!({})}).unwrap();
            owner.0.command("commit").unwrap();cell
        });
        let reader = Store::reader(&owner.published().unwrap()).unwrap();
        let engine = crate::Engine(std::rc::Rc::new(crate::context::CoreContext::new(
            reader.clone(),
        )));
        engine.with(|| {
            let boolean = crate::context::with_sets(|sets| {
                sets.with_scratch(|sets| {
                    Type::Base(BaseIdentity::Builtin(BuiltinKind::Bool)).restore(sets)
                })
            })
            .unwrap();
            let types = TypePresentation {
                aliases: vec![],
                boolean,
            };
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
                .cell_put(&CellFormula {
                    operation: "domain-fixture".into(),
                    inputs: vec![],
                    literals: json!("sample.Other"),
                })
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
            let boolean=crate::context::with_sets(|sets|sets.with_scratch(|sets|Type::Base(BaseIdentity::Builtin(BuiltinKind::Bool)).restore(sets))).unwrap();let types=TypePresentation{aliases:vec![],boolean};
            let described=types.owned(&engine,&retargeted,&domain_type).unwrap();assert!(described["definition"].is_null(),"a retargeted Name must not link the old type to an unrelated declaration: {described}");
        });
    }
}
