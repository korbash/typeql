use crate::{
    saved::{self, SavedReply, SavedRequest},
    tool_bridge::{Bridge, Result},
    workspace::Workspace,
};
use serde_json::{json, Map, Value};
use std::fs;
use typeql_core::read_model::{
    DisplayRequest, DisplayTarget, ExplorerRequest, InspectSelector, SavedDisplayScope,
};
use typeql_protocol::protocol::SavedAddress;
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
    let path = workspace.root.join(manifest["view"].as_str().unwrap_or("project.lua"));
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
                max_lag: None,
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
                query["compile_error"] = compiled.err().map_or(Value::Null, |error| json!(error.to_string()));
            } else {
                let compiled =
                    compiled.map_err(|error| format!("fixture query {selector}: {error}"))?;
                query["sql"] = json!(compiled.query.sql);
                query["parameters"] = json!(compiled.query.parameters);
                if query["shape"].is_object() {
                    query["inspection"] = compiled.inspection;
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
            let name = name
                .as_str()
                .ok_or("Expected a Lua test name to be a string")?;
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
#[derive(serde::Deserialize, serde::Serialize)]
struct SavedSql {
    #[serde(flatten)]
    query: typeql_core::read_model::CompiledQuery,
    version: u64,
    inspection: Value,
}

fn check_declarations(model: &crate::model_builder::ModelBuilder) -> Result<()> {
    let errors = model.rebuild_errors(|| false)?;
    if errors.as_array().is_some_and(|errors| !errors.is_empty()) {
        return Err(errors.to_string());
    }
    Ok(())
}

fn compile_saved(
    model: &crate::model_builder::ModelBuilder,
    request: DisplayRequest,
) -> std::result::Result<SavedSql, saved::RequestFailure> {
    let request = SavedRequest::Explorer(Box::new(ExplorerRequest::Compile(request)));
    let SavedReply::Explorer(result) = model.execute_saved(request, || false)? else {
        return Err("Unexpected saved SQL response".into());
    };
    serde_json::from_value(result).map_err(|error| error.to_string().into())
}

pub const SQL_USAGE: &str = "usage: typeql sql [FILE.lua] [--json|--explain] [--max-lag Nm|Nh]";

#[derive(Debug, PartialEq, Eq)]
enum SqlOutput {
    Text,
    Json,
    Explain,
}

fn parse_max_lag(value: &str) -> Result<u64> {
    let invalid =
        || format!("invalid --max-lag {value:?}: expected nonnegative minutes or hours (15m, 2h)");
    let (digits, scale) = if let Some(minutes) = value.strip_suffix('m') {
        (minutes, 60)
    } else if let Some(hours) = value.strip_suffix('h') {
        (hours, 3600)
    } else {
        return Err(invalid());
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid());
    }
    digits
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(scale))
        .ok_or_else(|| format!("--max-lag {value:?} overflows seconds"))
}

fn sql_args(args: &[String]) -> Result<(&str, SqlOutput, Option<u64>)> {
    let mut args = args.iter().map(String::as_str).peekable();
    let file = args
        .next_if(|arg| !arg.starts_with("--") && arg.ends_with(".lua"))
        .unwrap_or("project.lua");
    let mut output = SqlOutput::Text;
    let mut max_lag = None;
    while let Some(option) = args.next() {
        match option {
            "--json" if output == SqlOutput::Text => output = SqlOutput::Json,
            "--explain" if output == SqlOutput::Text => output = SqlOutput::Explain,
            "--max-lag" if max_lag.is_none() => {
                max_lag = Some(parse_max_lag(args.next().ok_or(SQL_USAGE)?)?);
            }
            _ => return Err(SQL_USAGE.into()),
        }
    }
    Ok((file, output, max_lag))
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
        let report = if command == "check" {
            model.check(|| false)?
        } else {
            model.rebuild(|| false)?
        };
        let errors = report["errors"]
            .as_array()
            .is_some_and(|errors| !errors.is_empty());
        println!("{report}");
        return Ok(if command == "check" && errors { 1 } else { 0 });
    }
    if command == "sql" {
        let (file, output, max_lag) = sql_args(args)?;
        let path = w.root.join(file);
        let request = DisplayRequest {
            max_lag,
            selector: DisplayTarget::File {
                path: crate::platform::normalized(&path),
            },
            scope: None,
        };
        let model = crate::model_builder::ModelBuilder::shared(w)?;
        check_declarations(&model)?;
        let compiled = compile_saved(&model, request)?;
        if output == SqlOutput::Json {
            println!("{}", saved::wire(compiled)?);
        } else {
            println!("{}", compiled.query.sql);
            if output == SqlOutput::Explain {
                // Why the query reads these tables of each stored set
                // (semantics §5.4.2), as SQL comments after the query.
                for choice in &compiled.query.materializations {
                    let text = serde_json::to_string_pretty(choice).map_err(|error| error.to_string())?;
                    for line in text.lines() {
                        println!("-- {line}");
                    }
                }
            }
        }
        return Ok(0);
    }
    if command == "preview" {
        let result = match args {
            [name, mode] if mode == "--inspect" => inspect_saved(w, name, true)?,
            [mode, _] if mode == "--explorer" || mode == "--compile" => {
                let model = crate::model_builder::ModelBuilder::shared(w)?;
                if mode == "--compile" {
                    check_declarations(&model)?;
                }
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
    if command == "doctor" {
        let read_json = |path| {
            fs::read(path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        };
        // Only the workspace and environment are loaded, so an unrelated invalid
        // setting such as PORT does not hide the execution limits.
        let execution = w
            .execution()
            .map_err(|error| crate::web::ApiError::new(500, error))
            .and_then(|project| {
                let environment =
                    crate::web::settings::environment(&w.root, std::env::vars().collect())?;
                crate::web::execution::ExecutionLimits::resolve(project.as_deref(), &environment)
            });
        let (execution, code) = match execution {
            Ok(limits) => (limits.doctor(), 0),
            Err(error) => (json!({"error": error.message}), 1),
        };
        println!(
            "{}",
            json!({"project":w.root,"sdk":w.library,"version":env!("CARGO_PKG_VERSION"),"manifest":read_json(w.library.join("sdk.json")),"pin":read_json(w.root.join("typeql.lock")),"local_override":read_json(w.root.join("typeql.local.json")),"execution":execution})
        );
        return Ok(code);
    }
    let result = if command == "inspect" {
        inspect(w, args)?
    } else if command == "test" {
        specs(&w, args)?
    } else if command == "fixtures" {
        fixtures(&w, args.first().ok_or("fixtures requires MODULE")?)?
    } else if command == "schema" {
        let model = crate::model_builder::ModelBuilder::shared(w)?;
        let schema = model
            .execute_saved(SavedRequest::Schema, || false)?
            .wire()?;
        // The printed schema follows protocol/explorer.schema.json.
        typeql_protocol::contract::validate("Schema", &schema)?;
        schema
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

#[cfg(feature = "sql-check")]
pub struct ProjectProbe {
    pub diagnostics: Value,
    pub compiled: Option<typeql_core::read_model::CompiledQuery>,
    pub parse_work: typeql_protocol::lua::ParseWork,
}

/// Check a synthetic project with the normal saved builder and query planner,
/// without starting a separate workspace owner or shelling out to the CLI.
#[cfg(feature = "sql-check")]
pub fn probe_project(
    w: Workspace,
    path: &std::path::Path,
    check_all_views: bool,
    rebuild: &mut std::time::Duration,
    plan: &mut std::time::Duration,
) -> Result<ProjectProbe> {
    let request = DisplayRequest {
        max_lag: None,
        selector: DisplayTarget::File {
            path: crate::platform::normalized(&path),
        },
        scope: None,
    };
    let start = std::time::Instant::now();
    let model = crate::model_builder::ModelBuilder::owned_with_watcher(w, false)?;
    let observed = |diagnostics, compiled| ProjectProbe {
        diagnostics,
        compiled,
        parse_work: model.host.parse_work().clone(),
    };
    let check = || -> Result<Value> {
        let SavedReply::Checked(errors) = model.execute_saved(SavedRequest::Check, || false)? else {
            return Err("Unexpected check response".into());
        };
        Ok(errors)
    };
    // Compile the entry view only once in the common single-model case.
    // On failure use check's diagnostic selection and declaration locations.
    let errors = if check_all_views {
        check()?
    } else {
        model.rebuild_errors(|| false)?
    };
    *rebuild = start.elapsed();
    let start = std::time::Instant::now();
    if !errors.as_array().is_some_and(Vec::is_empty) {
        return Ok(observed(if check_all_views { errors } else { check()? }, None));
    }
    let compiled = compile_saved(&model, request);
    *plan = start.elapsed();
    match compiled {
        Ok(compiled) => Ok(observed(errors, Some(compiled.query))),
        Err(error) if matches!(error.data, Some(typeql_core::ReadFailure::NoReturnedDimension)) => {
            Ok(observed(errors, None))
        }
        Err(error) => {
            let mut errors = check()?;
            if errors.as_array().is_some_and(Vec::is_empty) {
                Err(error.into())
            } else {
                // Check supplies the diagnostic site. Preserve the existing
                // typed compile failure when it identifies that one diagnostic.
                if let (Some(data), Some([diagnostic])) =
                    (&error.data, errors.as_array_mut().map(Vec::as_mut_slice))
                {
                    if diagnostic.get("code").is_none() && diagnostic["message"] == error.message {
                        diagnostic["code"] = saved::wire(data)?["kind"].clone();
                    }
                }
                Ok(observed(errors, None))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sql_max_lag_converts_whole_minutes_and_hours_to_seconds() {
        let args = ["report.lua", "--max-lag", "15m", "--json"].map(String::from);
        assert_eq!(
            sql_args(&args).unwrap(),
            ("report.lua", SqlOutput::Json, Some(900))
        );
        let args = ["--explain", "--max-lag", "2h"].map(String::from);
        assert_eq!(
            sql_args(&args).unwrap(),
            ("project.lua", SqlOutput::Explain, Some(7200))
        );
        assert_eq!(parse_max_lag("0m").unwrap(), 0);
        assert_eq!(
            sql_args(&[]).unwrap(),
            ("project.lua", SqlOutput::Text, None)
        );
    }

    #[test]
    fn sql_rejects_malformed_or_ambiguous_lag_options() {
        for value in [
            "",
            "m",
            "15",
            "15s",
            "1.5h",
            "-1m",
            "+1m",
            "1h5m",
            " 2h",
            "18446744073709551616m",
            "18446744073709551615h",
        ] {
            assert!(
                parse_max_lag(value).unwrap_err().contains("--max-lag"),
                "{value}"
            );
        }
        for options in [
            "--max-lag",
            "--max-log 1h",
            "--max-lag 1m --max-lag 2h",
            "--max-lag 1m --json --explain",
        ] {
            let args = options
                .split_whitespace()
                .map(String::from)
                .collect::<Vec<_>>();
            assert!(sql_args(&args).is_err(), "{options}");
        }
    }

    #[test]
    fn compile_packet_preserves_zero_and_omits_unspecified_lag() {
        let mut packet = json!({"selector": {"path": "report.lua"}});
        for lag in [None, Some(0), Some(900)] {
            if let Some(seconds) = lag {
                packet["max_lag"] = json!(seconds);
            }
            let args = ["--compile".into(), packet.to_string()];
            let request = crate::requests::explorer_args(&args).unwrap();
            let saved = SavedRequest::Explorer(Box::new(request));
            let wire = saved::wire(saved).unwrap();
            assert_eq!(
                wire["request"]["request"].get("max_lag").cloned(),
                lag.map(|n| json!(n))
            );
            let SavedRequest::Explorer(request) = serde_json::from_value(wire).unwrap() else {
                panic!("expected explorer");
            };
            let ExplorerRequest::Compile(request) = *request else {
                panic!("expected compile");
            };
            assert_eq!(request.max_lag, lag);
        }
    }
}
