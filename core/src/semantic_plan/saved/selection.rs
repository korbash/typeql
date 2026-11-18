//! Name changes select a new immutable formula before its value is evaluated.
//! Old CellResults never consult the current names table during source walks.
use super::*;
use crate::{semantic_plan::domains::Domain, storage::CellNameKey};
use std::collections::BTreeSet;
/// A rejected selection is part of the exact operation recipe, not an error
/// wrapper or a proof graph. Canonical semantic keys distinguish Missing from
/// Cyclic without a closing Cell edge or mutation of an earlier CellResult.
#[derive(Clone,Debug,PartialEq,Eq,PartialOrd,Ord,serde::Serialize,serde::Deserialize)]
pub(crate) struct MetricKey {pub namespace:String,pub name:String,pub domain:String}
#[derive(Clone,Debug,PartialEq,Eq,serde::Serialize,serde::Deserialize)]
#[serde(tag="kind")]
pub(crate) enum SelectionCondition {RejectedNameCycle{cycles:Vec<Vec<MetricKey>>},RejectedNameConflict{conflicts:Vec<NameConflict>},RejectedNameDomain{name:String}}
#[derive(Clone,Debug,PartialEq,Eq,serde::Serialize,serde::Deserialize)]
pub(crate) struct NameConflict {pub name:String,pub bindings:Vec<CellNameKey>}
impl SelectionCondition {
    pub(crate) fn message(&self)->String {match self {Self::RejectedNameDomain{name}=>format!("metric {name} is not applicable to receiver domain"),Self::RejectedNameConflict{conflicts}=>format!("ambiguous metric {}",conflicts.iter().map(|conflict|conflict.name.as_str()).collect::<Vec<_>>().join(", ")),Self::RejectedNameCycle{cycles}=>format!("cyclic metric names: {}",cycles.iter().map(|cycle|cycle.iter().map(|key|format!("{}.{}",key.namespace,key.name)).collect::<Vec<_>>().join(" -> ")).collect::<Vec<_>>().join("; "))}}
    pub(crate) fn metrics(&self)->std::collections::BTreeSet<MetricKey> {match self {Self::RejectedNameCycle{cycles}=>cycles.iter().flatten().cloned().collect(),Self::RejectedNameConflict{..}|Self::RejectedNameDomain{..}=>Default::default()}}
}
/// Transient selector output shared by execution, native presentation and LSP.
/// The response/descriptor rows are not persisted or used as an origin index.
pub(crate) struct Selection {pub formula:CellFormula,pub names:Vec<(CellNameKey,CellId)>,pub response:serde_json::Value,pub result_types:std::collections::BTreeMap<String,Type>,pub declarations:Vec<serde_json::Value>,pub candidates:Vec<(CellNameKey,CellId)>}
impl Selection {fn empty(formula:&CellFormula)->Self {Self{formula:formula.clone(),names:vec![],response:serde_json::json!({"value":{"candidates":[],"full":false,"names":[],"entries":{}}}),declarations:vec![],candidates:vec![],result_types:Default::default()}}}
#[derive(Clone,Debug,PartialEq,Eq,PartialOrd,Ord)]
pub(crate) struct NameBinding {pub name:String,pub cell:CellId,pub source:Option<CellNameKey>}
impl From<(String,CellId)> for NameBinding {fn from((name,cell):(String,CellId))->Self {Self{name,cell,source:None}}}
impl Evaluator {
    pub(super) fn visible_metrics(
        scope: &crate::scope::FileScope,
        wanted: Option<&str>,
        name: &mut impl FnMut(&CellNameKey) -> Result<Vec<NameBinding>>,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<(BTreeSet<(CellNameKey, String)>, BTreeSet<CellNameKey>)> {
        crate::scope::visible_names(scope, wanted, |namespace| {
            let mut members = Vec::new();
            let mut includes = Vec::new();
            for NameBinding { name: member, cell, .. } in name(&CellNameKey { domain: None, namespace: namespace.into(), name: "*".into() })? {
                if member.starts_with("@include/") {
                    if let Value::Scope(scope) = fetch(&cell)?.1.value { includes.extend(scope.imports); }
                } else if member != "*" && !member.starts_with('@') { members.push(member); }
            }
            Ok((members, includes))
        })
    }

    pub(crate) fn select<N:Into<NameBinding>>(
        &mut self,
        formula: &CellFormula,
        mut name: impl FnMut(&CellNameKey)->Result<Vec<N>>,
        fetch: impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<CellFormula> {
        Ok(self.select_with_names(formula,|key|name(key).map(|bindings|bindings.into_iter().map(Into::into).collect()),fetch)?.0)
    }
    /// The selected binding keys are transient execution context, not identity
    /// or a persisted provenance index. Distinct Names can share a CSE CellId.
    pub(crate) fn select_with_names(
        &mut self,formula:&CellFormula,
        name:impl FnMut(&CellNameKey)->Result<Vec<NameBinding>>,
        fetch:impl FnMut(&CellId)->Result<(CellFormula,Completed)>,
    )->Result<(CellFormula,Vec<(CellNameKey,CellId)>)> {
        let decision=self.select_decision(formula,name,fetch)?;Ok((decision.formula,decision.names))
    }
    pub(crate) fn select_decision(
        &mut self,formula:&CellFormula,
        mut name:impl FnMut(&CellNameKey)->Result<Vec<NameBinding>>,
        mut fetch:impl FnMut(&CellId)->Result<(CellFormula,Completed)>,
    )->Result<Selection> {
        if formula.operation=="metric-family" {return self.select_metric_family(formula,name,fetch);}
        if formula.operation=="scope" {return self.select_scope(formula,None,name,fetch);}
        let mut base=formula.clone();
        if base.literals["declaration"]["domain"].is_string() {
            if let Some(CellInput::Cell(domain))=base.inputs.first() {
                let (formula,value)=fetch(domain)?;
                if let Some(domain)=Domain::dimension(&formula,&value,&mut fetch)? {base.literals["declaration"]["domain"]=serde_json::json!(domain.key()?);}
            }
        }
        if let Some(literals) = base.literals.as_object_mut() {
            literals.remove("projection");
            if base.operation == "member" { literals.remove("path"); }
        }
        if let Some(lookup)=base.literals.get_mut("lookup").and_then(serde_json::Value::as_object_mut) {lookup.remove("condition");}
        let mut decision=self.select_candidates(&base,&mut name,&mut fetch)?;
        if decision.formula.literals["lookup"]["condition"].is_object() {return Ok(decision);}
        let selected=&mut decision.formula;
        if let Some(condition)=self.name_cycle_condition(&decision.names,&mut name,&mut fetch)? {
            let receiver=(selected.literals["lookup"]["method"]!="value").then(||selected.inputs.iter().find_map(|input|if let CellInput::Cell(cell)=input {Some(cell.clone())}else{None})).flatten();
            let mut inputs=Vec::new();
            for input in &selected.inputs {
                match input {CellInput::Name(_)=>inputs.push(input.clone()),CellInput::Cell(cell)=>if Some(cell)==receiver.as_ref() || Self::scope_context(&fetch(cell)?.0)?.is_some() {inputs.push(input.clone());}}
            }
            selected.inputs=inputs;selected.literals["lookup"]["condition"]=serde_json::json!(condition);
            decision.names.clear();
        }
        Ok(decision)
    }
    /// A failed expression retains its declared function domain. This shared
    /// typed-input rule is also used for candidate diagnostics; it grants no
    /// origin to aliases or to arbitrary structural literals.
    pub(crate) fn metric_shape(
        cell:&CellId,mut fetch:impl FnMut(&CellId)->Result<(CellFormula,Completed)>,
    )->Result<Option<MetricType>> {
        fn walk(cell:&CellId,fetch:&mut impl FnMut(&CellId)->Result<(CellFormula,Completed)>,active:&mut std::collections::BTreeSet<CellId>)->Result<Option<MetricType>> {
            if !active.insert(cell.clone()) {return Ok(None);}
            let (formula,value)=fetch(cell)?;
            if let StaticType::Metric(dtype)=value.r#type {active.remove(cell);return Ok(Some(dtype));}
            if !matches!(value.r#type,StaticType::Error) {active.remove(cell);return Ok(None);}
            let inputs=formula.inputs.iter().filter_map(|input|if let CellInput::Cell(cell)=input {Some(cell)}else{None}).collect::<Vec<_>>();
            let domain=match formula.operation.as_str() {
                "formula"|"source-field"|"identity-field"|"identity-representation"=>match inputs.first() {Some(cell)=>match fetch(cell)?.1.r#type {StaticType::Set(dtype)=>Some(dtype),_=>None},None=>None},
                "member"|"lookup-read"=>match inputs.first() {Some(cell)=>match fetch(cell)?.1.r#type {StaticType::Set(dtype)=>Some(dtype),StaticType::Metric(dtype)=>Some(dtype.domain),_=>walk(cell,fetch,active)?.map(|dtype|dtype.domain)},None=>None},
                "binary"|"unary"|"call"|"contains"=>{
                    let mut domain=None;for cell in inputs {if let Some(dtype)=walk(cell,fetch,active)? {domain=Some(dtype.domain);break;}if let StaticType::Set(dtype)=fetch(cell)?.1.r#type {domain=Some(dtype);break;}}domain
                },_=>None,
            };
            active.remove(cell);Ok(domain.map(|domain|MetricType{domain,result:Type::Absent}))
        }
        walk(cell,&mut fetch,&mut std::collections::BTreeSet::new())
    }
    // Publication of an identity application is an alias of that function.
    // Keep its own Cell dependency for reselection; only candidate dedup uses
    // the original object's immutable identity.
    fn metric_identity(&mut self,cell:&CellId,fetch:&mut impl FnMut(&CellId)->Result<(CellFormula,Completed)>)->Result<CellId> {
        let mut current=cell.clone();let mut seen=std::collections::BTreeSet::new();
        while seen.insert(current.clone()) {
            let (formula,value)=fetch(&current)?;
            if formula.operation!="formula" {break;}
            let cells=formula.inputs.iter().filter_map(|input|if let CellInput::Cell(cell)=input{Some(cell)}else{None}).collect::<Vec<_>>();
            let [domain,body,..]=cells.as_slice() else{break};
            let (body,_)=fetch(body)?;
            if body.operation!="member" || body.inputs.first()!=Some(&CellInput::Cell((*domain).clone())) || body.literals["path"]!=serde_json::json!([]) {break;}
            let Some(CellInput::Cell(selected))=body.inputs.get(1) else{break};
            let (selected_formula,selected_value)=fetch(selected)?;
            let (Some(alias_domain),Some(selected_domain))=(
                Domain::metric(&formula,&value,fetch)?,
                Domain::metric(&selected_formula,&selected_value,fetch)?,
            ) else {break};
            if !alias_domain.equivalent(&mut self.sets,&selected_domain)? {break;}
            current=selected.clone();
        }
        Ok(current)
    }
    pub(super) fn select_candidates(
        &mut self,
        formula: &CellFormula,
        mut name: impl FnMut(&CellNameKey)->Result<Vec<NameBinding>>,
        mut fetch: impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Selection> {
        if formula.operation=="lookup-read" && formula.literals["lookup"]["method"]=="value" {
            let key:CellNameKey=serde_json::from_value(formula.literals["lookup"]["binding"].clone()).map_err(|e|crate::CoreError::Invalid(e.to_string()))?;
            let unique=name(&key)?.into_iter().map(|binding|binding.cell).collect::<std::collections::BTreeSet<_>>();
            let mut result=formula.clone();
            result.inputs=unique.iter().cloned().map(CellInput::Cell).chain(std::iter::once(CellInput::Name(key.clone()))).collect();
            if unique.len()>1 {result.literals["lookup"]["condition"]=serde_json::json!(SelectionCondition::RejectedNameConflict{conflicts:vec![NameConflict{name:key.name.clone(),bindings:vec![key.clone()]}]});}
            let mut decision=Selection::empty(&result);decision.names=unique.into_iter().map(|cell|(key.clone(),cell)).collect();return Ok(decision);
        }
        if !matches!(formula.operation.as_str(),"member"|"lookup-read") {
            return Ok(Selection::empty(formula));
        }
        let receiver = formula
            .inputs
            .iter()
            .find_map(|input| match input {
                CellInput::Cell(id) => Some(id),
                _ => None,
            })
            .ok_or("member has no receiver")?;
        let (receiver_formula,value) = fetch(receiver)?;
        if matches!(value.value, Value::Error(_)) {
            return Ok(Selection::empty(formula));
        }
        let dtype = match &value.r#type {
            StaticType::Set(dtype) => dtype,
            StaticType::Metric(dtype) => &dtype.result,
            _ => return Err("member has no receiver type".into()),
        };
        let receiver_type = dtype.restore(&mut self.sets)?;
        let nonnull = crate::set_ops::nonnull(&mut self.sets, &receiver_type, self.types.get("Null")?)?;
        let nonnull = Type::capture(&self.sets, &nonnull)?;
        let exact_receiver = match Domain::dimension(&receiver_formula, &value, &mut fetch)? {
            Some(domain) => domain.nonnull(nonnull),
            None => Domain::typed(nonnull),
        };
        // A named component is structural even when an imported metric has
        // that spelling. Positional sides retain ordinary metric precedence.
        use crate::temporal::Builtins;
        let structural = if formula.operation == "member" {
            formula.literals["lookup"]["name"].as_str()
                .map(|name| super::super::product::projection_path(&mut self.sets, &receiver_type, name, self.types.get("Null")?))
                .transpose()?.flatten()
        } else { None };
        let named_component = formula.literals["lookup"]["name"].as_str()
            .map(|name| crate::semantics::named_path(&mut self.sets, &receiver_type, name, self.types.get("Null")?))
            .transpose()?.flatten().is_some();
        if structural.is_some() && named_component {
            let mut result = formula.clone();
            result.inputs = vec![CellInput::Cell(receiver.clone())];
            result.literals["projection"] = serde_json::json!(true);
            return Ok(Selection::empty(&result));
        }
        let scope_key:CellNameKey=serde_json::from_value(formula.literals["lookup"]["file_scope"].clone())
            .map_err(|error|crate::CoreError::Invalid(format!("lookup has no file Scope: {error}")))?;
        let mut scope=crate::scope::FileScope::default();let mut scope_cell=None;
        for NameBinding{cell,..} in if formula.literals["lookup"]["qualified"]==true {vec![]} else {name(&scope_key)?} {
            if let Some(context)=Self::scope_context(&fetch(&cell)?.0)? {scope=context;scope_cell=Some(cell);break;}
        }
        if scope_cell.is_none() {
            for input in &formula.inputs {if let CellInput::Cell(cell)=input {if let Some(context)=Self::scope_context(&fetch(cell)?.0)? {scope=context;scope_cell=Some(cell.clone());break;}}}
        }
        let wanted=formula.literals["lookup"]["name"].as_str();
        let (visible,mut checked)=Self::visible_metrics(&scope,wanted,&mut name,&mut fetch)?;
        if formula.literals["lookup"]["qualified"]!=true {checked.insert(scope_key);}
        let mut expanded=BTreeMap::new();
        for (key,visible) in visible {
            if wanted.is_some_and(|wanted|visible!=wanted) {continue;}
            checked.insert(CellNameKey{domain:Some("*".into()),namespace:key.namespace.clone(),name:key.name.clone()});
            checked.insert(key.clone());
            expanded.insert((key.clone(),visible.clone()),serde_json::json!({"key":key,"name":visible,"namespace":key.namespace}));
        }
        let mut declarations = Vec::new();
        let mut untyped_errors=Vec::new();
        let mut cells = Vec::new();
        let mut exact_domains = Vec::new();
        let mut keys = Vec::new();
        for fact in expanded.values() {
            let key: CellNameKey = serde_json::from_value(fact["key"].clone())
                .map_err(|e| crate::CoreError::Internal(e.to_string()))?;
            for NameBinding{cell,..} in name(&key)? {
                let (candidate_formula,value) = fetch(&cell)?;
                // Even a rejected declaration has its original domain and
                // declared result inputs. Selection must keep that candidate
                // so consumers inherit its first cause through the unique binding.
                let dtype=match &value.r#type {StaticType::Metric(dtype)=>dtype.clone(),StaticType::Error=>match Self::metric_shape(&cell,&mut fetch)? {Some(dtype)=>dtype,None=>{untyped_errors.push((key.clone(),cell.clone()));continue}},_=>continue};
                let domain = dtype.domain.restore(&mut self.sets)?;
                // A failed inferred declaration has a domain but no result
                // type. Preserve the original Error without inventing a result type.
                let result = match &dtype.result {Type::Absent=>String::new(),dtype=>dtype.restore(&mut self.sets)?};
                let id = cells.len() + 1;
                let semantic_id=self.metric_identity(&cell,&mut fetch)?;
                declarations.push(serde_json::json!({"id":id,"domain":domain,"result":result,"name":fact["name"].as_str().unwrap_or(&key.name),
                "namespace":fact["namespace"],"canonical":semantic_id==cell,"semantic_id":semantic_id.0,"eligible":true}));
                cells.push(cell);
                keys.push(key.clone());
                exact_domains.push(Domain::metric(&candidate_formula, &value, &mut fetch)?.unwrap_or(Domain::typed(dtype.domain)));
            }
        }
        // An errored binding with no computable domain still carries the original cause; inventing a domain or
        // dropping the binding would turn it into a misleading missing name.
        if formula.operation=="member" && wanted.is_some() && !untyped_errors.is_empty() {
            let mut decision=Selection::empty(formula);
            decision.formula.inputs=std::iter::once(CellInput::Cell(receiver.clone())).chain(untyped_errors.iter().map(|(_,cell)|CellInput::Cell(cell.clone()))).chain(scope_cell.into_iter().map(CellInput::Cell)).chain(checked.into_iter().map(CellInput::Name)).collect();
            decision.names=untyped_errors;return Ok(decision);
        }
        let method=if formula.operation=="lookup-read" {formula.literals["lookup"]["method"].as_str().ok_or("lookup read has no method")?} else {"resolve"};
        let response=crate::dimensions::resolve_exact(&mut self.sets,&serde_json::json!({"method":method,"left":receiver_type,
            "null":self.types.get("Null")?,"name":formula.literals["lookup"]["name"],"declarations":declarations,
            "selected_namespaces":formula.literals["lookup"]["selected_namespaces"]==true}), &exact_receiver, &exact_domains)?;
        let mut result_types=std::collections::BTreeMap::new();
        for (name,entry) in response["value"]["entries"].as_object().into_iter().flatten() {if let Some(key)=entry["result"].as_str() {result_types.insert(name.clone(),Type::capture(&self.sets,key)?);}}
        let mut selections=Vec::new();
        if method=="interface" {
            for member in response["value"]["names"].as_array().into_iter().flatten().filter_map(|name|name.as_str()) {
                for selected in response["value"]["entries"][member]["best"].as_array().into_iter().flatten() {selections.push((member.to_owned(),selected.clone()));}
            }
        } else {
            for selected in response["value"]["candidates"].as_array().ok_or("member selection produced no candidate list")? {selections.push((formula.literals["lookup"]["name"].as_str().unwrap_or("").to_owned(),selected.clone()));}
        }
        selections.sort_by(|(an,a),(bn,b)|an.cmp(bn).then_with(|| {
            let cell=|value:&serde_json::Value|value["id"].as_u64().and_then(|id|cells.get(id as usize-1));cell(a).cmp(&cell(b))
        }));
        let selected=selections.iter().map(|(_,candidate)|candidate.clone()).collect::<Vec<_>>();
        if method == "resolve" && selected.is_empty() && structural.is_some() {
            let mut result = formula.clone();
            result.inputs = std::iter::once(CellInput::Cell(receiver.clone()))
                .chain(scope_cell.into_iter().map(CellInput::Cell))
                .chain(checked.into_iter().map(CellInput::Name)).collect();
            result.literals["projection"] = serde_json::json!(true);
            return Ok(Selection::empty(&result));
        }
        let mut condition=if method=="resolve" && selected.len()>1 {Some(SelectionCondition::RejectedNameConflict{conflicts:vec![NameConflict{name:wanted.unwrap_or("").into(),bindings:selected.iter().filter_map(|candidate|candidate["id"].as_u64().and_then(|id|keys.get(id as usize-1)).cloned()).collect()}]})}else{None};
        if method=="resolve" && wanted.is_some() && selected.is_empty() && !cells.is_empty() {
            condition=Some(SelectionCondition::RejectedNameDomain{name:wanted.unwrap().into()});
        }
        let mut result = formula.clone();
        result.inputs = std::iter::once(CellInput::Cell(receiver.clone()))
            .chain(
                selected
                    .iter()
                    .map(|candidate| {
                        candidate["id"]
                            .as_u64()
                            .and_then(|id| cells.get(id as usize - 1))
                            .cloned()
                            .map(CellInput::Cell)
                            .ok_or_else(|| {
                                crate::CoreError::Internal("selection lost a candidate".into())
                            })
                    })
                    .collect::<Result<Vec<_>>>()?,
            )
            .chain(scope_cell.into_iter().map(CellInput::Cell))
            .chain(checked.into_iter().map(CellInput::Name))
            .collect();
        if formula.operation=="lookup-read" {
            result.literals["members"]=serde_json::json!(selections.iter().map(|(name,_)|name).collect::<Vec<_>>());
            result.literals["paths"]=serde_json::json!(selected.iter().map(|candidate|&candidate["path"]).collect::<Vec<_>>());
        }
        if let Some(condition)=condition {result.literals["lookup"]["condition"]=serde_json::json!(condition);}
        result.literals["path"] = if selected.len() == 1 {
            selected[0]["path"].clone()
        } else {
            serde_json::Value::Null
        };
        let bindings=selected.iter().map(|candidate| {
            let index=candidate["id"].as_u64().ok_or("selection lost its binding")? as usize-1;
            Ok((keys[index].clone(),cells[index].clone()))
        }).collect::<Result<Vec<_>>>()?;
        Ok(Selection{formula:result,names:bindings,response,result_types,declarations,candidates:keys.into_iter().zip(cells).collect()})
    }
}
