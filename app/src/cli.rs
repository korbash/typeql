use crate::{
    saved::{self, SavedReply, SavedRequest},
    tool_bridge::{Bridge, Result},
    workspace::Workspace,
};
use serde_json::{json, Map, Value};
use std::{fs, path::Path};
use typeql_core::read_model::{
    DisplayRequest, DisplayTarget, ExplorerOutput, ExplorerRequest, InspectSelector,
    SavedDisplayScope,
};
use typeql_protocol::protocol::SavedAddress;
fn next<'a>(args: &'a [String], i: &mut usize) -> Result<&'a str> {
    *i += 1;
    args.get(*i)
        .map(String::as_str)
        .ok_or_else(|| "missing option value".into())
}
fn inspect_saved(w: Workspace, name: &str, as_json: bool) -> Result<Value> {
    let selector = if name.ends_with(".lua") {
        InspectSelector::File {
            path: crate::platform::normalized(&w.root.join(name)),
        }
    } else {
        let (namespace, name) = name
            .rsplit_once('.')
            .filter(|(ns, name)| !ns.is_empty() && !name.is_empty())
            .ok_or("inspect requires a saved Lua file or a namespace-qualified name")?;
        InspectSelector::Name {
            namespace: namespace.into(),
            name: name.into(),
        }
    };
    let model = crate::model_builder::ModelBuilder::shared(w)?;
    let view = model
        .execute_saved(SavedRequest::InspectModel(selector), || false)?
        .wire()?;
    if as_json {
        return Ok(view);
    }
    let (label, entries) = if view["kind"] == "dimension" {
        (
            view["dimension"]["type"]["name"].as_str(),
            view["columns"].as_array(),
        )
    } else {
        (view["type"]["name"].as_str(), view["metrics"].as_array())
    };
    let mut output = format!("{}\nType: {}\n", name, label.unwrap_or("?"));
    for entry in entries.into_iter().flatten() {
        let kind = entry["type"]["name"]
            .as_str()
            .or_else(|| entry["typeLabel"].as_str())
            .unwrap_or("?");
        let name = entry["name"].as_str().unwrap_or("?");
        output.push_str(&format!("  {name} : {kind}\n"));
    }
    Ok(Value::String(output))
}

fn inspect(w: Workspace, args: &[String]) -> Result<Value> {
    match args {
        [name] => inspect_saved(w, name, false),
        [name, option] if option == "--json" => inspect_saved(w, name, true),
        _ if args.iter().any(|option| option == "--filter") => {
            Err("The --filter option was removed. Inspect a filtered dimension returned by a saved Lua file.".into())
        }
        _ => Err("usage: typeql inspect FILE.lua|NAMESPACE.NAME [--json]".into()),
    }
}

pub fn fixtures(w: &Workspace, module: &str) -> Result<Value> {
    let manifest =
        crate::lua_worker::read_fixture_manifest(w, module).map_err(|error| error.to_string())?;
    let fixture_project = manifest["project"]
        .as_str()
        .ok_or("fixture module requires a project path")?;
    let workspace = Workspace::load(&w.library.join(fixture_project))?;
    let path = crate::scheduler::module_path(&workspace, &workspace.entrypoint)
        .ok_or("fixture project entrypoint does not exist")?;
    let path = crate::platform::normalized(&path);
    let model = crate::model_builder::ModelBuilder::shared(workspace)?;
    let report = model.rebuild(|| false)?;
    if report["errors"]
        .as_array()
        .is_some_and(|errors| !errors.is_empty())
    {
        return Err(report["errors"].to_string());
    }
    let names = report["names"]
        .as_array()
        .ok_or("fixture rebuild did not return names")?;
    let groups = manifest["groups"]
        .as_object()
        .ok_or("fixture groups must be an object")?;
    let mut result = Map::new();
    for (group_name, group) in groups {
        let queries = group["queries"]
            .as_array()
            .filter(|queries| !queries.is_empty())
            .ok_or_else(|| format!("{group_name}: queries must be a nonempty array"))?;
        let mut compiled_queries = Vec::with_capacity(queries.len());
        for query in queries {
            let selector = query["selector"]
                .as_str()
                .ok_or_else(|| format!("{group_name}: query requires a selector"))?;
            if !query["expected"].is_array()
                && !query["expected_error"].is_string()
                && !query["expected_compile_error"].is_string()
                && !query["shape"].is_object()
            {
                return Err(format!(
                    "{selector}: query requires expected rows, SQL shape or an error"
                ));
            }
            let (namespace, name) = selector
                .rsplit_once('.')
                .ok_or("fixture selector requires a qualified name")?;
            let cell = names
                .iter()
                .find(|entry| entry[0] == namespace && entry[1] == name)
                .and_then(|entry| entry[2]["cell"].as_str())
                .ok_or_else(|| format!("{group_name}: no saved name {selector}"))?;
            let scope = query["view"].as_str().unwrap_or(selector);
            let views = serde_json::from_value(query["view_options"].clone())
                .map_err(|error| error.to_string())?;
            let request = DisplayRequest {
                selector: DisplayTarget::Name {
                    saved: SavedAddress {
                        namespace: namespace.into(),
                        name: name.into(),
                        cell: cell.into(),
                        domain: None,
                    },
                },
                scope: Some(SavedDisplayScope {
                    path: Some(path.clone()),
                    namespace: Some(scope.into()),
                    views,
                }),
            };
            let compiled = compile_saved(&model, request);
            let mut query = query.clone();
            query["name"] = json!(name);
            if query["expected_compile_error"].is_string() {
                query["compile_error"] = compiled.err().map_or(Value::Null, Value::String);
            } else {
                let compiled =
                    compiled.map_err(|error| format!("fixture query {selector}: {error}"))?;
                query["sql"] = json!(compiled.query.sql);
                query["parameters"] = json!(compiled.query.parameters);
                if query["shape"].is_object() {
                    query["inspection"] = saved::wire(compiled.inspection)?;
                    query["grouping"] = json!(compiled.query.grouping);
                    query["dialect"] = json!(compiled.query.dialect);
                }
            }
            compiled_queries.push(query);
        }
        let mut group = group.clone();
        group["queries"] = json!(compiled_queries);
        result.insert(group_name.clone(), group);
    }
    Ok(json!(result))
}

fn schema_check(w: &Workspace, args: &[String]) -> Result<Value> {
    let mut expected = None;
    let mut catalog = None;
    let mut schema = "DEFAULT";
    let mut i = 0;
    while i < args.len() {
        let option = &args[i];
        let value = next(args, &mut i)?;
        match option.as_str() {
            "--expected" => expected = Some(value),
            "--catalog" => catalog = Some(value),
            "--schema" => schema = value,
            _ => return Err(format!("unknown option: {option}")),
        }
        i += 1;
    }
    let read = |path: &str| {
        if Path::new(path).extension().is_some_and(|s| s == "json") {
            serde_json::from_slice(&fs::read(w.root.join(path)).map_err(|error| error.to_string())?)
                .map_err(|error| error.to_string())
        } else {
            let mut bridge = Bridge::new(w)?;
            let result = bridge.request(json!({"op":"file","path":path,"data_only":true}))?;
            bridge.data(&result)
        }
    };
    let expected = read(expected.ok_or("--expected required")?)?;
    let catalog = read(catalog.ok_or("--catalog required")?)?;
    let issues = typeql_core::conformance::compare(&expected, &catalog, schema)
        .map_err(|error| error.to_string())?;
    if !issues.is_empty() {
        return Err(format!(
            "physical schema does not conform:\n{}",
            issues.join("\n")
        ));
    }
    Ok(json!(
        "physical schema conforms to the TypeQL storage contract"
    ))
}
fn specs(w: &Workspace, args: &[String]) -> Result<Value> {
    let modules = if args.is_empty() {
        let mut ms = vec![];
        for e in fs::read_dir(w.root.join("spec")).map_err(|e| e.to_string())? {
            let p = e.map_err(|e| e.to_string())?.path();
            if p.file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.ends_with("_spec.lua"))
            {
                ms.push(format!("spec.{}", p.file_stem().unwrap().to_string_lossy()));
            }
        }
        ms.sort();
        ms
    } else {
        args.to_vec()
    };
    let mut total = 0;
    let mut failed = 0;
    for module in modules {
        let mut b = Bridge::new(w)?;
        let names = b.request(json!({"op":"spec_load","module":module}))?;
        for (i, name) in names.as_array().ok_or("test list")?.iter().enumerate() {
            let name = name.as_str().unwrap();
            if std::env::var("SPEC_FILTER").is_ok_and(|f| !name.contains(&f)) {
                continue;
            }
            eprintln!("[ RUN ] {name}");
            let r = b.request(json!({"op":"spec_run","index":i+1}))?;
            total += 1;
            if r["ok"] == true {
                eprintln!("[  OK ] {name}")
            } else {
                failed += 1;
                eprintln!("[FAIL ] {name}\n{}", r["error"]);
            }
        }
    }
    if total == 0 {
        return Err("no tests matched".into());
    }
    if failed > 0 {
        return Err(format!("{total} tests, {failed} failures"));
    }
    Ok(json!({"tests":total,"failures":failed}))
}
fn compile_saved(
    model: &crate::model_builder::ModelBuilder,
    request: DisplayRequest,
) -> Result<typeql_core::read_model::CompiledProjection> {
    let request = SavedRequest::Explorer(Box::new(ExplorerRequest::Compile(request)));
    let SavedReply::Explorer(ExplorerOutput::Compiled(result)) =
        model.execute_saved(request, || false)?
    else {
        return Err("Unexpected saved SQL response".into());
    };
    Ok(*result)
}

pub fn run(command: &str, args: &[String]) -> Result<i32> {
    let w = Workspace::discover()?;
    if command == "lock" {
        let check_only = match args {
            [] => false,
            [option] if option == "--check" => true,
            _ => return Err("usage: typeql lock [--check]".into()),
        };
        println!("{}", w.lock(check_only)?);
        return Ok(0);
    }
    if matches!(command, "rebuild" | "check") {
        if !args.is_empty() {
            return Err(format!("usage: typeql {command}"));
        }
        let model = crate::model_builder::ModelBuilder::shared(w)?;
        let report = model.rebuild(|| false)?;
        let errors = report["errors"]
            .as_array()
            .is_some_and(|errors| !errors.is_empty());
        println!("{report}");
        return Ok(if command == "check" && errors { 1 } else { 0 });
    }
    if command == "sql" {
        let as_json = match args {
            [] => false,
            [option] if option == "--json" => true,
            _ => return Err("usage: typeql sql [--json]".into()),
        };
        let path = crate::scheduler::module_path(&w, &w.entrypoint)
            .ok_or("saved entrypoint does not exist")?;
        let request = DisplayRequest {
            selector: DisplayTarget::File {
                path: crate::platform::normalized(&path),
            },
            scope: None,
        };
        let model = crate::model_builder::ModelBuilder::shared(w)?;
        let report = model.rebuild(|| false)?;
        if report["errors"]
            .as_array()
            .is_some_and(|errors| !errors.is_empty())
        {
            return Err(report["errors"].to_string());
        }
        let compiled = compile_saved(&model, request)?;
        if as_json {
            println!("{}", saved::wire(compiled)?);
        } else {
            println!("{}", compiled.query.sql);
        }
        return Ok(0);
    }
    if command == "preview" {
        let result = match args {
            [name, mode] if mode == "--inspect" => inspect_saved(w, name, true)?,
            [mode, _] if mode == "--explorer" || mode == "--compile" => {
                let model = crate::model_builder::ModelBuilder::shared(w)?;
                let request = crate::requests::explorer_args(args)?;
                let contract = crate::requests::explorer_contract(&request);
                let reply =
                    model.execute_saved(SavedRequest::Explorer(Box::new(request)), || false)?;
                crate::requests::explorer_wire(contract, reply)?
            }
            _ => return Err("usage: typeql preview FILE.lua|NAMESPACE.NAME --inspect".into()),
        };
        println!("{result}");
        return Ok(0);
    }
    if command == "benchmark" {
        return Err("The legacy Explorer benchmark has been removed.".into());
    }
    if command == "doctor" {
        let read_json = |path| {
            fs::read(path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        };
        println!(
            "{}",
            json!({"project":w.root,"sdk":w.library,"entrypoint":w.entrypoint,"version":env!("CARGO_PKG_VERSION"),"manifest":read_json(w.library.join("sdk.json")),"pin":read_json(w.root.join("typeql.lock")),"local_override":read_json(w.root.join("typeql.local.json"))})
        );
        return Ok(0);
    }
    let result = if command == "inspect" {
        inspect(w, args)?
    } else if command == "test" {
        specs(&w, args)?
    } else if command == "fixtures" {
        fixtures(&w, args.first().ok_or("fixtures requires MODULE")?)?
    } else if command == "schema-check" {
        schema_check(&w, args)?
    } else if command == "schema" {
        let model = crate::model_builder::ModelBuilder::shared(w)?;
        model
            .execute_saved(SavedRequest::Schema, || false)?
            .wire()?
    } else {
        return Err(format!("unknown command: {command}"));
    };
    if let Some(s) = result.as_str() {
        println!("{s}")
    } else {
        println!("{result}")
    }
    Ok(0)
}
