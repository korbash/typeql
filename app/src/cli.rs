use crate::{
    tool_bridge::{Bridge, Result},
    workspace::Workspace,
};
use serde_json::{json, Map, Value};
use std::{fs, path::Path, time::Instant};
fn path_parts(path: &str) -> Result<Vec<&str>> {
    let parts: Vec<_> = path.split('.').collect();
    if parts.iter().any(|p| {
        p.is_empty()
            || !p
                .chars()
                .enumerate()
                .all(|(i, c)| c == '_' || c.is_ascii_alphabetic() || (i > 0 && c.is_ascii_digit()))
    }) {
        return Err(format!("invalid model path: {path}"));
    }
    Ok(parts)
}
fn resolve(b: &mut Bridge, registry: &Value, path: &str, entrypoint: &str) -> Result<Value> {
    let mut parts = path_parts(path)?;
    if parts.len() > 1 && parts[0] == entrypoint.split('.').next().unwrap_or("") {
        parts.remove(0);
    }
    let mut v = b.get(registry, parts[0])?;
    if v.is_null() {
        for group in ["dimensions", "metrics", "base", "tables"] {
            let g = b.get(registry, group)?;
            if !g.is_null() {
                v = b.get(&g, parts[0])?;
                if !v.is_null() {
                    break;
                }
            }
        }
    }
    for p in &parts[1..] {
        if v.is_null() {
            break;
        }
        v = b.get(&v, *p)?;
    }
    if v.is_null() {
        Err(format!("unknown model: {path}"))
    } else {
        Ok(v)
    }
}
fn next<'a>(args: &'a [String], i: &mut usize) -> Result<&'a str> {
    *i += 1;
    args.get(*i)
        .map(String::as_str)
        .ok_or_else(|| "missing option value".into())
}
fn inspect(b: &mut Bridge, r: &Value, w: &Workspace, args: &[String]) -> Result<Value> {
    let name = args.first().ok_or("inspect requires MODEL")?;
    let mut model = resolve(b, r, name, &w.entrypoint)?;
    let mut filters = vec![];
    let mut as_json = false;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => as_json = true,
            "--filter" => {
                let f = next(args, &mut i)?;
                let (key, raw) = f
                    .split_once('=')
                    .filter(|(_, v)| !v.is_empty())
                    .ok_or("expected FIELD=VALUE")?;
                let mut field = model.clone();
                for part in path_parts(key)? {
                    field = b.get(&field, part)?;
                }
                let value = serde_json::from_str::<Value>(raw)
                    .ok()
                    .filter(|v| v.is_boolean() || v.is_number())
                    .unwrap_or(json!(raw));
                let predicate = b.method(&field, "eq", vec![value])?;
                model = b.method(&model, "filter", vec![predicate])?;
                filters.push(f.to_owned())
            }
            v => return Err(format!("unknown inspect option: {v}")),
        }
        i += 1;
    }
    let info = b.request(json!({"op":"interface","object":model}))?;
    if as_json {
        return Ok(info);
    }
    let mut s = format!("Model: {name}\n");
    for f in filters {
        s += &format!("Filter: {f}\n")
    }
    s += &format!("Type:  {}\n", info["type"].as_str().unwrap_or("?"));
    for (key, title) in [
        ("metrics", "Metrics"),
        ("functions", "Functions"),
        ("common_functions", "Common functions"),
    ] {
        let entries = info[key].as_array().ok_or("invalid interface")?;
        s += &format!("\n{title} ({})\n", entries.len());
        for e in entries {
            let name = e["name"].as_str().unwrap_or("?");
            if key == "metrics" {
                s += &format!(
                    "  {name} : {}\n",
                    e["error"].as_str().or(e["type"].as_str()).unwrap_or("?")
                )
            } else {
                s += &format!(
                    "  {name}{}  [{}]\n",
                    if e["kind"] == "operator" { "" } else { "()" },
                    e["capability"].as_str().unwrap_or("?")
                )
            }
        }
    }
    Ok(json!(s))
}
fn compile(b: &mut Bridge, r: &Value, args: &[String]) -> Result<Value> {
    let name = args.first().ok_or("sql requires QUERY or --list")?;
    let queries = b.get(r, "queries")?;
    if name == "--list" {
        let names = b.get(&queries, "names")?;
        if names.is_null() {
            let mut names = b.keys(&queries)?;
            names.sort();
            return Ok(json!(names));
        }
        return b.data(&names);
    }
    let mut options = Map::new();
    let mut as_json = false;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--json" => as_json = true,
            "--shift" => {
                let value = next(args, &mut i)?
                    .parse::<u64>()
                    .map_err(|_| "--shift requires a non-negative integer")?;
                options.insert("shift".into(), json!(value));
            }
            a => return Err(format!("unknown sql option: {a}")),
        }
        i += 1;
    }
    let factory = b.get(&queries, name.as_str())?;
    if factory.is_null() {
        return Err(format!("unknown query: {name}"));
    }
    let query = b.call(&factory, vec![json!(options)])?;
    let project = b.get(r, "project")?;
    let result = b.method(
        &project,
        if as_json { "compile" } else { "compile_sql" },
        vec![query],
    )?;
    b.data(&result)
}
fn export_group(b: &mut Bridge, g: &Value) -> Result<Value> {
    let project = b.get(g, "project")?;
    let tables = b.get(g, "tables")?;
    let queries = b.get(g, "queries")?;
    let rows = b.get(g, "rows")?;
    let expected = b.get(g, "expected")?;
    let expected_errors = b.get(g, "expected_errors")?;
    let bindings = b.get(g, "bindings")?;
    let mut ts = vec![];
    for name in b.keys(&tables)? {
        let table = b.get(&tables, name.as_str())?;
        let storage = b.method(&table, "materialization", vec![])?;
        let storage = b.data(&storage)?;
        let fields = b.request(json!({"op":"fields","object":table}))?;
        let data = if rows.is_null() {
            json!([])
        } else {
            let v = b.get(&rows, name.as_str())?;
            if v.is_null() {
                json!([])
            } else {
                b.data(&v)?
            }
        };
        ts.push(json!({"database":storage["database"],"name":storage["table"],"fields":fields,"rows":data}));
    }
    let mut qs = vec![];
    for name in b.keys(&queries)? {
        let q = b.get(&queries, name.as_str())?;
        let sql = b
            .method(&project, "compile_sql", vec![q.clone()])
            .map_err(|error| format!("query {name}: {error}"))?;
        let params = b.method(&project, "parameters", vec![q])?;
        let params = b.data(&params)?;
        let exp = if expected.is_null() {
            Value::Null
        } else {
            let v = b.get(&expected, name.as_str())?;
            b.data(&v)?
        };
        let mut entry = json!({"name":name,"sql":sql,"parameters":params});
        if !exp.is_null() {
            entry["expected"] = exp;
        }
        if !expected_errors.is_null() {
            let error = b.get(&expected_errors, name.as_str())?;
            if !error.is_null() {
                entry["expected_error"] = b.data(&error)?;
            }
        }
        qs.push(entry);
    }
    let normalize = b.get(g, "normalize_dates")?;
    let mut result = json!({"tables":ts,"queries":qs});
    if !bindings.is_null() {
        result["bindings"] = b.data(&bindings)?;
    }
    if !normalize.is_null() {
        result["normalize_dates"] = normalize;
    }
    Ok(result)
}
pub fn fixtures(w: &Workspace, module: &str) -> Result<Value> {
    let mut b = Bridge::new(w)?;
    let m = b.module(module)?;
    let kind = b.request(json!({"op":"type","object":m}))?;
    let groups = if kind == "function" {
        b.call(&m, vec![])?
    } else {
        m
    };
    let mut result = Map::new();
    for name in b.keys(&groups)? {
        let group = b.get(&groups, name.as_str())?;
        let exported = export_group(&mut b, &group)
            .map_err(|error| format!("fixture group {name}: {error}"))?;
        result.insert(name, exported);
    }
    b.request(json!({"op":"validate"}))?;
    Ok(json!(result))
}
fn schema(b: &mut Bridge, r: &Value) -> Result<Value> {
    let tables = b.get(r, "tables")?;
    let mut result = vec![];
    for name in b.keys(&tables)? {
        let t = b.get(&tables, name.as_str())?;
        let storage = b.method(&t, "materialization", vec![])?;
        let s = b.data(&storage)?;
        let fields = b.request(json!({"op":"fields","object":t}))?;
        result.push(json!({"name":name,"schema":s["database"],"table":s["table"],"fields":fields}));
    }
    result.sort_by_key(|v| v["table"].as_str().unwrap_or("").to_owned());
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
fn measured(b: &mut Bridge, r: &Value, arguments: Value) -> Result<(Value, Value)> {
    let before = b.request(json!({"op":"diagnostics"}))?;
    let start = Instant::now();
    let data = b.invoke_data("typeql.explorer", "run", vec![r.clone(), arguments])?;
    let wall = start.elapsed().as_secs_f64() * 1000.;
    let after = b.request(json!({"op":"diagnostics"}))?;
    Ok((
        data.clone(),
        json!({"wall_ms":wall,"result_bytes":data.to_string().len(),"before":before,"after":after}),
    ))
}
fn benchmark(b: &mut Bridge, r: &Value, args: &[String], load_ms: f64) -> Result<Value> {
    let path = args
        .first()
        .ok_or("benchmark requires MODEL [SNAPSHOT_FILE]")?;
    if args.len() > 2 {
        return Err("benchmark requires MODEL [SNAPSHOT_FILE]".into());
    }
    let mut phases = Map::new();
    phases.insert(
        "model".into(),
        json!({"wall_ms":load_ms,"after":b.request(json!({"op":"diagnostics"}))?}),
    );
    let (graph, phase) = measured(b, r, json!(["--graph"]))?;
    phases.insert("graph".into(), phase);
    let mut description = Value::Null;
    for i in 0..3 {
        let (v, p) = measured(b, r, json!([path, "--inspect"]))?;
        description = v;
        phases.insert(format!("description_{i}"), p);
    }
    let (resource, p) = measured(
        b,
        r,
        json!(["--explorer", json!({"method":"resource"}).to_string()]),
    )?;
    phases.insert("resource".into(), p);
    let order: Vec<_> = resource["namespaces"]
        .as_array()
        .ok_or("resource namespaces")?
        .iter()
        .map(|n| n["name"].clone())
        .collect();
    let options = json!({"kind":"graph","depth":1,"direction":"out","query":"","order":order});
    let (opened, p) = measured(
        b,
        r,
        json!([
            "--explorer",
            json!({"method":"open","selector":{"path":path},"options":options}).to_string()
        ]),
    )?;
    phases.insert("open".into(), p);
    for i in 0..5 {
        let request = json!({"method":"open","selector":{"path":path},"options":options});
        let (_, p) = measured(b, r, json!(["--explorer", request.to_string()]))?;
        phases.insert(format!("view_{i}"), p);
    }
    for kind in ["graph", "types"] {
        let request = json!({"method":"open","selector":{"path":path},"options":{"kind":kind,"focus":opened["root"],"depth":1,"direction":"out","order":order}});
        let (_, p) = measured(b, r, json!(["--explorer", request.to_string()]))?;
        phases.insert(format!("expanded_{kind}"), p);
    }
    if let Some(file) = args.get(1) {
        fs::write(
            file,
            json!({"graph":graph,"description":description}).to_string(),
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(
        json!({"path":path,"phases":phases,"timing":"wall includes bridge transport; native CPU, Lua CPU/memory, operation and cache counters are explicit runtime diagnostics"}),
    )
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
    if command == "preview" && args.first().is_some_and(|arg|arg=="--explorer")
        && args.get(1).and_then(|arg|serde_json::from_str::<Value>(arg).ok()).is_some_and(|packet|packet["method"]=="display") {
        let model=crate::model_builder::ModelBuilder::shared(w)?;
        println!("{}",model.execute_saved("explorer",json!({"args":args}),None,||false)?);
        return Ok(0);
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
    let result = if command == "test" {
        specs(&w, args)?
    } else if command == "fixtures" {
        fixtures(&w, args.first().ok_or("fixtures requires MODULE")?)?
    } else {
        let mut b = Bridge::new(&w)?;
        if command == "schema-check" {
            let mut expected = None;
            let mut catalog = None;
            let mut schema = "DEFAULT".to_string();
            let mut i = 0;
            while i < args.len() {
                let option = &args[i];
                let value = next(args, &mut i)?;
                match option.as_str() {
                    "--expected" => expected = Some(value.to_owned()),
                    "--catalog" => catalog = Some(value.to_owned()),
                    "--schema" => schema = value.to_owned(),
                    _ => return Err(format!("unknown option: {option}")),
                }
                i += 1;
            }
            let mut data = vec![];
            for path in [
                expected.ok_or("--expected required")?,
                catalog.ok_or("--catalog required")?,
            ] {
                let v = if Path::new(&path).extension().is_some_and(|s| s == "json") {
                    serde_json::from_slice(&fs::read(w.root.join(path)).map_err(|e| e.to_string())?)
                        .map_err(|e| e.to_string())?
                } else {
                    b.request(json!({"op":"file","path":path,"data_only":true}))?
                };
                data.push(v);
            }
            data.push(json!({"schema":schema}));
            b.invoke("typeql.conformance", "assert_matches", data)?;
            json!("physical schema conforms to the TypeQL storage contract")
        } else {
            if command == "benchmark" {
                b.request(json!({"op":"diagnostics"}))?;
            }
            let start = Instant::now();
            let r = b.request(json!({"op":"load"}))?;
            let ms = start.elapsed().as_secs_f64() * 1000.;
            match command {
                "sql" => compile(&mut b, &r, args)?,
                "inspect" => inspect(&mut b, &r, &w, args)?,
                "schema" => schema(&mut b, &r)?,
                "preview" => b.invoke_data("typeql.explorer", "run", vec![r, json!(args)])?,
                "benchmark" => benchmark(&mut b, &r, args, ms)?,
                _ => return Err(format!("unknown command: {command}")),
            }
        }
    };
    if let Some(s) = result.as_str() {
        println!("{s}")
    } else {
        println!("{result}")
    }
    Ok(0)
}
