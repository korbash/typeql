//! One-way SDK transport views of current immutable CellResults. No reconstructed
//! expression, source, type or definition is saved back to the model tables.
use super::*;
use crate::semantic_plan::{
    values::{StaticType, Value as OwnedValue},
    Type,
};
impl Graph {
    pub(crate) fn context_view(&self, name: &str, dialect: &str) -> Result<u64> {
        let mut values = self
            .projects
            .values()
            .filter(|p| p.name == name && p.dialect == dialect);
        let value = values
            .next()
            .ok_or("memo project context is not active in this store")?;
        if values.next().is_some() {
            return Err("ambiguous memo project context".into());
        }
        Ok(value.facade)
    }
    pub(crate) fn name_view(&self, key: &crate::storage::CellNameKey) -> Result<u64> {
        let cell = crate::context::with(|c| c.store.cell_name(&key.namespace,&key.storage_name()))?
            .ok_or("memo output name is absent")?
            .cell;
        self.cell_view(
            &cell,
            (!key.namespace.starts_with("@project/calls/")).then_some(key),
        )
    }
    /// A native declaration DTO is a read-only projection of a current Name and
    /// its immutable result. Cached calls never retain facade/catalogue ids.
    pub(super) fn declaration_view(&self, key: &crate::storage::CellNameKey, binding: &crate::storage::CellName) -> Result<u64> {
        let completed=crate::context::with(|c|c.store.cell_result_required(&binding.cell))?;
        let StaticType::Metric(dtype)=&completed.r#type else {return self.cell_view(&binding.cell,Some(key))};
        let domain=CellId(key.namespace.clone());
        if crate::context::with(|c|c.store.cell_formula(&domain))?.is_none() {return self.cell_view(&binding.cell,Some(key))}
        let facade=self.cell_view(&binding.cell,Some(key))?;
        let domain_view=self.cell_view(&domain,None)?;
        let domain_spec=crate::context::with(|c|c.store.read_definition(domain_view))?;
        let domain_row=crate::context::with(|c|c.store.read_definition(integer(&domain_spec["owner"]["value"])?))?;
        let formula=crate::context::with(|c|c.store.cell_formula(&binding.cell))?.ok_or("missing declaration view formula")?;
        let identity=formula.operation=="identity-field";
        let internal=formula.literals["column"].as_str().unwrap_or(&key.name);
        let (domain_type,result_type)=crate::context::with_sets(|sets|sets.with_scratch(|sets|Ok((dtype.domain.restore(sets)?,dtype.result.restore(sets)?))))?;
        let project=self.projects.values().find(|p|p.dimensions.values().any(|d|d.cell==domain)).ok_or("declaration view has no project binding")?;
        let dimension=project.dimensions.values().find(|d|d.cell==domain).unwrap();
        crate::context::with(|c|->Result<()> {
            let declaration=c.view_id();
            let body=c.views.borrow().get(&facade).cloned().ok_or("missing current declaration DTO")?;
            let raw=integer(&body["syntax"]["value"])?;
            let unique=crate::catalog::metric_data(raw)?.unique;
            let mut body=body;
            body["syntax"]["domain"]=json!(domain_view);body["syntax"]["source"]=json!(domain_view);
            body["syntax"]["native_id"]=json!(declaration);body["syntax"]["name"]=json!(key.name);
            body["syntax"]["internal"]=json!(internal);body["syntax"]["declaration"]=json!(true);
            body["syntax"]["definition"]=binding.metadata["definition"].clone();body["syntax"]["doc"]=binding.metadata["explicit_doc"].clone();
            body["syntax"]["documentation"]=json!({"description":binding.metadata["doc"]});
            body["syntax"]["identity"]=json!(identity);body["syntax"]["inverse"]=json!(unique);body["syntax"]["imported"]=json!(true);
            c.views.borrow_mut().insert(facade,body);
            c.catalog.borrow_mut().declarations.insert_ephemeral(declaration,json!({"id":declaration,"cell":binding.cell.0,"project":project.native,"name":key.name,
                "domain":domain_type,"result":result_type,"definition":binding.metadata["definition"],"doc":binding.metadata["doc"],"identity":identity,
                "application":{"value":raw,"domain":domain_row["native_id"],"internal":internal,"formula":!matches!(formula.operation.as_str(),"source-field"|"identity-field"|"identity-representation"),"identity":identity,
                "source_type":{"tag":"plan","id":dimension.plan},"graph":{"version":1,"arena":true,"plans":[{"id":dimension.plan,"tag":"model","identity":dimension.identity}],"source":{"tag":"unit"}}}}));
            Ok(())
        })?;
        Ok(facade)
    }
    pub(crate) fn type_view(&self, dtype: &Type) -> Result<u64> {
        let key = crate::context::with_sets(|sets| sets.with_scratch(|sets| dtype.restore(sets)))?;
        Ok(crate::context::with(|c| {
            c.definition_view(json!({"kind":"Dimension","key":key,"name":"","definition":null,"description":null,"alias":false,"named":false,"filtered":false,"literal_variants":null,"owner":null,"metadata":null,"shape":null,"canonical":null}))
        }))
    }
    /// A declared set needs a symbolic dimension transport view, not a bare
    /// type. Its members come from current immutable Names/CellResults. Only
    /// the physical plan address is retained from the active binding adapter.
    fn dimension_view(&self, cell: &CellId, dtype: &Type, name: Option<&crate::storage::CellNameKey>) -> Result<u64> {
        let Some((project,dimension))=self.projects.values().find_map(|p|p.dimensions.values().find(|d|&d.cell==cell).map(|d|(p,d))) else { return self.type_view(dtype) };
        let key=crate::context::with_sets(|sets|sets.with_scratch(|sets|dtype.restore(sets)))?;
        let mut fields=BTreeMap::new();
        let current=crate::context::with(|c|c.store.cell_name(&cell.0,"*"))?;
        if let Some(current)=current {
            let value=crate::context::with(|c|c.store.cell_result_required(&current.cell))?;
            let OwnedValue::Composition{members,..}=value.value else { return Err("dimension interface is not a composition".into()) };
            for (field,cell) in members {
                let view=self.cell_view(&cell,Some(&crate::storage::CellNameKey{domain:None,namespace:dimension.cell.0.clone(),name:field.clone()}))?;
                let body=crate::context::with(|c|c.store.read_definition(view))?;
                if body["kind"]!="Error" {fields.insert(field,integer(&body["syntax"]["value"])?);}
            }
        }
        let declared=fields.keys().map(|name|(name.clone(),true)).collect::<BTreeMap<_,_>>();
        let (facade,row)=crate::context::with(|c|->Result<(u64,u64)> {
            let facade=c.view_id();
            let raw=c.view_id();
            let expression=c.view_id() as usize;
            c.arena.borrow_mut().insert_view(expression,serde_json::from_value(json!({"tag":"record","plan":dimension.plan})).map_err(|e|CoreError::Internal(e.to_string()))?)?;
            let source_id=c.catalog.borrow_mut().sources.insert_view(serde_json::from_value(json!({"tag":"plan","id":dimension.plan,"dependency_tag":"model"})).map_err(|e|CoreError::Internal(e.to_string()))?)?;
            c.catalog.borrow_mut().metrics.insert_ephemeral(raw,std::rc::Rc::new(crate::model::Metric {
                id:raw,project_id:Some(project.native),annotations:Default::default(),shape:crate::model::MetricShape::Row,
                dtype:key.clone(),returns:key.clone(),source_id,expression:Some(expression),formula:Some(expression),plan:Some(dimension.plan),
                name:None,doc:None,nullable:false,unique:false,unused:false,unused_origins:None,ordered_fields:fields.values().copied().collect(),fields,
                semantic_fields:BTreeMap::new(),parents:vec![],true_refinements:vec![],false_refinements:vec![],
            }));
            let row=c.definition_view(json!({"kind":"Metric","cell":cell.0,"native_id":raw,"project":project.facade}));
            Ok((facade,row))
        })?;
        let formula=crate::context::with(|c|c.store.cell_formula(cell))?.ok_or("missing dimension view formula")?;
        let representation=formula.inputs.first().and_then(|input|if let crate::storage::CellInput::Cell(id)=input {Some(id)}else {None}).map(|id|self.cell_view(id,None)).transpose()?;
        crate::context::with(|c| {
            c.views.borrow_mut().insert(facade,json!({"kind":"Dimension","cell":cell.0,"key":key,"name":name.map(|key|key.name.as_str()).unwrap_or(&dimension.name),
                "named":true,"alias":false,"definition":null,"description":null,"literal_variants":null,"shape":null,"canonical":null,"metadata":null,
                "owner":{"project":project.facade,"dtype":facade,"value":row,"representation":representation,"catalog":[facade],"declared_fields":declared,"row_fields":true,"lifted_fields":{}}}));
        });
        Ok(facade)
    }
    pub(super) fn cell_view(&self, cell: &CellId, name: Option<&crate::storage::CellNameKey>) -> Result<u64> {
        let facade=self.result_view(cell,name)?;
        if let Some(name)=name {
            if let Some(binding)=crate::context::with(|c|c.store.cell_candidates(&name.namespace,&name.storage_name()))?.into_iter().find(|binding|binding.cell==*cell) {
                let mut body=crate::context::with(|c|c.store.read_definition(facade))?;
                if body["kind"]=="Expression" {
                    body["syntax"]["name"]=json!(name.name);body["syntax"]["doc"]=binding.metadata["explicit_doc"].clone();
                    body["syntax"]["definition"]=binding.metadata["definition"].clone();
                    body["syntax"]["documentation"]=json!({"description":binding.metadata["doc"]});
                    crate::context::with(|c|{c.views.borrow_mut().insert(facade,body);});
                }
            }
        }
        Ok(facade)
    }
    fn result_view(&self, cell: &CellId, name: Option<&crate::storage::CellNameKey>) -> Result<u64> {
        let completed = crate::context::with(|c| c.store.cell_result_required(cell))?;
        if matches!(&completed.value, OwnedValue::Metric(plan) if matches!(plan.expression, crate::semantic_plan::Expr::Lookup { .. })) {
            return self.owned_reference_view(cell, &completed, name);
        }
        if matches!(completed.r#type,StaticType::Set(_)) && crate::context::with(|c|c.store.cell_formula(cell))?.is_some_and(|formula|formula.operation=="lookup-read" && formula.literals["lookup"]["method"]=="value") {
            return self.owned_reference_view(cell,&completed,name);
        }
        let source = match &completed.value {
            OwnedValue::Set { source, .. } => source.as_ref(),
            OwnedValue::Metric(plan) => Some(&plan.source), _ => None,
        };
        if let Some(source) = source {
            fn owned(source: &crate::semantic_plan::values::Source, graph: &Graph) -> Result<bool> {
                use crate::semantic_plan::values::Source;
                Ok(match source {
                    Source::Read { .. } | Source::Product { .. } | Source::Union(_) | Source::Filter { .. } | Source::Group { .. } | Source::Cube { .. } | Source::CubeLevel { .. } => true,
                    Source::Nominal { domain } => {
                        let key=crate::context::with_sets(|sets|sets.with_scratch(|sets|domain.restore(sets)))?;
                        !graph.named_types.get(&key).is_some_and(|cell|graph.projects.values().any(|p|p.dimensions.contains_key(&cell.0)))
                    },
                    _ => false,
                })
            }
            let formula=crate::context::with(|c|c.store.cell_formula(cell))?.ok_or("missing owned view formula")?;
            let resolved=crate::semantic_plan::values::resolve_source(source,&formula,|id|crate::context::with(|c|Ok((
                c.store.cell_formula(id)?.ok_or("missing owned source formula")?,c.store.cell_result_required(id)?.value))))?;
            if owned(&resolved,self)? {return self.owned_reference_view(cell,&completed,name);}
        }
        match (&completed.value, &completed.r#type) {
            (OwnedValue::Set { .. }, StaticType::Set(dtype)) => self.dimension_view(cell,dtype,name),
            (OwnedValue::Error(cause), _) => Ok(crate::context::with(|c|c.definition_view(json!({"kind":"Error","cell":cell.0,"message":cause})))),
            (OwnedValue::Metric(plan), StaticType::Metric(dtype)) => self.expression_view(cell, &completed, &dtype.result, name, plan.shape, &plan.properties, plan.unique),
            _ => Err(CoreError::Internal(
                "immutable result has no SDK output view".into(),
            )),
        }
    }
    /// A ready owned result is sufficient for logical Lua reads. This common
    /// facade carries its source by Cell reference; no native plan is invented.
    fn owned_reference_view(&self, cell: &CellId, value: &crate::semantic_plan::values::Completed, name: Option<&crate::storage::CellNameKey>) -> Result<u64> {
        let project=self.projects.get("").map(|p|p.facade);
        let (dtype, properties, shape) = match (&value.value, &value.r#type) {
            (OwnedValue::Set { .. }, StaticType::Set(dtype)) => (dtype, Value::Null, crate::model::MetricShape::Row),
            (OwnedValue::Metric(plan), StaticType::Metric(dtype)) => (&dtype.result, json!(plan.properties), plan.shape),
            _ => return Err("owned facade requires a dimension or metric".into()),
        };
        let facade=self.type_view(dtype)?;
        if matches!(value.r#type,StaticType::Set(_)) {
            let mut body=crate::context::with(|c|c.store.read_definition(facade))?;
            body["cell"]=json!(cell.0);body["name"]=json!(name.map(|key|key.name.as_str()).unwrap_or(""));
            body["owner"]=json!({"project":project,"dtype":facade,"value":null,"catalog":[],"row_fields":false,"lifted_fields":{},"owned_source":cell.0});
            crate::context::with(|c|{c.views.borrow_mut().insert(facade,body);}); Ok(facade)
        } else {
            Ok(crate::context::with(|c|c.definition_view(json!({"kind":"Expression","cell":cell.0,"syntax":{
                "dtype":facade,"project":project,"value":null,"owned_source":cell.0,"properties":properties,"shape":shape,"memo_name":name,"components":[]}}))))
        }
    }
    fn expression_view(&self, cell: &CellId, completed: &crate::semantic_plan::values::Completed, result_type: &Type, name: Option<&crate::storage::CellNameKey>, shape: crate::model::MetricShape, properties: &crate::metric_create::Properties, unique: bool) -> Result<u64> {
        let mut allocate = |node| {
            crate::context::with(|c| {
                let id = c.view_id() as usize;
                c.arena.borrow_mut().insert_view(id, node)?;
                Ok(id)
            })
        };
        let Some(view) = crate::semantic_plan::presentation::native(
            cell,
            |id| {
                crate::context::with(|c| {
                    Ok((
                        c.store
                            .cell_formula(id)?
                            .ok_or("missing immutable view input")?,
                        c.store.cell_result_required(id)?,
                    ))
                })
            },
            |owner, _| {
                let dimension = self.projects.values().flat_map(|p| p.dimensions.values())
                    .find(|d| &d.cell == owner).ok_or("immutable source has no explicit binding adapter")?;
                serde_json::from_value(json!({"id":dimension.plan,"tag":"model"}))
                    .map_err(|e| CoreError::Internal(e.to_string()))
            },
            &mut allocate,
        )? else {
            return self.owned_reference_view(cell, completed, name);
        };
        let scalar = crate::context::with_sets(|sets| {
            sets.with_scratch(|sets| {
                let returns = result_type.restore(sets)?;
                let null =
                    Type::Base(crate::semantic_plan::identity::BaseIdentity::Builtin(
                        crate::semantic_plan::identity::BuiltinKind::Null,
                    ))
                    .restore(sets)?;
                crate::semantics::scalar_type(sets, &returns, &null, false)
            })
        })?;
        let project = self.projects.get("");
        let raw = crate::context::with(|c| -> Result<u64> {
            let id = c.view_id();
            let mut catalog = c.catalog.borrow_mut();
            let source_id = catalog.sources.insert_view(view.source)?;
            let metric = crate::model::Metric {
                id,
                project_id: project.map(|p| p.native),
                annotations: Default::default(),
                shape,
                dtype: scalar.dtype,
                returns: scalar.returns,
                source_id,
                expression: Some(view.expression),
                formula: Some(view.formula),
                plan: None,
                name: None,
                doc: None,
                nullable: properties.nullable,
                unique,
                unused: properties.unused,
                unused_origins: properties.unused_origins.clone(),
                fields: BTreeMap::new(),
                semantic_fields: BTreeMap::new(),
                ordered_fields: Vec::new(),
                parents: Vec::new(),
                true_refinements: Vec::new(),
                false_refinements: Vec::new(),
            };
            catalog
                .metrics
                .insert_ephemeral(id, std::rc::Rc::new(metric));
            Ok(id)
        })?;
        let dtype = self.type_view(result_type)?;
        Ok(crate::context::with(|c| {
            c.definition_view(json!({"kind":"Expression","cell":cell.0,"syntax":{"value":raw,"dtype":dtype,"project":project.map(|p|p.facade),"components":[],"memo_name":name}}))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic_plan::{
        identity::{BaseIdentity, BuiltinKind},
        values::{Completed, MetricPlan, MetricType, Source},
        Expr,
    };

    fn assert_grouped_projection(store: &crate::storage::Store, cell: &CellId, view: u64) {
        let spec = store.read_definition(view).unwrap();
        assert_eq!(spec["kind"], "Expression");
        assert_eq!(spec["cell"], cell.0);
        // A grouped source is carried by its immutable cell. The transport
        // has no native metric or plan ID for that source.
        assert_eq!(spec["syntax"]["owned_source"], cell.0);
        assert!(spec["syntax"]["value"].is_null());
        assert_eq!(spec["syntax"]["shape"], "scalar");
        assert_eq!(spec["syntax"]["properties"]["nullable"], false);
        let dtype = spec["syntax"]["dtype"].as_u64().unwrap();
        let definition = store.read_definition(dtype).unwrap();
        let key = definition["key"].as_str().unwrap();
        assert_eq!(
            crate::context::with_sets(|sets| sets.node(key)).unwrap().name,
            "Number"
        );
        let completed = store.cell_result_required(cell).unwrap();
        let OwnedValue::Metric(MetricPlan { source, expression, .. }) = completed.value else {
            panic!("projected cell must retain its metric plan");
        };
        let Source::Group { input, dimensions } = source else {
            panic!("projected cell must retain its grouped source");
        };
        assert!(dimensions.is_empty());
        let Source::Filter { input, predicate: Expr::Node(predicate) } = *input else {
            panic!("group must retain its filtered input");
        };
        assert!(matches!(*input, Source::Unit));
        assert!(matches!(*predicate, crate::formula::Expression::Literal { value, .. } if value == true));
        assert!(matches!(expression, Expr::Node(node)
            if matches!(&*node, crate::formula::Expression::Literal { value, .. } if value == &json!(7))));
    }

    #[test]
    fn projected_metric_and_type_survive_scratch_and_next_decode_without_saved_writes() {
        let store = crate::storage::Store::memory().unwrap();
        let context = std::rc::Rc::new(crate::context::CoreContext::new(store.clone()));
        let (first, cell, before) = crate::context::enter(context.clone(), || {
            context.command("begin").unwrap();
            let cell = store
                .cell_put(&CellFormula {
                    operation: "view-fixture".into(),
                    inputs: vec![],
                    literals: json!(7),
                })
                .unwrap();
            let number = Type::Base(BaseIdentity::Builtin(BuiltinKind::Number));
            let expression = Expr::Node(Box::new(crate::formula::Expression::Literal {
                meta: Default::default(),
                value: json!(7),
            }));
            store
                .cell_complete(
                    &cell,
                    &Completed::new(
                        OwnedValue::Metric(MetricPlan {
                            shape: crate::model::MetricShape::Scalar,
                            source: Source::Group {
                                input: Box::new(Source::Filter {
                                    input: Box::new(Source::Unit),
                                    predicate: Expr::Node(Box::new(crate::formula::Expression::Literal {
                                        meta: Default::default(),
                                        value: json!(true),
                                    })),
                                }),
                                dimensions: vec![],
                            },
                            expression: expression.clone(),
                            formula: expression,
                            properties: crate::metric_create::Properties {
                                nullable: false,
                                unused: false,
                                unused_origins: None,
                            },
                            unique: false,
                        }),
                        StaticType::Metric(MetricType {
                            domain: Type::Base(BaseIdentity::Builtin(BuiltinKind::Unit)),
                            result: number,
                        }),
                    )
                    .unwrap(),
                )
                .unwrap();
            context.flush().unwrap();
            let before = store.stats();
            let graph = Graph::default();
            let first = graph.cell_view(&cell, None).unwrap();
            let second = graph.cell_view(&cell, None).unwrap();
            assert_ne!(first, second);
            assert_grouped_projection(&store, &cell, first);
            assert_grouped_projection(&store, &cell, second);
            context.flush().unwrap();
            assert_grouped_projection(&store, &cell, first);
            assert!(!context.catalog.borrow().metrics.has_ephemeral());
            (first, cell, before)
        });
        let foreign = std::rc::Rc::new(crate::context::CoreContext::default());
        crate::context::enter(foreign.clone(), || {
            assert!(
                foreign.store.read_definition(first).is_err(),
                "foreign store accepted transport view"
            )
        });
        crate::context::enter(context.clone(), || {
            context.clear_decoded();
            assert!(
                store.read_definition(first).is_err(),
                "cleared transport view survived its context lifecycle"
            );
            assert!(!context.catalog.borrow().metrics.has_ephemeral());
            let projected = Graph::default().cell_view(&cell, None).unwrap();
            assert_grouped_projection(&store, &cell, projected);
            context.flush().unwrap();
            let after = store.stats();
            for key in ["object_writes", "record_write_bytes", "cells_created"] {
                assert_eq!(before[key], after[key], "projection wrote {key}");
            }
            context.command("commit").unwrap();
            assert!(context.views.borrow().is_empty());
            context.command("begin").unwrap();
            assert!(store.read_definition(projected).is_err());
            context.command("commit").unwrap();
        });
        let reader = std::rc::Rc::new(crate::context::CoreContext::new(store.clone()));
        crate::context::enter(reader, || {
            let projected = Graph::default().cell_view(&cell, None).unwrap();
            assert_grouped_projection(&store, &cell, projected);
        });
    }
}
