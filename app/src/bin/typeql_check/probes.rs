//! Saved-model regression corpus. Each fixture gets independent project files,
//! a fresh model, and a fresh SQLite database.
use crate::sql;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};
use typeql_lsp::{cli::probe_project, workspace::Workspace};

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Case {
    suite: String,
    name: String,
    expected: Value,
}

impl Case {
    fn id(&self) -> String {
        format!("{}/{}", self.suite, self.name)
    }

    fn source(&self, corpus: &Path, sdk: &Path) -> PathBuf {
        match self.expected["source"].as_str() {
            Some(path) => sdk.join(path),
            None => corpus.join(&self.suite).join(format!("{}.lua", self.name)),
        }
    }
}

fn read(path: &Path) -> Result<Value, String> {
    let bytes = fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
    serde_json::from_slice(&bytes).map_err(|error| format!("{}: {error}", path.display()))
}

fn install_modules(from: &Path, to: &Path) -> std::io::Result<()> {
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let destination = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            fs::create_dir(&destination)?;
            install_modules(&entry.path(), &destination)?;
        } else {
            fs::copy(entry.path(), destination)?;
        }
    }
    Ok(())
}

#[derive(Default)]
struct Timing {
    setup: Duration,
    rebuild: Duration,
    plan: Duration,
    inspect_sql: Duration,
    sqlite: Duration,
}

fn stable(text: &str, project: &Path, sdk: &Path) -> String {
    let mut text = text
        .split("\nstack traceback:")
        .next()
        .unwrap_or(text)
        .to_owned();
    for (path, replacement) in [(project, ""), (sdk, "<sdk>/")] {
        let path = path.to_string_lossy().replace('\\', "/");
        text = text.replace(&format!("{path}/"), replacement);
        if text.contains("...") {
            // Lua elides the leading bytes of paths in a traceback.
            for (offset, _) in path.char_indices() {
                let abbreviated = format!("...{}/", &path[offset..]);
                if text.contains(&abbreviated) {
                    text = text.replace(&abbreviated, replacement);
                }
            }
        }
    }
    text
}

fn observe(
    case: &Case,
    corpus: &Path,
    sdk: &Path,
    scratch: &Path,
    shared: &[(OsString, Vec<u8>)],
    timing: &mut Timing,
) -> Result<Value, Box<dyn std::error::Error>> {
    let setup = Instant::now();
    let project = scratch.join(case.id().replace('/', "-"));
    fs::create_dir(&project)?;
    let _project = Scratch(project.clone());
    let source = corpus.join(&case.suite);
    // Independent files retain stable source stamps while other probes
    // start and finish. Creating or removing hard links changes ctime.
    for (name, bytes) in shared {
        fs::write(project.join(name), bytes)?;
    }
    let modules = source.join(format!("{}.d", case.name));
    if modules.is_dir() {
        install_modules(&modules, &project)?;
    }
    let script = case.source(corpus, sdk);
    let entry = project.join("project.lua");
    fs::copy(script, &entry)?;
    if case.expected["lua_syntax"] == true {
        // A Lua register-limit failure cannot produce a model. Reuse the
        // native Lua check here before the more expensive saved-source recovery.
        if let Err(message) =
            typeql_lsp::lua_worker::check_files(&[entry.to_string_lossy().into_owned()])
        {
            let message = stable(&message, &project, sdk);
            let line = message
                .split_once("project.lua:")
                .and_then(|(_, site)| site.split(':').next())
                .ok_or("missing syntax error location")?
                .parse::<usize>()?;
            return Ok(
                json!({"status":"diagnostic","diagnostics":[{"path":"project.lua","line":line,"message":message}]}),
            );
        }
    }
    fs::write(
        project.join("typeql.json"),
        serde_json::to_vec(&json!({
            "library": sdk, "entrypoint": "project",
        }))?,
    )?;
    let workspace = Workspace::load(&project)?;
    timing.setup = setup.elapsed();
    let (diagnostics, compiled) =
        probe_project(workspace, modules.is_dir(), &mut timing.rebuild, &mut timing.plan)?;
    let Some(compiled) = compiled else {
        let mut diagnostics = diagnostics
            .as_array()
            .ok_or("invalid diagnostics")?
            .iter()
            .map(|error| {
                json!({
                    "path": stable(error["path"].as_str().unwrap_or_default(), &project, sdk),
                    "line": error["line"],
                    "message": stable(error["message"].as_str().unwrap_or_default(), &project, sdk),
                })
            })
            .collect::<Vec<_>>();
        if diagnostics.is_empty() {
            return Ok(json!({"status":"ok", "no_result":true}));
        }
        diagnostics.sort_by_key(Value::to_string);
        return Ok(json!({"status":"diagnostic", "diagnostics":diagnostics}));
    };
    let inspect_sql = Instant::now();
    let query = sql::ProbeQuery::parse(&compiled.sql);
    let mut observed = json!({"metrics": query.metrics(compiled.sql.len())});
    let mut forbidden = query.conjunction_violations();
    if let Some(excludes) = case.expected["excludes"].as_array() {
        forbidden.extend(excludes
            .iter()
            .filter_map(Value::as_str)
            .filter(|fragment| compiled.sql.contains(fragment))
            .map(str::to_owned));
    }
    timing.inspect_sql = inspect_sql.elapsed();
    observed["forbidden_sql"] = json!(forbidden);
    if case.expected["status"] == "plan_only" {
        observed["status"] = json!("plan_only");
        return Ok(observed);
    }
    let sqlite = Instant::now();
    let tables = match case.expected["tables"].as_str() {
        Some(name) => read(&corpus.join("tables").join(format!("{name}.json")))?,
        None => json!([]),
    };
    let named = case.expected["rows"]
        .as_array()
        .and_then(|rows| rows.first())
        .is_some_and(Value::is_object);
    let bindings = json!({});
    let result = sql::probe_rows(
        query,
        &compiled.sql,
        &json!(compiled.parameters),
        &tables,
        case.expected.get("bindings").unwrap_or(&bindings),
        named,
    );
    timing.sqlite = sqlite.elapsed();
    let outcome = match result {
        Ok((columns, mut rows)) => {
            sort_rows(&mut rows);
            json!({"status":"ok", "columns":columns, "rows":rows})
        }
        Err(error) => {
            let message = match error {
                // SQL text and offsets are already covered by the structural snapshot.
                rusqlite::Error::SqlInputError { msg, .. } => msg,
                rusqlite::Error::SqliteFailure(code, _)
                    if code.code == rusqlite::ErrorCode::OperationInterrupted =>
                {
                    format!("SQLite exceeded the {}-instruction probe budget", sql::PROBE_VM_STEPS)
                }
                _ => error.to_string(),
            };
            json!({"status":"execution_error", "error":message})
        }
    };
    observed.as_object_mut().unwrap().extend(outcome.as_object().unwrap().clone());
    Ok(observed)
}

fn sort_rows(rows: &mut [Value]) {
    rows.sort_by_cached_key(Value::to_string);
}

fn suite_cases(corpus: &Path, sdk: &Path) -> Result<Vec<Case>, String> {
    let mut suites = BTreeSet::new();
    let mut cases = Vec::new();
    let entries = || fs::read_dir(corpus).map_err(|error| error.to_string());
    for entry in entries()? {
        let path = entry.map_err(|error| error.to_string())?.path();
        if path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        let suite = path.file_stem().unwrap().to_string_lossy().into_owned();
        let manifest = read(&path)?;
        let mut models = BTreeSet::new();
        let mut private_modules = BTreeSet::new();
        for (name, expected) in manifest.as_object().ok_or("expected probe manifest object")? {
            let mut case = Case {
                suite: suite.clone(),
                name: name.clone(),
                expected: expected.clone(),
            };
            let source = case.source(corpus, sdk);
            if !source.is_file() {
                return Err(format!("{}: model missing at {}", case.id(), source.display()));
            }
            if case.expected.get("source").is_none() {
                models.insert(source);
            }
            let directory = corpus.join(&suite);
            private_modules.insert(directory.join(format!("{name}.d")));
            if case.expected["rows_file"] == true {
                let path = directory.join(format!("{name}.rows.json"));
                if case.expected.get("rows").is_some() {
                    return Err(format!("{}: rows specified twice", case.id()));
                }
                case.expected["rows"] = read(&path)?;
            }
            cases.push(case);
        }
        let directory = corpus.join(&suite);
        if directory.is_dir() {
            for entry in fs::read_dir(&directory).map_err(|error| error.to_string())? {
                let path = entry.map_err(|error| error.to_string())?.path();
                if (path.extension().is_some_and(|ext| ext == "lua") && !models.contains(&path))
                    || (path.is_dir() && !private_modules.contains(&path))
                {
                    return Err(format!("{}: no manifest entry", path.display()));
                }
            }
        }
        suites.insert(suite);
    }
    for entry in entries()? {
        let entry = entry.map_err(|error| error.to_string())?;
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "lua") && path.is_file() {
            return Err(format!("{}: no manifest entry", path.display()));
        }
        let name = entry.file_name();
        if path.is_dir()
            && !matches!(name.to_str(), Some("shared" | "tables" | "rules"))
            && !suites.contains(name.to_string_lossy().as_ref())
        {
            return Err(format!("{}: suite has no manifest", entry.path().display()));
        }
    }
    cases.sort_by_cached_key(Case::id);
    Ok(cases)
}

fn attach_debts(cases: &mut [Case], mut debts: Value, mut structure: Value) -> Result<(), String> {
    let debts = debts.as_object_mut().ok_or("expected known_debt object")?;
    let structure = structure.as_object_mut().ok_or("expected structure_debt object")?;
    for case in cases {
        let id = case.id();
        if let Some(debt) = debts.remove(&id) {
            let intended = &case.expected;
            let observed = &debt["observed"];
            if compare_result(intended, observed).is_ok()
                || (intended["status"] == "ok" && observed["status"] == "ok"
                    && intended.get("rows").is_none() && intended["no_result"] != true)
            {
                return Err(format!("{id}: known_debt has no result discrepancy"));
            }
            case.expected["known_debt"] = debt;
        }
        if let Some(debt) = structure.remove(&id) {
            let differences = debt["metrics"].as_object().ok_or("missing structure debt metrics")?;
            if differences.is_empty() || differences.iter().any(|(key, discrepancy)| {
                discrepancy["expected"] == discrepancy["observed"]
                    || discrepancy["observed"].is_null()
                    || (key != "bytes" && discrepancy["observed"] != case.expected["metrics"][key])
            }) {
                return Err(format!("{id}: invalid or redundant structure_debt"));
            }
            case.expected["structure_debt"] = debt;
        }
    }
    if !debts.is_empty() || !structure.is_empty() {
        return Err(format!(
            "debt rules contain unknown case IDs: {:?}",
            debts.keys().chain(structure.keys()).collect::<Vec<_>>()
        ));
    }
    Ok(())
}

fn check_syntax(corpus: &Path, sdk: &Path, cases: &[Case]) -> Result<(), String> {
    fn lua_files(path: &Path, files: &mut BTreeSet<PathBuf>) -> std::io::Result<()> {
        for entry in fs::read_dir(path)? {
            let path = entry?.path();
            if path.is_dir() {
                lua_files(&path, files)?;
            } else if path.extension().is_some_and(|ext| ext == "lua") {
                files.insert(path);
            }
        }
        Ok(())
    }
    let mut files = BTreeSet::new();
    lua_files(corpus, &mut files).map_err(|error| error.to_string())?;
    for case in cases {
        let source = case.source(corpus, sdk);
        if case.expected["lua_syntax"] == true {
            // These deliberately malformed sources are checked against their
            // diagnostics by the probe itself.
            files.remove(&source);
        } else {
            files.insert(source);
        }
    }
    let files = files.into_iter().map(|file| file.to_string_lossy().into_owned()).collect::<Vec<_>>();
    typeql_lsp::lua_worker::check_files(&files)?;
    eprintln!("probe Lua syntax: {} files", files.len());
    Ok(())
}

pub fn run(args: &[String]) -> Result<(), String> {
    let root = args
        .first()
        .ok_or("usage: typeql-check --probes SDK [--gate] [--observe] [FILTER]")?;
    let sdk = Path::new(root)
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let mut observe_only = false;
    let mut gate = false;
    let mut filter = None;
    for arg in &args[1..] {
        match arg.as_str() {
            "--observe" if !observe_only => observe_only = true,
            "--gate" if !gate => gate = true,
            name if !name.starts_with('-') && filter.is_none() => filter = Some(name),
            _ => {
                return Err("usage: typeql-check --probes SDK [--gate] [--observe] [FILTER]".into())
            }
        }
    }
    let filter = filter.unwrap_or_default();
    let corpus = sdk.join("spec/probes");
    let growth = read(&corpus.join("rules/growth.json"))?;
    let family_cases = growth
        .as_object()
        .ok_or("expected growth rules object")?
        .values()
        .flat_map(|rule| rule["models"].as_array().into_iter().flatten())
        .filter_map(|pair| pair[1].as_str())
        .collect::<std::collections::BTreeSet<_>>();
    let start = Instant::now();
    let mut cases = suite_cases(&corpus, &sdk)?;
    attach_debts(
        &mut cases,
        read(&corpus.join("rules/known_debt.json"))?,
        read(&corpus.join("rules/structure_debt.json"))?,
    )?;
    if gate || filter.is_empty() {
        check_syntax(&corpus, &sdk, &cases)?;
    }
    cases.retain(|case| {
        let id = case.id();
        let required = (case.expected["oracle"] == "manual" && case.expected["check_only"] != true)
            || case.expected["gate"] == true
            || case.expected["lua_syntax"] == true
            || case.expected.get("structure_debt").is_some()
            || family_cases.contains(id.as_str());
        (!gate || required) && id.contains(filter)
    });
    if cases.is_empty() {
        return Err("no probes matched".into());
    }
    let scratch = sdk
        .join("target")
        .join(format!("typeql-probes-{}", std::process::id()));
    fs::create_dir_all(&scratch).map_err(|error| error.to_string())?;
    let _scratch = Scratch(scratch.clone());
    let shared = fs::read_dir(corpus.join("shared"))
        .and_then(|entries| {
            entries.map(|entry| {
                let entry = entry?;
                Ok((entry.file_name(), fs::read(entry.path())?))
            }).collect::<std::io::Result<Vec<_>>>()
        })
        .map_err(|error| error.to_string())?;
    std::env::set_var("TYPEQL_STORE_FILE", ":memory:");
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::new());
    let workers = std::thread::available_parallelism()
        .map_or(1, |cpus| cpus.get().saturating_mul(4))
        .min(cases.len())
        .min(16);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            std::thread::Builder::new()
                .stack_size(32 << 20)
                .spawn_scoped(scope, || loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(case) = cases.get(index) else { break };
                    let mut timing = Timing::default();
                    let actual = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        observe(case, &corpus, &sdk, &scratch, &shared, &mut timing)
                    })) {
                        Ok(Ok(actual)) => actual,
                        Ok(Err(error)) => {
                            json!({"status":"runner_error","error":error.to_string()})
                        }
                        Err(panic) => {
                            json!({"status":"runner_error","error":panic.downcast_ref::<String>()
                        .map(String::as_str).or_else(|| panic.downcast_ref::<&str>().copied())
                        .unwrap_or("probe panicked")})
                        }
                    };
                    if observe_only {
                        println!("{}", json!({"case":case.id(),"actual":actual}));
                    }
                    results.lock().unwrap().push((index, actual, timing));
                })
                .expect("start probe worker");
        }
    });
    let mut results = results.into_inner().unwrap();
    results.sort_by_key(|(index, _, _)| *index);
    let mut failures = 0;
    let mut debts = 0;
    let mut structure_debts = 0;
    let mut measurements = BTreeMap::new();
    let mut totals = Timing::default();
    for (index, actual, timing) in &results {
        totals.setup += timing.setup;
        totals.rebuild += timing.rebuild;
        totals.plan += timing.plan;
        totals.inspect_sql += timing.inspect_sql;
        totals.sqlite += timing.sqlite;
        let case = &cases[*index];
        let id = case.id();
        if !observe_only {
            if let Some(debt) = case.expected.get("known_debt") {
                debts += 1;
                if let Err(error) = compare_result(&debt["observed"], actual) {
                    let intended = &case.expected;
                    if compare_result(intended, actual).is_ok()
                        || (intended["status"] == "ok"
                            && intended.get("rows").is_none()
                            && actual["status"] == "ok")
                    {
                        eprintln!("{id}: known debt now passes ({}); remove the debt and verify its SQL snapshot", debt["reason"]);
                    } else {
                        eprintln!("{id}: known debt changed ({}): {error}", debt["reason"]);
                    }
                    failures += 1;
                }
            } else if let Err(error) = compare_result(&case.expected, actual) {
                failures += 1;
                eprintln!("{id}: {error}");
            }
            if actual["forbidden_sql"]
                .as_array()
                .is_some_and(|parts| !parts.is_empty())
            {
                failures += 1;
                eprintln!("{id}: forbidden SQL {}", actual["forbidden_sql"]);
            }
            if let Err(error) = compare_metrics(&case.expected["metrics"], &actual["metrics"]) {
                failures += 1;
                eprintln!("{id}: {error}");
            }
            if let Some(debt) = case.expected.get("structure_debt") {
                structure_debts += 1;
                for (key, values) in debt["metrics"].as_object().unwrap() {
                    if actual["metrics"][key] != values["observed"] {
                        failures += 1;
                        eprintln!("{id}: structure debt {key} changed from {} to {} (target {}, {})",
                            values["observed"], actual["metrics"][key], values["expected"], debt["reason"]);
                    }
                }
            }
        }
        measurements.insert(id, &actual["metrics"]);
    }
    if !observe_only && filter.is_empty() {
        failures += check_growth(&growth, &measurements)?;
    }
    eprintln!("checked {debts} result debts and {structure_debts} structure debts, {failures} failures");
    eprintln!(
        "probe elapsed sums: setup {:.2}s, rebuild {:.2}s (Lua start {:.2}s), plan {:.2}s, SQL inspection {:.2}s, SQLite {:.2}s",
        totals.setup.as_secs_f64(), totals.rebuild.as_secs_f64(),
        typeql_lsp::worker::probe_lua_start_time().as_secs_f64(),
        totals.plan.as_secs_f64(), totals.inspect_sql.as_secs_f64(), totals.sqlite.as_secs_f64(),
    );
    eprintln!(
        "{} probes in {:.2}s ({workers} workers)",
        results.len(),
        start.elapsed().as_secs_f64()
    );
    if failures == 0 {
        Ok(())
    } else {
        Err("regression probe corpus failed".into())
    }
}

fn compare_result(expected: &Value, actual: &Value) -> Result<(), String> {
    let want = expected["status"]
        .as_str()
        .ok_or("missing expected status")?;
    if actual["status"] != want {
        let detail = actual.get("diagnostics").or_else(|| actual.get("error"));
        return Err(format!(
            "expected {want}, got {} {}",
            actual["status"],
            detail.unwrap_or(&Value::Null)
        ));
    }
    match want {
        "plan_only" => {}
        "ok" if expected["no_result"] == true && actual["no_result"] == true => {}
        "ok" => {
            if expected["columns"] != actual["columns"] {
                return Err(format!("expected columns {}, got {}", expected["columns"], actual["columns"]));
            }
            let expected = expected["rows"]
                .as_array()
                .ok_or("missing expected row bag")?;
            let actual = actual["rows"]
                .as_array()
                .ok_or("missing observed row bag")?;
            let want = sql::probe_row_bag(expected);
            let got = sql::probe_row_bag(actual);
            if got != want {
                let difference =
                    |left: &std::collections::BTreeMap<String, usize>,
                     right: &std::collections::BTreeMap<String, usize>| {
                        left.iter()
                            .filter(|(row, count)| right.get(*row) != Some(*count))
                            .take(3)
                            .map(|(row, n)| format!("{n} × {row}"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    };
                return Err(format!(
                    "rows differ: expected [{}], got [{}]",
                    difference(&want, &got),
                    difference(&got, &want)
                ));
            }
        }
        "diagnostic"
            if expected["diagnostics"].is_array()
                && expected["diagnostics"] == actual["diagnostics"] => {}
        "execution_error"
            if expected["error"].is_string() && expected["error"] == actual["error"] => {}
        "diagnostic" => {
            return Err(format!(
                "expected diagnostics {}, got {}",
                expected["diagnostics"], actual["diagnostics"]
            ))
        }
        "execution_error" => {
            return Err(format!(
                "expected execution error {}, got {}",
                expected["error"], actual["error"]
            ))
        }
        _ => return Err(format!("invalid expected status {want}")),
    }
    Ok(())
}

fn compare_metrics(expected: &Value, actual: &Value) -> Result<(), String> {
    if actual.is_null() {
        return if expected.is_null() {
            Ok(())
        } else {
            Err("compiled SQL and its metrics are missing".into())
        };
    }
    let mut differences = Vec::new();
    for key in ["joins", "reads", "grouping_sets", "ctes"] {
        if actual[key] != expected[key] {
            differences.push(format!(
                "{key} expected {}, got {}",
                expected[key], actual[key]
            ));
        }
    }
    let bytes = actual["bytes"].as_u64().ok_or("missing byte count")?;
    let limit = expected["max_bytes"]
        .as_u64()
        .ok_or("missing byte ceiling")?;
    if bytes > limit {
        differences.push(format!("{bytes} SQL bytes exceeds ceiling {limit}"));
    }
    if differences.is_empty() {
        Ok(())
    } else {
        Err(differences.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Scratch {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "typeql-probe-manifest-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(root.join("suite")).unwrap();
        Scratch(root)
    }

    #[test]
    fn directory_without_manifest_fails() {
        let temp = fixture();
        assert!(suite_cases(&temp.0, &temp.0).err().unwrap().contains("suite has no manifest"));
    }

    #[test]
    fn unrecorded_model_fails() {
        let temp = fixture();
        fs::write(temp.0.join("suite.json"), "{}").unwrap();
        fs::write(temp.0.join("suite/model.lua"), "return nil").unwrap();
        assert!(suite_cases(&temp.0, &temp.0).err().unwrap().contains("no manifest entry"));
    }

    #[test]
    fn deleting_one_existing_entry_fails() {
        let temp = fixture();
        fs::write(temp.0.join("suite/model.lua"), "return nil").unwrap();
        fs::write(temp.0.join("suite/other.lua"), "return nil").unwrap();
        let manifest = temp.0.join("suite.json");
        fs::write(&manifest, r#"{"model":{},"other":{}}"#).unwrap();
        assert_eq!(suite_cases(&temp.0, &temp.0).unwrap().len(), 2);
        fs::write(&manifest, r#"{"other":{}}"#).unwrap();
        let error = suite_cases(&temp.0, &temp.0).err().unwrap();
        assert!(error.contains("model.lua") && error.contains("no manifest entry"), "{error}");
    }

    #[test]
    fn manifest_entry_without_model_fails() {
        let temp = fixture();
        fs::write(temp.0.join("suite.json"), r#"{"model":{}}"#).unwrap();
        assert!(suite_cases(&temp.0, &temp.0).err().unwrap().contains("model missing"));
    }

    #[test]
    fn a_debt_with_no_discrepancy_fails() {
        let expected = json!({"status":"ok","columns":["value"],"rows":[[1]]});
        let case = Case { suite:"suite".into(), name:"model".into(), expected:expected.clone() };
        let debt = json!({"suite/model":{"reason":"debt","observed":expected}});
        let error = attach_debts(&mut [case], debt, json!({})).unwrap_err();
        assert!(error.contains("known_debt has no result discrepancy"), "{error}");
    }

    #[test]
    fn row_comparison_checks_kinds_spelling_and_ordered_columns() {
        let expected = json!({"status":"ok","columns":["a","b"],"rows":[[1,"1.0"],[1,"1.0"]]});
        for observed in [
            json!({"status":"ok","columns":["a","b"],"rows":[[1.0,"1.0"],[1,"1.0"]]}),
            json!({"status":"ok","columns":["a","b"],"rows":[[true,"1.0"],[1,"1.0"]]}),
            json!({"status":"ok","columns":["a","b"],"rows":[[1,"1"],[1,"1.0"]]}),
            json!({"status":"ok","columns":["b","a"],"rows":[[1,"1.0"],[1,"1.0"]]}),
            json!({"status":"ok","columns":["a","b"],"rows":[[1,"1.0"]]}),
        ] {
            assert!(compare_result(&expected, &observed).is_err(), "{observed}");
        }
        assert!(compare_result(&expected, &expected).is_ok());
    }

    #[test]
    fn query_inspection_rejects_repeated_conjuncts_and_and_true() {
        let query = sql::ProbeQuery::parse("SELECT x FROM fixture WHERE (x = 1) AND TRUE AND (x = 1)");
        assert_eq!(query.conjunction_violations(), ["AND TRUE", "duplicate conjunct x = 1"]);
        let query = sql::ProbeQuery::parse("SELECT x FROM fixture WHERE x = 1 AND x = 2");
        assert!(query.conjunction_violations().is_empty());
    }
}

fn check_growth(
    rules: &Value,
    observations: &std::collections::BTreeMap<String, &Value>,
) -> Result<usize, String> {
    let mut failures = 0;
    for (name, rule) in rules.as_object().ok_or("expected growth rules object")? {
        let metric = rule["metric"].as_str().ok_or("missing growth metric")?;
        let samples = rule["models"]
            .as_array()
            .ok_or("missing growth samples")?
            .iter()
            .map(|sample| {
                let n = sample[0].as_i64().ok_or("expected family size")?;
                let id = sample[1].as_str().ok_or("expected family case ID")?;
                let size = observations
                    .get(id)
                    .and_then(|metrics| metrics[metric].as_i64())
                    .ok_or_else(|| format!("{name}: missing {metric} for {id}"))?;
                Ok((n, size))
            })
            .collect::<Result<Vec<_>, String>>()?;
        if samples.len() < 3 || samples.windows(2).any(|w| w[0].0 >= w[1].0) {
            return Err(format!(
                "{name}: need at least three increasing family sizes"
            ));
        }
        for triple in samples.windows(3) {
            let [(a, x), (b, y), (c, z)] = triple else {
                unreachable!()
            };
            if (z - y) * (b - a) != (y - x) * (c - b) {
                failures += 1;
                eprintln!("{name}: non-linear {metric}: {triple:?}");
            }
        }
    }
    Ok(failures)
}
