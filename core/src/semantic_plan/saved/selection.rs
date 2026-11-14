//! Name changes select a new immutable formula before its value is evaluated.
//! Old CellResults never consult the current names table during source walks.
use super::*;
use crate::storage::CellNameKey;
impl Evaluator {
    pub(crate) fn select(
        &mut self,
        formula: &CellFormula,
        mut name: impl FnMut(&CellNameKey) -> Result<Vec<CellId>>,
        mut fetch: impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<CellFormula> {
        if !matches!(formula.operation.as_str(),"member"|"lookup-read") {
            return Ok(formula.clone());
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
            return Ok(formula.clone());
        }
        let dtype = match &value.r#type {
            StaticType::Set(dtype) => dtype,
            StaticType::Metric(dtype) => &dtype.result,
            _ => return Err("member has no receiver type".into()),
        };
        let receiver_type = dtype.restore(&mut self.sets)?;
        let facts = formula.literals["lookup"]["candidates"]
            .as_array()
            .ok_or("member has no saved scope facts")?;
        // Catalogue inputs are existing composition Names. Enumerate them
        // transiently: adding an inapplicable member must not alter the saved
        // scope facts, checked Name keys or selected Cell inputs of this read.
        let mut expanded=BTreeMap::<CellNameKey,serde_json::Value>::new();
        for fact in facts.iter().filter(|fact|fact["catalog"]==true) {
            let key:CellNameKey=serde_json::from_value(fact["key"].clone()).map_err(|e|crate::CoreError::Internal(e.to_string()))?;
            if !formula.inputs.iter().any(|input|matches!(input,CellInput::Name(checked)if checked==&key)) {return Err("unchecked catalogue in lookup scope".into());}
            for cell in name(&key)? {
                if let Value::Composition{members,..}=fetch(&cell)?.1.value {
                    for (member,_) in members {
                        let member=CellNameKey{namespace:key.namespace.clone(),name:member};
                        let mut current=fact.clone();current["key"]=serde_json::json!(member);current["catalog"]=serde_json::json!(false);
                        expanded.entry(member).or_insert(current);
                    }
                }
            }
        }
        for fact in facts.iter().filter(|fact|fact["catalog"]!=true) {
            let key=serde_json::from_value::<CellNameKey>(fact["key"].clone()).map_err(|e|crate::CoreError::Internal(e.to_string()))?;
            expanded.insert(key,fact.clone());
        }
        let mut declarations = Vec::new();
        let mut cells = Vec::new();
        for fact in expanded.values() {
            let key: CellNameKey = serde_json::from_value(fact["key"].clone())
                .map_err(|e| crate::CoreError::Internal(e.to_string()))?;
            if !formula
                .inputs
                .iter()
                .any(|input| matches!(input,CellInput::Name(checked) if checked==&key))
            {
                let catalog=CellNameKey{namespace:key.namespace.clone(),name:"*".into()};
                if !facts.iter().any(|fact|fact["catalog"]==true && fact["key"]==serde_json::json!(catalog)) {return Err("unchecked name in member scope".into());}
            }
            for cell in name(&key)? {
                let (formula,value) = fetch(&cell)?;
                // Even a rejected declaration has its original domain and
                // declared result inputs. Selection must keep that candidate
                // so its consumers inherit its first cause, using normal
                // specificity/rank rules rather than an error-name fallback.
                let dtype=match &value.r#type {
                    StaticType::Metric(dtype)=>dtype.clone(),
                    StaticType::Error if matches!(formula.operation.as_str(),"formula"|"source-field"|"identity-field"|"identity-representation")=> {
                        let inputs=formula.inputs.iter().filter_map(|input|if let CellInput::Cell(id)=input{Some(id)}else{None}).collect::<Vec<_>>();
                        let domain=inputs.first().ok_or("declaration has no domain")?;
                        let StaticType::Set(domain)=fetch(domain)?.1.r#type else {continue};
                        let result=inputs.get(if formula.operation=="formula" {2}else{1});
                        let result=if let Some(result)=result {match fetch(result)?.1.r#type {StaticType::Set(dtype)|StaticType::Literal(dtype)=>dtype,_=>continue}}else{Type::Absent};
                        MetricType{domain,result}
                    }
                    _=>continue,
                };
                let domain = dtype.domain.restore(&mut self.sets)?;
                // A failed inferred declaration has a domain but no result
                // type. Resolution ranks domains only; preserve its candidate
                // and original Error without inventing a static set type.
                let result = match &dtype.result {Type::Absent=>String::new(),dtype=>dtype.restore(&mut self.sets)?};
                let id = cells.len() + 1;
                declarations.push(serde_json::json!({"id":id,"domain":domain,"result":result,"name":fact["name"].as_str().unwrap_or(&key.name),
                "namespace":fact["namespace"],"export_path":fact["export_path"],"rank":fact["rank"],
                "result_local":fact["result_local"],"namespace_rank":fact["namespace_rank"],"semantic_id":cell.0,"eligible":true}));
                cells.push(cell);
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
            .chain(
                formula
                    .inputs
                    .iter()
                    .filter(|input| matches!(input, CellInput::Name(_)))
                    .cloned(),
            )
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
        Ok(result)
    }
}
