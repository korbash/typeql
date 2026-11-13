//! A project is a view of the store's current name roots, not a saved catalogue.
use super::*;
use serde_json::json;
use std::collections::BTreeMap;

pub(crate) const PROJECT_MODELS: &str = "@project.models";
pub(crate) const PROJECT_MATERIALIZATIONS: &str = "@project.materializations";
pub(crate) const PROJECT_NAMESPACES: &str = "@project.namespaces";
pub(crate) const PROJECT_DECLARATIONS: &str = "@project.declarations";

impl Store {
    pub(crate) fn cell_namespace_view(&self, mut header: Value) -> Result<Value> {
        let scope = header["name"].as_str().ok_or("missing namespace name")?;
        let mut members = BTreeMap::new();
        let mut definitions = BTreeMap::new();
        // Functions are executable Lua exports; their descriptors remain code
        // metadata. Declaration exports always follow the current name roots.
        for (name, value) in header["members"].as_object().into_iter().flatten() {
            if let Some(id) = value.as_u64() {
                if matches!(
                    self.load::<_, facade::Definition>(Role::Definition, &id)?,
                    Some(facade::Definition::Function { .. })
                ) {
                    members.insert(name.clone(), value.clone());
                    let name = name.trim_start_matches("s:");
                    definitions.insert(name.to_owned(), header["definitions"][name].clone());
                }
            }
        }
        for (name, binding) in self.cell_members(scope)? {
            if let Some(facade) = binding.metadata["facade"].as_u64() {
                members.insert(format!("s:{name}"), json!(facade));
                definitions.insert(name, binding.metadata["definition"].clone());
            }
        }
        header["members"] = json!(members);
        header["definitions"] = json!(definitions);
        Ok(header)
    }
    pub(crate) fn cell_project_declarations(&self) -> Result<BTreeMap<u64, u64>> {
        let mut declarations: BTreeMap<u64, (u64, u64)> = BTreeMap::new();
        for (_, _, binding) in self.cell_names()? {
            if let (Some(native), Some(facade)) = (
                binding.metadata["declaration"].as_u64(),
                binding.metadata["facade"].as_u64(),
            ) {
                let rank = binding.metadata["project_rank"].as_u64().unwrap_or(1);
                if declarations
                    .get(&native)
                    .is_none_or(|(previous, _)| rank >= *previous)
                {
                    declarations.insert(native, (rank, facade));
                }
            }
        }
        Ok(declarations
            .into_iter()
            .map(|(native, (_, facade))| (native, facade))
            .collect())
    }
    pub(crate) fn cell_project_view(&self, mut header: Value) -> Result<Value> {
        let references = |scope| -> Result<BTreeMap<String, u64>> {
            self.cell_members(scope)?
                .into_iter()
                .map(|(name, binding)| {
                    let facade = if scope==PROJECT_NAMESPACES {
                        // Namespace code exports still use their executable SDK
                        // descriptor; logical values are current Cell projections.
                        binding.metadata["facade"].as_u64().ok_or("missing namespace code descriptor")?
                    } else {
                        crate::context::with(|c| {
                            let graph = c.module_graph.try_borrow().map_err(|_| crate::CoreError::Internal(
                                "project name projection requested during active graph construction".into(),
                            ))?;
                            graph.name_view(&NameKey{namespace:scope.into(),name:name.clone()})
                        })?
                    };
                    Ok((format!("s:{name}"), facade))
                })
                .collect()
        };
        header["models"] = json!(references(PROJECT_MODELS)?);
        header["materializations"] = json!(references(PROJECT_MATERIALIZATIONS)?);
        header["namespaces"] = json!(references(PROJECT_NAMESPACES)?);
        let mut namespaces = self.cell_members(PROJECT_NAMESPACES)?;
        namespaces.sort_by_key(|(_, binding)| binding.metadata["order"].as_u64().unwrap_or(0));
        header["namespace_order"] = json!(namespaces
            .into_iter()
            .map(|(name, _)| name)
            .collect::<Vec<_>>());
        let declarations = self.cell_project_declarations()?;
        let mut reverse = BTreeMap::new();
        for (_, name, binding) in self.cell_names()? {
            if name == "@reverse" {
                if let Some(target) = binding.metadata["target_plan"].as_u64() {
                    reverse.insert(
                        target.to_string(),
                        json!({"from":binding.metadata["from"],"model":binding.metadata["model"],"target":binding.metadata["target"],"mode":binding.metadata["mode"]}),
                    );
                }
            }
        }
        header["declarations"] = json!(declarations
            .iter()
            .map(|(id, facade)| (id.to_string(), *facade))
            .collect::<BTreeMap<_, _>>());
        header["declaration_members"] = json!(declarations
            .values()
            .enumerate()
            .map(|(index, facade)| (format!("n:{}", index + 1), *facade))
            .collect::<BTreeMap<_, _>>());
        header["reverse"] = json!(reverse);
        Ok(header)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn project_catalogues_follow_current_names_without_republishing_a_descriptor() {
        let db = Store::memory().unwrap();
        let cell = db
            .cell_put(&Formula {
                operation: "literal".into(),
                inputs: vec![],
                literals: json!(1),
            })
            .unwrap();
        let number=crate::semantic_plan::Type::Base(crate::semantic_plan::identity::BaseIdentity::Builtin(crate::semantic_plan::identity::BuiltinKind::Number));
        db.cell_complete(&cell,&crate::semantic_plan::values::Completed::new(crate::semantic_plan::values::Value::Set{plan:crate::semantic_plan::values::SetPlan::Static(number.clone()),source:None},crate::semantic_plan::values::StaticType::Set(number)).unwrap()).unwrap();
        let context=std::rc::Rc::new(crate::context::CoreContext::new(db.clone()));
        crate::context::enter(context.clone(),||{
        let bind = |scope: &str, name: &str, metadata| {
            db.cell_bind(
                scope,
                name,
                &Name {
                    cell: cell.clone(),
                    metadata,
                },
            )
            .unwrap();
        };
        bind(PROJECT_NAMESPACES, "second", json!({"facade":2,"order":2}));
        bind(PROJECT_NAMESPACES, "first", json!({"facade":1,"order":1}));
        bind(PROJECT_MODELS, "Source", json!({"facade":30}));
        bind(PROJECT_MATERIALIZATIONS, "Source", json!({"facade":30}));
        bind("domain", "field", json!({"declaration":40,"facade":41}));
        bind(
            PROJECT_DECLARATIONS,
            "alias",
            json!({"declaration":40,"facade":42,"project_rank":0}),
        );
        bind(
            "domain",
            "@reverse",
            json!({"target_plan":50,"target":51,"model":30,"from":52,"mode":"manual"}),
        );
        let header = json!({"kind":"Project","native_id":100,"name":"model","dialect":"snowflake",
            "models":{"s:stale":999},"declarations":{"999":999}});
        let project=db.allocate().unwrap();
        db.save(Role::Definition,&project,&crate::storage::facade::Definition::Project {
            native_id:100,name:"model".into(),dialect:"snowflake".into(),namespaces:BTreeMap::new(),namespace_order:vec![],
            declarations:BTreeMap::new(),models:BTreeMap::from([("stale".into(),999)]),materializations:BTreeMap::new(),reverse:BTreeMap::new(),
        }).unwrap();
        let before = db.row_writes.get();
        {
            let _writing_graph=context.module_graph.borrow_mut();
            assert!(matches!(db.cell_project_view(header.clone()), Err(crate::CoreError::Internal(message)) if message.contains("active graph construction")));
            let header=db.read_graph_definition(project).unwrap();
            assert_eq!(header["native_id"],100);
            assert!(header.get("models").is_none(),"Graph header cannot carry stale logical roots");
        }
        let view = db.cell_project_view(header.clone()).unwrap();
        for scope in ["models","materializations"] {
            let projected=view[scope]["s:Source"].as_u64().unwrap();
            assert_ne!(projected,30,"persistent facade metadata is not logical authority");
            assert_eq!(db.read_definition(projected).unwrap()["kind"],"Dimension");
        }
        assert_eq!(view["namespaces"], json!({"s:first":1,"s:second":2}));
        assert_eq!(view["namespace_order"], json!(["first", "second"]));
        assert_eq!(view["declarations"], json!({"40":41}));
        assert_eq!(view["declaration_members"], json!({"n:1":41}));
        assert_eq!(
            view["reverse"],
            json!({"50":{"target":51,"model":30,"from":52,"mode":"manual"}})
        );
        assert_eq!(db.row_writes.get(), before);
        db.cell_unbind("domain", "field").unwrap();
        db.cell_unbind(PROJECT_MODELS, "Source").unwrap();
        db.cell_unbind("domain", "@reverse").unwrap();
        let view = db.cell_project_view(header).unwrap();
        assert_eq!(view["declarations"], json!({"40":42}));
        assert_eq!(view["declaration_members"], json!({"n:1":42}));
        assert_eq!(view["models"], json!({}));
        assert_eq!(view["reverse"], json!({}));
        });
    }
}
