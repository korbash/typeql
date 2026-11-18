//! Expression restoration, formula results and symbolic arguments.
use super::*;
impl Graph {
    pub(in crate::module_graph) fn expression(&self, reference: &Value) -> Result<Expression> {
        let resolved = self.resolve(reference)?;
        let id = if reference.get("$typeql_name").is_some() || resolved.is_string() {
            let cell = if let Some(binding) = reference.get("$typeql_name") {self.name_input(binding)?}
                else {type_cell(text(&resolved)?, &self.named_types)?};
            self.cell_view(&cell, None)?
        } else {integer(&resolved)?};
        // Method and namespace wrappers use their stored receiver on hot and cold reads.
        if let Some(value) = self
            .expressions
            .get(&id)
            .filter(|value| value.method.is_none() && value.namespace.is_none())
        {
            return Ok(value.clone());
        }
        let spec = read(id)?;
        if spec["kind"] == "Error" {
            return Err(text(&spec["message"])?.into());
        }
        if let Some(method) = spec["syntax"]["method_name"].as_str() {
            let mut receiver = self.expression(&spec["syntax"]["method_receiver"])?;
            receiver.method = Some(method.into());
            receiver.cell = CellId(text(&spec["cell"])?.into());
            return Ok(receiver);
        }
        if let Some(namespace) = spec["syntax"]["member_namespace"].as_str() {
            let mut receiver = self.expression(&spec["syntax"]["namespace_receiver"])?;
            receiver.namespace = Some(namespace.into());
            receiver.cell = CellId(text(&spec["cell"])?.into());
            return Ok(receiver);
        }
        let (raw, dtype, project, source, dimension) = match spec["kind"].as_str() {
            Some("Metric") => {
                let raw = integer(&spec["native_id"])?;
                let metric = crate::catalog::metric_data(raw)?;
                (
                    raw,
                    metric.returns.clone(),
                    spec["project"].as_u64().unwrap_or(0),
                    None,
                    false,
                )
            }
            Some("Dimension") => {
                let owner = &spec["owner"];
                (
                    if owner["value"].is_null() {0} else {integer(&read(integer(&owner["value"])?)?["native_id"])?},
                    text(&spec["key"])?.into(),
                    integer(&owner["project"])?,
                    Some(id),
                    true,
                )
            }
            Some("Expression") => {
                let syntax = &spec["syntax"];
                (
                    syntax["value"].as_u64().unwrap_or(0),
                    key(integer(&syntax["dtype"])?)?,
                    syntax["project"]
                        .as_u64()
                        .or_else(|| self.projects.get("").map(|p| p.facade))
                        .unwrap_or(0),
                    syntax["source"].as_u64(),
                    false,
                )
            }
            _ => return Err("expected a dimension or expression reference".into()),
        };
        let binding=spec.get("name_reference").filter(|value|value.is_object());
        let cell = if let Some(binding)=binding {self.name_input(binding)?} else {self
            .cells
            .get(&id)
            .cloned()
            .or_else(|| spec["cell"].as_str().map(|s| CellId(s.into())))
            .map(Ok)
            .unwrap_or_else(|| self.formula_input(raw, &dtype))?};
        let projection = spec["syntax"]["projection"]
            .as_object()
            .map(|fields| {
                fields
                    .iter()
                    .map(|(name, facade)| {
                        let field = read(integer(facade)?)?;
                        let raw = field["native_id"]
                            .as_u64()
                            .or_else(|| field["syntax"]["value"].as_u64())
                            .ok_or("invalid projection metric")?;
                        Ok((name.clone(), raw))
                    })
                    .collect::<Result<BTreeMap<_, _>>>()
            })
            .transpose()?;
        Ok(Expression {
            cell,
            facade: id,
            raw,
            dtype,
            project,
            source,
            dimension,
            method: None,
            namespace: None,
            projection,
        })
    }
    pub(super) fn expression_result(
        &mut self,
        record: &Value,
        input: &Expression,
        raw: u64,
        dtype: &str,
        operation: &str,
        inputs: Vec<CellId>,
        literals: Value,
        declaration: Option<u64>,
    ) -> Result<()> {
        let formula=if operation=="member" {self.member_formula(record,input,literals)?} else if matches!(operation,"binary"|"unary"|"call") {self.construction_formula(record)?} else {
            CellFormula{operation:operation.into(),inputs:inputs.into_iter().map(crate::storage::CellInput::Cell).collect(),literals}
        };
        self.expression_result_formula(record,input,raw,dtype,operation,formula,declaration)
    }
    /// Native lowering presents exactly the already selected semantic recipe.
    pub(super) fn expression_result_formula(&mut self,record:&Value,input:&Expression,raw:u64,dtype:&str,operation:&str,formula:CellFormula,declaration:Option<u64>)->Result<()> {
        let cell = complete_record(record,formula)?;
        let facade = handle("cell-expression-facade", &(&cell, declaration))?;
        let projection = if operation == "member" {
            input.projection.clone()
        } else {
            None
        };
        let mut projected = BTreeMap::new();
        for (name, native) in projection.as_ref().into_iter().flatten() {
            let metric = handle("cell-projection-metric", &(&cell, name))?;
            definition(
                metric,
                json!({"kind":"Metric","native_id":native,"project":input.project}))?;
            projected.insert(name.clone(), metric);
        }
        let preferred = read(declaration.unwrap_or(input.facade))
            .ok()
            .and_then(|v| {
                v["syntax"]["dtype"]
                    .as_u64()
                    .or_else(|| v["owner"]["dtype"].as_u64())
            })
            .filter(|id| key(*id).is_ok_and(|key| key == dtype));
        let dtype_facade = match preferred {
            Some(id) => id,
            None => type_facade(
                dtype,
                &self.type_facades,
                &self.named_types,
                None,
                &Value::Null,
            )?,
        };
        definition(
            facade,
            json!({"kind":"Expression","cell":cell.0,"syntax":{
            "value":raw,"dtype":dtype_facade,"project":if input.project==0{None}else{Some(input.project)},"source":input.source,
            "decl":declaration,"projection":if projection.is_some(){json!(projected)}else{Value::Null},"declaration":false,"components":[]}}))?;
        let value = Expression {
            cell: cell.clone(),
            facade,
            raw,
            dtype: dtype.into(),
            project: input.project,
            source: input.source,
            dimension: false,
            method: None,
            namespace: None,
            projection,
        };
        self.expressions.insert(facade, value);
        self.cells.insert(facade, cell);
        self.values
            .insert(text(&record["ref"])?.into(), json!(facade));
        self.projections
            .insert(facade, text(&record["ref"])?.into());
        if let Some(reference) = record["decl_reference"].as_str() {
            self.projection_declarations
                .insert(text(&record["ref"])?.into(), reference.into());
        }
        Ok(())
    }
    /// Successful and rejected lookups retain the same operation, checked keys
    /// and selected Cell inputs. A miss is a result, never a different recipe.
    pub(super) fn member_formula(&self,record:&Value,input:&Expression,_path:Value)->Result<CellFormula> {self.lookup_formula(record,input,None)}
    pub(in crate::module_graph) fn reference_cell(&self,reference:&Value)->Result<CellId> {
        self.reference_selected(reference,|binding|self.name_input(binding))
    }
    pub(in crate::module_graph) fn reference_identity(&self,reference:&Value)->Result<CellId> {
        self.reference_selected(reference,|binding| {
            let key:crate::storage::CellNameKey=serde_json::from_value(binding.clone()).map_err(|e|CoreError::Invalid(e.to_string()))?;
            crate::context::with(|c|c.store.cell_name(&key.namespace,&key.storage_name()))?.map(|binding|binding.cell)
                .ok_or_else(||CoreError::Invalid(format!("no namespace export {}.{}",key.namespace,key.name)))
        })
    }
    /// Formula inputs retain Name reads; object identity selects the current Cell.
    fn reference_selected(&self,reference:&Value,name:impl Fn(&Value)->Result<CellId>)->Result<CellId> {
        if let Some(binding)=reference.get("$typeql_name") {return name(binding);}
        let resolved = self.resolve(reference)?;
        // Canonical type keys and symbolic/numeric views share one identity
        // boundary. Reading a type identity never publishes its formula cells.
        if let Some(key) = resolved.as_str() {
            return super::super::cell_facades::type_cell_id(key, &self.named_types);
        }
        let id=integer(&resolved)?;
        let spec=read(id)?;
        if let Some(binding)=spec.get("name_reference").filter(|value|value.is_object()) {return name(binding);}
        if let Some(cell)=self.cells.get(&id) {return Ok(cell.clone())}
        spec["cell"].as_str().map(|s|CellId(s.into())).ok_or_else(||CoreError::Internal("reference has no immutable cell".into()))
    }
    pub(in crate::module_graph) fn name_input(&self,binding:&Value)->Result<CellId> {
        let key:crate::storage::CellNameKey=serde_json::from_value(binding.clone()).map_err(|e|CoreError::Invalid(e.to_string()))?;
        let formula=CellFormula{operation:"lookup-read".into(),inputs:vec![crate::storage::CellInput::Name(key.clone())],literals:json!({"lookup":{"binding":key,"method":"value"}})};
        let formula=cell_evaluator()?.select(&formula,|key|crate::context::with(|c|c.store.cell_selector_bindings(key)),|id|crate::context::with(|c|Ok((c.store.cell_formula(id)?.ok_or("missing namespace type formula")?,c.store.cell_result_required(id)?))))?;
        complete(formula)
    }
    /// Constructors need live type cells; plain reference keys only read identity.
    pub(in crate::module_graph) fn construction_input(&self,reference:&Value)->Result<CellId> {
        if let Some(binding)=reference.get("$typeql_name") {return self.name_input(binding);}
        let resolved=self.resolve(reference)?;
        if let Some(key)=resolved.as_str() {type_cell(key,&self.named_types)}
        else {self.reference_cell(reference)}
    }
    pub(in crate::module_graph) fn type_reference_cell(&self,reference:&Value)->Result<CellId> {
        if let Some(binding)=reference.get("$typeql_name") {self.name_input(binding)}
        else {type_cell(text(&self.resolve(reference)?)?,&self.named_types)}
    }
    pub(super) fn nullable_type_input(&self,input:CellId)->Result<CellId> {
        let null=self.semantics()?["null"].clone();
        let null=type_cell(text(&null)?,&self.named_types)?;
        complete(CellFormula{operation:"set".into(),inputs:vec![crate::storage::CellInput::Cell(input),crate::storage::CellInput::Cell(null)],literals:json!({"key":"","tag":"union","parts":[0,1],"base_union":true})})
    }
    /// Original formula construction is shared by normal completion and native
    /// rejection. Input addresses remain available even when their result is Error.
    pub(in crate::module_graph) fn construction_formula(&mut self,record:&Value)->Result<CellFormula> {
        use crate::storage::CellInput::Cell;
        let operation=text(&record["kind"])?;
        let (inputs,literals)=match operation {
            "sdk" if record["name"] == "cube_population" => {
                let mut inputs = Vec::new();
                let by = self.argument_formula(&record["by"], &mut inputs)?;
                return Ok(CellFormula {
                    operation: "cube-population".into(),
                    inputs: inputs.into_iter().map(Cell).collect(),
                    literals: json!({"by": by}),
                });
            }
            "sdk" if matches!(record["name"].as_str(), Some("cube_axis"|"cube_level")) => {
                let axis = record["name"] == "cube_axis";
                return Ok(CellFormula {
                    operation: if axis { "cube-axis" } else { "cube-level" }.into(),
                    inputs: vec![Cell(self.reference_cell(&record["value"])?)],
                    literals: if axis { record["role"].clone() } else { Value::Null },
                });
            }
            "sdk" if matches!(record["name"].as_str(),Some("pair"|"tuple"))=> {
                let mut inputs=Vec::new();
                let mut values=record["values"].as_array().ok_or("product expects components")?.clone();
                if record["named"]==true {values.sort_by(|a,b|a["name"].as_str().cmp(&b["name"].as_str()));}
                let values=self.argument_formula(&json!(values),&mut inputs)?;
                return Ok(CellFormula{operation:text(&record["name"])?.into(),inputs:inputs.into_iter().map(Cell).collect(),literals:json!({"named":record["named"]==true,"values":values})});
            }
            "sdk" if matches!(record["name"].as_str(),Some("defined"|"fact"|"witness"|"membership"))=> {
                let mut inputs=vec![Cell(self.reference_cell(&record["value"])? )];
                if record["name"]=="membership" {
                    let target=if record["target"]["reference"].is_null(){self.type_reference_cell(&record["target"]["dimension"])?}else{self.reference_cell(&record["target"]["reference"])?};
                    inputs.push(Cell(target));
                }
                return Ok(CellFormula{operation:text(&record["name"])?.into(),inputs,literals:Value::Null});
            }
            "sdk" if record["name"]=="membership_check"=> {
                let value=self.reference_cell(&record["value"])?;
                let target=if !record["target"]["reference"].is_null() {self.reference_cell(&record["target"]["reference"])?}
                    else {self.type_reference_cell(&record["target"]["dimension"])?};
                return Ok(CellFormula{operation:"membership-check".into(),inputs:vec![Cell(value),Cell(target)],literals:Value::Null});
            }
            "member"=> {
                let receiver=self.reference_cell(&record["receiver"])?;
                if matches!(crate::context::with(|c|c.store.cell_result_required(&receiver))?.value,crate::semantic_plan::values::Value::Error(_)) {
                    return Ok(CellFormula{operation:operation.into(),inputs:vec![Cell(receiver)],literals:json!({"lookup":{"name":record["name"],"candidates":[]}})});
                }
                return self.member_formula(record,&self.expression(&record["receiver"])?,Value::Null);
            }
            "binary"=> {
                let mut inputs=Vec::new();let mut literals=Vec::new();
                for value in [&record["left"],&record["right"]] {
                    if let Some(reference)=value.get("reference") {inputs.push(Cell(self.reference_cell(reference)?));literals.push(Value::Null);}
                    else if value.get("duration_unit").is_some() {let anchor=self.value_anchor([&record["left"],&record["right"]])?;inputs.push(Cell(self.literal(value,&anchor)?.2));literals.push(Value::Null);}
                    else {literals.push(value.clone());}
                }
                (inputs,json!({"operator":record["operator"],"literals":literals}))
            }
            "unary"=>(vec![Cell(self.reference_cell(&record["value"])?)],record["operator"].clone()),
            "call"=> {
                let callee=match self.expression(&record["callee"]) {Ok(value)=>Some(value),Err(CoreError::Invalid(_))=>None,Err(error)=>return Err(error)};
                let callee_id=callee.as_ref().map(|callee|callee.facade).or(self.resolve(&record["callee"])?.as_u64());
                let spec=callee_id.map(read).transpose()?.unwrap_or(Value::Null);
                let arguments=if let Some(callee)=&callee {self.call_arguments(record,callee)?}else{record["arguments"].as_array().ok_or("missing call arguments")?.clone()};
                let receiver=self.reference_cell(&record["callee"])?;
                let method=callee.and_then(|c|c.method).or_else(||spec["syntax"]["method_name"].as_str().map(str::to_owned));
                if method.as_deref()==Some("case") {return self.case_formula(receiver,&arguments);}
                let mut inputs=vec![receiver];
                let arguments=if matches!(method.as_deref(),Some("asof"|"inverse")) && !arguments.is_empty() {
                    inputs.push(self.scalar_argument(&arguments[0])?);
                    let mut formula=vec![json!({"input":1})];
                    for arg in &arguments[1..] {formula.push(self.argument_formula(arg,&mut inputs)?);}
                    json!(formula)
                } else {self.argument_formula(&json!(arguments),&mut inputs)?};
                let literals=if let Some(builtin)=record["builtin"].as_str(){if builtin=="filter" {json!({"method":builtin,"arguments":arguments})} else {json!({"builtin":builtin,"arguments":arguments,"options":self.resolve(&record["options"])?})}}else{json!({"method":method,"arguments":arguments})};
                (inputs.into_iter().map(Cell).collect(),literals)
            }
            "field"=> {
                let domain=self.construction_input(&record["domain"])?;
                let mut result=self.type_reference_cell(&record["returns"])?;
                if record["nullable"]==true {result=self.nullable_type_input(result)?;}
                let operation=if record["identity"]==true {"identity-field"}else if record["inverse_alias"]==true {"identity-representation"}else{"source-field"};
                return Ok(CellFormula{operation:operation.into(),inputs:vec![Cell(domain.clone()),Cell(result)],
                    literals:json!({"declaration":metric_declaration_key(record,&domain)?,"column":record["name"],"unique":record["unique"]==true,"unused":record["unused"]==true})});
            }
            "formula"=> {
                let domain=self.construction_input(&record["domain"])?;
                let body=if let Some(reference)=record["formula"].get("reference") {self.reference_cell(reference)?} else {self.literal(&record["formula"],&self.expression(&record["domain"])?)?.2};
                let mut inputs=vec![Cell(domain),Cell(body)];
                if let Some(returns)=record.get("returns").filter(|returns|!returns.is_null()) {inputs.push(Cell(self.type_reference_cell(returns)?));}
                let mut literals = json!({"unique":record["unique"]==true});
                if record["cube_measure"] == true {
                    literals["cube_measure"] = json!(true);
                }
                (inputs,literals)
            }
            _=>return Err(CoreError::Internal(format!("operation {operation} has no owned constructor"))),
        };
        Ok(CellFormula{operation:operation.into(),inputs,literals})
    }
    pub(super) fn argument_formula(
        &self,
        argument: &Value,
        inputs: &mut Vec<CellId>,
    ) -> Result<Value> {
        if let Some(dtype) = argument.get("dtype") {
            inputs.push(self.type_reference_cell(dtype)?);
            let mut value = argument
                .as_object()
                .cloned()
                .ok_or("invalid typed argument")?;
            value.insert("dtype".into(), json!({"input":inputs.len()-1}));
            value.remove("sets");
            value.remove("doc");
            return Ok(Value::Object(value));
        }
        if let Some(dimension) = argument.get("dimension").filter(|_| argument["reference"].is_null()) {
            inputs.push(self.type_reference_cell(dimension)?);
            return Ok(json!({"dimension":inputs.len()-1}));
        }
        if let Some(reference) = argument.get("reference") {
            inputs.push(self.reference_cell(reference)?);
            return Ok(json!({"input":inputs.len()-1}));
        }
        Ok(match argument {
            Value::Array(values) => Value::Array(
                values
                    .iter()
                    .map(|v| self.argument_formula(v, inputs))
                    .collect::<Result<Vec<_>>>()?,
            ),
            Value::Object(values) => Value::Object(
                values
                    .iter()
                    .filter(|(k, _)| k.as_str() != "sets" && k.as_str() != "doc")
                    .map(|(k, v)| Ok((k.clone(), self.argument_formula(v, inputs)?)))
                    .collect::<Result<serde_json::Map<_, _>>>()?,
            ),
            _ => argument.clone(),
        })
    }
}
