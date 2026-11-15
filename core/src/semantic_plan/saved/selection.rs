//! Name changes select a new immutable formula before its value is evaluated.
//! Old CellResults never consult the current names table during source walks.
use super::*;
use crate::storage::CellNameKey;
/// A rejected selection is part of the exact operation recipe, not an error
/// wrapper or a proof graph. Canonical semantic keys distinguish Missing from
/// Cyclic without a closing Cell edge or mutation of an earlier CellResult.
#[derive(Clone,Debug,PartialEq,Eq,PartialOrd,Ord,serde::Serialize,serde::Deserialize)]
pub(crate) struct MetricKey {pub namespace:String,pub name:String,pub domain:String}
#[derive(Clone,Debug,PartialEq,Eq,serde::Serialize,serde::Deserialize)]
#[serde(tag="kind")]
pub(crate) enum SelectionCondition {RejectedNameCycle{cycles:Vec<Vec<MetricKey>>}}
impl SelectionCondition {
    pub(crate) fn message(&self)->String {match self {Self::RejectedNameCycle{cycles}=>format!("cyclic metric names: {}",cycles.iter().map(|cycle|cycle.iter().map(|key|format!("{}.{}",key.namespace,key.name)).collect::<Vec<_>>().join(" -> ")).collect::<Vec<_>>().join("; "))}}
    pub(crate) fn metrics(&self)->std::collections::BTreeSet<MetricKey> {match self {Self::RejectedNameCycle{cycles}=>cycles.iter().flatten().cloned().collect()}}
}
/// Transient selector output shared by execution, native presentation and LSP.
/// The response/descriptor rows are not persisted or used as an origin index.
pub(crate) struct Selection {pub formula:CellFormula,pub names:Vec<(CellNameKey,CellId)>,pub response:serde_json::Value,pub declarations:Vec<serde_json::Value>,pub candidates:Vec<(CellNameKey,CellId)>}
impl Selection {fn empty(formula:&CellFormula)->Self {Self{formula:formula.clone(),names:vec![],response:serde_json::json!({"value":{"candidates":[],"full":false,"names":[],"entries":{}}}),declarations:vec![],candidates:vec![]}}}
impl Evaluator {
    pub(crate) fn select(
        &mut self,
        formula: &CellFormula,
        name: impl FnMut(&CellNameKey)->Result<Vec<(String,CellId)>>,
        fetch: impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<CellFormula> {
        Ok(self.select_with_names(formula,name,fetch)?.0)
    }
    /// The selected binding keys are transient execution context, not identity
    /// or a persisted provenance index. Distinct Names can share a CSE CellId.
    pub(crate) fn select_with_names(
        &mut self,formula:&CellFormula,
        name:impl FnMut(&CellNameKey)->Result<Vec<(String,CellId)>>,
        fetch:impl FnMut(&CellId)->Result<(CellFormula,Completed)>,
    )->Result<(CellFormula,Vec<(CellNameKey,CellId)>)> {
        let decision=self.select_decision(formula,name,fetch)?;Ok((decision.formula,decision.names))
    }
    pub(crate) fn select_decision(
        &mut self,formula:&CellFormula,
        mut name:impl FnMut(&CellNameKey)->Result<Vec<(String,CellId)>>,
        mut fetch:impl FnMut(&CellId)->Result<(CellFormula,Completed)>,
    )->Result<Selection> {
        let mut base=formula.clone();
        if let Some(lookup)=base.literals.get_mut("lookup").and_then(serde_json::Value::as_object_mut) {lookup.remove("condition");}
        let mut decision=self.select_candidates(&base,&mut name,&mut fetch)?;
        let selected=&mut decision.formula;
        if let Some(condition)=self.name_cycle_condition(&decision.names,&mut name,&mut fetch)? {
            let receiver=selected.inputs.iter().find_map(|input|if let CellInput::Cell(cell)=input {Some(cell.clone())}else{None});
            let mut inputs=Vec::new();
            for input in &selected.inputs {
                match input {CellInput::Name(_)=>inputs.push(input.clone()),CellInput::Cell(cell)=>if Some(cell)==receiver.as_ref() || matches!(fetch(cell)?.1.value,Value::Scope(_)) {inputs.push(input.clone());}}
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
                "binary"|"unary"|"call"=>{
                    let mut domain=None;for cell in inputs {if let Some(dtype)=walk(cell,fetch,active)? {domain=Some(dtype.domain);break;}if let StaticType::Set(dtype)=fetch(cell)?.1.r#type {domain=Some(dtype);break;}}domain
                },_=>None,
            };
            active.remove(cell);Ok(domain.map(|domain|MetricType{domain,result:Type::Absent}))
        }
        walk(cell,&mut fetch,&mut std::collections::BTreeSet::new())
    }
    pub(super) fn select_candidates(
        &mut self,
        formula: &CellFormula,
        mut name: impl FnMut(&CellNameKey)->Result<Vec<(String,CellId)>>,
        mut fetch: impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Selection> {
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
        let (_,value) = fetch(receiver)?;
        if matches!(value.value, Value::Error(_)) {
            return Ok(Selection::empty(formula));
        }
        let dtype = match &value.r#type {
            StaticType::Set(dtype) => dtype,
            StaticType::Metric(dtype) => &dtype.result,
            _ => return Err("member has no receiver type".into()),
        };
        let receiver_type = dtype.restore(&mut self.sets)?;
        let scope_key:CellNameKey=serde_json::from_value(formula.literals["lookup"]["file_scope"].clone())
            .map_err(|error|crate::CoreError::Invalid(format!("lookup has no file Scope: {error}")))?;
        let mut scope=crate::scope::FileScope::default();let mut scope_cell=None;
        for (_,cell) in name(&scope_key)? {
            if let Value::Scope(value)=fetch(&cell)?.1.value {scope=value;scope_cell=Some(cell);break;}
        }
        if scope_cell.is_none() {
            for input in &formula.inputs {if let CellInput::Cell(cell)=input {if let Value::Scope(value)=fetch(cell)?.1.value {scope=value;scope_cell=Some(cell.clone());break;}}}
        }
        let wanted=formula.literals["lookup"]["name"].as_str();
        let (visible,mut checked)=crate::scope::visible_names(&scope,wanted,|namespace| {
            let mut members=Vec::new();let mut includes=Vec::new();
            for (member,cell) in name(&CellNameKey{namespace:namespace.into(),name:"*".into()})? {
                if member.starts_with("@include/") {
                    if let Value::Scope(scope)=fetch(&cell)?.1.value {includes.extend(scope.imports);}
                } else if member!="*" && !member.starts_with('@') {members.push(member);}
            }
            Ok((members,includes))
        })?;
        checked.insert(scope_key);
        let mut expanded=BTreeMap::new();
        for (key,visible) in visible {
            if wanted.is_some_and(|wanted|visible!=wanted) {continue;}
            checked.insert(key.clone());
            expanded.insert((key.clone(),visible.clone()),serde_json::json!({"key":key,"name":visible,"namespace":key.namespace}));
        }
        let mut declarations = Vec::new();
        let mut cells = Vec::new();
        let mut keys = Vec::new();
        for fact in expanded.values() {
            let key: CellNameKey = serde_json::from_value(fact["key"].clone())
                .map_err(|e| crate::CoreError::Internal(e.to_string()))?;
            for (_,cell) in name(&key)? {
                let (_,value) = fetch(&cell)?;
                // Even a rejected declaration has its original domain and
                // declared result inputs. Selection must keep that candidate
                // so its consumers inherit its first cause, using normal
                // specificity/rank rules rather than an error-name fallback.
                let dtype=match &value.r#type {StaticType::Metric(dtype)=>dtype.clone(),StaticType::Error=>match Self::metric_shape(&cell,&mut fetch)? {Some(dtype)=>dtype,None=>continue},_=>continue};
                let domain = dtype.domain.restore(&mut self.sets)?;
                // A failed inferred declaration has a domain but no result
                // type. Resolution ranks domains only; preserve its candidate
                // and original Error without inventing a static set type.
                let result = match &dtype.result {Type::Absent=>String::new(),dtype=>dtype.restore(&mut self.sets)?};
                let id = cells.len() + 1;
                declarations.push(serde_json::json!({"id":id,"domain":domain,"result":result,"name":fact["name"].as_str().unwrap_or(&key.name),
                "namespace":fact["namespace"],"semantic_id":cell.0,"eligible":true}));
                cells.push(cell);
                keys.push(key.clone());
            }
        }
        use crate::temporal::Builtins;
        let method=if formula.operation=="lookup-read" {formula.literals["lookup"]["method"].as_str().ok_or("lookup read has no method")?} else {"resolve"};
        let response=crate::dimensions::evaluate(&mut self.sets,&serde_json::json!({"method":method,"left":receiver_type,
            "null":self.types.get("Null")?,"name":formula.literals["lookup"]["name"],"declarations":declarations,
            "selected_namespaces":formula.literals["lookup"]["selected_namespaces"]==true}))?;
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
        result.literals["path"] = if selected.len() == 1 {
            selected[0]["path"].clone()
        } else {
            serde_json::Value::Null
        };
        let bindings=selected.iter().map(|candidate| {
            let index=candidate["id"].as_u64().ok_or("selection lost its binding")? as usize-1;
            Ok((keys[index].clone(),cells[index].clone()))
        }).collect::<Result<Vec<_>>>()?;
        Ok(Selection{formula:result,names:bindings,response,declarations,candidates:keys.into_iter().zip(cells).collect()})
    }
}
