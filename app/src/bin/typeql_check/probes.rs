//! Saved-model regression corpus. Each fixture gets independent project files,
//! a fresh model, and a fresh SQLite database.
use crate::sql;
use serde::de::{self, MapAccess, Visitor};
use serde_json::{json, value::RawValue, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt, fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};
use typeql_core::interrupt::{WorkCounters, WorkKind};
use typeql_lsp::{
    cli::{probe_project, ProjectProbe},
    workspace::Workspace,
};

const WORK_METRICS: [(&str, WorkKind); 26] = [
    ("factory_source_transfers", WorkKind::FactorySourceTransfers),
    ("module_schedule", WorkKind::ModuleSchedule),
    ("module_scans", WorkKind::ModuleScans),
    ("module_lookups", WorkKind::ModuleLookups),
    ("module_decodes", WorkKind::ModuleDecodes),
    ("cell_wave_visits", WorkKind::CellWaveVisits),
    ("name_cycle_visits", WorkKind::NameCycleVisits),
    ("sql_nodes", WorkKind::SqlNodes),
    ("sql_intern_requests", WorkKind::SqlInternRequests),
    ("sql_demand_nodes", WorkKind::SqlDemandNodes),
    ("sql_region_steps", WorkKind::SqlRegionSteps),
    ("sql_readiness_steps", WorkKind::SqlReadinessSteps),
    ("sql_plan_steps", WorkKind::SqlPlanSteps),
    ("sql_printed_nodes", WorkKind::SqlPrintedNodes),
    ("sql_translations", WorkKind::SqlTranslations),
    ("sql_type_restrictions", WorkKind::SqlTypeRestrictions),
    ("recovery_pairs", WorkKind::RecoveryPairs),
    ("population_keys", WorkKind::PopulationKeys),
    ("conjuncts", WorkKind::Conjuncts),
    ("matching_tests", WorkKind::MatchingTests),
    ("engine_steps", WorkKind::EngineSteps),
    ("type_identities", WorkKind::TypeIdentities),
    ("sql_type_identities", WorkKind::SqlTypeIdentities),
    ("invertibility_proofs", WorkKind::InvertibilityProofs),
    ("recovery_terms", WorkKind::RecoveryTerms),
    ("source_recipes", WorkKind::SourceRecipes),
];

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

struct SharedModules {
    by_case: BTreeMap<String, Vec<String>>,
    files: BTreeMap<String, Vec<u8>>,
}

impl SharedModules {
    fn read(corpus: &Path, cases: &[Case]) -> Result<Self, String> {
        let manifest = corpus.join("rules/shared.json");
        let by_case: BTreeMap<String, Vec<String>> =
            serde_json::from_value(read(&manifest)?).map_err(|error| error.to_string())?;
        let ids = cases.iter().map(Case::id).collect::<BTreeSet<_>>();
        let mut files = BTreeMap::new();
        for (case, names) in &by_case {
            if !ids.contains(case) {
                return Err(format!("shared module list for unknown probe {case}"));
            }
            let mut seen = BTreeSet::new();
            for name in names {
                let path = Path::new(name);
                if path.file_name().and_then(|part| part.to_str()) != Some(name.as_str())
                    || path.extension().is_none_or(|part| part != "lua")
                    || !seen.insert(name)
                {
                    return Err(format!("{case}: invalid or duplicate shared Lua file {name}"));
                }
                if !files.contains_key(name) {
                    let path = corpus.join("shared").join(path);
                    let bytes = fs::read(&path)
                        .map_err(|error| format!("{}: {error}", path.display()))?;
                    files.insert(name.clone(), bytes);
                }
            }
        }
        Ok(Self { by_case, files })
    }

    fn install(&self, id: &str, project: &Path) -> std::io::Result<()> {
        for name in self.by_case.get(id).into_iter().flatten() {
            fs::write(project.join(name), &self.files[name])?;
        }
        Ok(())
    }
}

/// Text that a person would not write. The counters are observed in every
/// probe and are a requirement only for the probes with a hand-written
/// reference: elsewhere the text shape is not a defect by itself.
const READABILITY_METRICS: [(&str, &str); 5] = [
    ("projection_ctes", "CTEs only project one other CTE"),
    ("passthrough_columns", "columns copied through a projection-only CTE"),
    ("identity_cases", "CASE expressions re-encode a value as itself"),
    ("literal_cases", "CASE expressions are decided by literals"),
    ("foldable_constants", "operations are decided by literals"),
];

/// Generated words over hand-written words: a size aim. Only a multiple
/// beyond this bound signals a lost simplification.
const REFERENCE_WORDS_RATIO: f64 = 3.0;

const STRUCTURE_METRICS: [&str; 8] = [
    "joins", "reads", "grouping_sets", "read_count", "aggregations", "windows", "pair_equalities",
    "pair_conditions",
];

impl Case {
    fn checks_data(&self) -> bool {
        self.expected.get("data_tests").is_some() || self.expected.get("no_evidence").is_some()
    }

    fn id(&self) -> String {
        format!("{}/{}", self.suite, self.name)
    }

    /// Hand-written SQL for the same result, the reference for its size.
    fn reference(&self, corpus: &Path) -> PathBuf {
        corpus.join(&self.suite).join(format!("{}.reference.sql", self.name))
    }

    fn source(&self, corpus: &Path, sdk: &Path) -> PathBuf {
        match self.expected["source"].as_str() {
            Some(path) => sdk.join(path),
            None => corpus.join(&self.suite).join(format!("{}.lua", self.name)),
        }
    }
}

fn read(path: &Path) -> Result<Value, String> {
    read_json(path, false)
}

fn read_json(path: &Path, rows_file: bool) -> Result<Value, String> {
    let bytes = fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let read = || decode_json(serde_json::from_slice::<&RawValue>(&bytes)?, rows_file, 0);
    read().map_err(|error: serde_json::Error| format!("{}: {error}", path.display()))
}

/// serde_json's normal number representation rounds JSON decimals to f64.
/// Preserve out-of-range or more precise decimal literals in expected rows
/// without changing the representation shared by the engine's transport.
const EXACT_NUMBER: &str = "$probe_decimal";

fn decode_json(raw: &RawValue, exact: bool, depth: usize) -> serde_json::Result<Value> {
    struct Object {
        exact: bool,
        depth: usize,
    }

    impl<'de> Visitor<'de> for Object {
        type Value = Value;

        fn expecting(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
            out.write_str("a JSON object with unique keys")
        }

        fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Value, M::Error> {
            let mut values = serde_json::Map::new();
            while let Some(key) = map.next_key::<String>()? {
                if key == EXACT_NUMBER {
                    return Err(de::Error::custom(format!("reserved JSON key {key:?}")));
                }
                if values.contains_key(&key) {
                    return Err(de::Error::custom(format!("duplicate JSON key {key:?}")));
                }
                let raw: &RawValue = map.next_value()?;
                let exact = self.exact || key == "rows";
                let value = decode_json(raw, exact, self.depth + 1).map_err(de::Error::custom)?;
                values.insert(key, value);
            }
            Ok(Value::Object(values))
        }
    }

    let invalid = |message| <serde_json::Error as de::Error>::custom(message);
    if depth > 128 {
        return Err(invalid("JSON nesting exceeds 128 levels"));
    }
    let text = raw.get();
    match text.as_bytes().first() {
        Some(b'{') => {
            use serde::de::Deserializer;
            serde_json::Deserializer::from_str(text).deserialize_map(Object { exact, depth })
        }
        Some(b'[') => serde_json::from_str::<Vec<&RawValue>>(text)?
            .into_iter()
            .map(|value| decode_json(value, exact, depth + 1))
            .collect::<serde_json::Result<Vec<_>>>()
            .map(Value::Array),
        Some(b'-' | b'0'..=b'9') if exact => {
            let exact = sql::decimal_parts(text).ok_or_else(|| invalid("invalid decimal cell"))?;
            let parsed = serde_json::from_str::<Value>(text);
            if parsed
                .as_ref()
                .ok()
                .and_then(Value::as_number)
                .and_then(|number| sql::decimal_parts(&number.to_string()))
                .as_ref()
                == Some(&exact)
            {
                parsed
            } else {
                Ok(json!({EXACT_NUMBER: text}))
            }
        }
        _ => serde_json::from_str(text),
    }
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
    // The shared memo charges its initializer to the winning worker. This
    // belongs with observed costs, never deterministic growth assertions.
    parser_runs: Option<u64>,
    setup: Duration,
    rebuild: Duration,
    plan: Duration,
    inspect_sql: Duration,
    sqlite: Duration,
    data_tests: Duration,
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
    shared: &SharedModules,
    timing: &mut Timing,
    count_growth_nodes: bool,
    count_growth_work: bool,
    forced_choice: Option<usize>,
    every_choice: bool,
) -> Result<Value, Box<dyn std::error::Error>> {
    let setup = Instant::now();
    let project = scratch.join(case.id().replace('/', "-"));
    fs::create_dir(&project)?;
    let _project = Scratch(project.clone());
    let source = corpus.join(&case.suite);
    let script = case.source(corpus, sdk);
    let modules = source.join(format!("{}.d", case.name));
    if modules.is_dir() {
        install_modules(&modules, &project)?;
    }
    shared.install(&case.id(), &project)?;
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
            return Ok(json!({"status":"diagnostic","diagnostics":[{
                "path":"project.lua","line":line,"code":"lua_syntax","message":message
            }]}));
        }
    }
    fs::write(
        project.join("typeql.json"),
        serde_json::to_vec(&json!({
            "library": sdk,
        }))?,
    )?;
    let workspace = Workspace::load(&project)?;
    timing.setup = setup.elapsed();
    let work = match forced_choice {
        Some(k) => WorkCounters::forcing_choice(k),
        None if every_choice => WorkCounters::listing_choices(),
        None => WorkCounters::default(),
    };
    let _scope = work.enter();
    let ProjectProbe {
        model,
        diagnostics,
        compiled,
        parse_work,
    } = probe_project(
        workspace,
        &entry,
        modules.is_dir(),
        &mut timing.rebuild,
        &mut timing.plan,
    )?;
    timing.parser_runs = Some(parse_work.parser_runs());
    let measured = count_growth_work.then(|| {
        WORK_METRICS
            .into_iter()
            .map(|(name, kind)| (name.to_owned(), json!(work.count(kind))))
            .chain([("token_requests".to_owned(), json!(parse_work.token_requests()))])
            .collect::<serde_json::Map<String, Value>>()
    });
    // These checks use the same published model. Keep their work out of
    // growth measurements and run them once, independent of forced plans.
    let finish = |mut observed: Value| {
        drop(_scope);
        if case.checks_data() && !every_choice {
            let start = Instant::now();
            observed["data_tests_checked"] = json!(true);
            if let Err(error) = check_data_tests(case, corpus, model) {
                observed["data_tests_error"] = json!(error);
            }
            timing.data_tests = start.elapsed();
        }
        observed
    };
    let Some(compiled) = compiled else {
        let mut diagnostics = diagnostics
            .as_array()
            .ok_or("invalid diagnostics")?
            .iter()
            .map(|error| {
                let mut diagnostic = json!({
                    "path": stable(error["path"].as_str().unwrap_or_default(), &project, sdk),
                    "line": error["line"],
                    "message": stable(error["message"].as_str().unwrap_or_default(), &project, sdk),
                });
                if let Some(code) = error.get("code") {
                    diagnostic["code"] = code.clone();
                }
                diagnostic
            })
            .collect::<Vec<_>>();
        let mut observed = if diagnostics.is_empty() {
            json!({"status":"ok", "no_result":true})
        } else {
            diagnostics.sort_by_key(Value::to_string);
            json!({"status":"diagnostic", "diagnostics":diagnostics})
        };
        if let Some(measured) = measured {
            observed["metrics"] = Value::Object(measured);
        }
        return Ok(finish(observed));
    };
    let inspect_sql = Instant::now();
    if let Some(directory) = std::env::var_os("TYPEQL_PROBE_SQL_DIR").filter(|_| !every_choice) {
        // Keep the ordinary Snowflake SQL even when forcing alternatives.
        let path = Path::new(&directory).join(format!("{}.sql", case.id().replace('/', "-")));
        fs::write(path, &compiled.sql)?;
    }
    let query = sql::ProbeQuery::parse(&compiled.sql);
    let mut observed = json!({
        "columns": compiled.result_columns,
        "metrics": query.metrics(count_growth_nodes),
    });
    if let Some(measured) = measured {
        observed["metrics"]
            .as_object_mut()
            .unwrap()
            .extend(measured);
    }
    observed["metrics"]["words"] = json!(compiled.sql.split_whitespace().count());
    if let Some(reference) = case.expected["reference_words"].as_u64() {
        // Reported size aim: generated over hand-written words.
        observed["metrics"]["reference_words"] = json!(reference);
        observed["metrics"]["reference_ratio"] =
            json!(compiled.sql.split_whitespace().count() as f64 / reference as f64);
    }
    observed["metrics"]["unread_cte_columns"] = json!(work.count(WorkKind::UnreadCteColumns));
    observed["metrics"]["reader_condition_misses"] = json!(work.count(WorkKind::ReaderConditionMisses));
    observed["metrics"]["restricted_stage_inputs"] = json!(work.count(WorkKind::RestrictedStageInputs));
    observed["metrics"]["materialization_misses"] = json!(work.count(WorkKind::MaterializationMisses));
    if !compiled.materializations.is_empty() {
        // The choice of tables of each set with alternatives (semantics §5.4.2).
        observed["materializations"] = serde_json::to_value(&compiled.materializations)?;
    }
    timing.inspect_sql = inspect_sql.elapsed();
    if case.expected["status"] == "plan_only" {
        observed["status"] = json!("plan_only");
        return Ok(finish(observed));
    }
    let sqlite = Instant::now();
    let tables = match case.expected["tables"].as_str() {
        Some(name) => read(&corpus.join("tables").join(format!("{name}.json")))?,
        None => json!([]),
    };
    let named = [&case.expected, &case.expected["known_debt"]["observed"]]
        .iter()
        .any(|outcome| {
            outcome["rows"]
                .as_array()
                .and_then(|rows| rows.first())
                .is_some_and(Value::is_object)
        });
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
            if !columns.iter().map(String::as_str).eq(compiled
                .result_columns
                .iter()
                .map(|column| column.name.as_str()))
            {
                return Err(format!(
                    "SQLite column order {columns:?} differs from plan: {}",
                    observed["columns"]
                )
                .into());
            }
            for row in &mut rows {
                for (index, column) in compiled.result_columns.iter().enumerate() {
                    if column.kind != typeql_core::sql::ResultColumnType::Bool {
                        continue;
                    }
                    let cell = if named {
                        row.get_mut(&column.name)
                    } else {
                        row.get_mut(index)
                    }
                    .ok_or("missing Boolean column")?;
                    if !decode_bool(cell) {
                        return Err(
                            format!("invalid adapter Bool for {}: {cell}", column.name).into()
                        );
                    }
                }
            }
            sort_rows(&mut rows);
            json!({"status":"ok", "rows":rows})
        }
        Err(error) => {
            let message = match error {
                // SQL text and offsets are already covered by the structural snapshot.
                rusqlite::Error::SqlInputError { msg, .. } => msg,
                error => sqlite_error(error),
            };
            json!({"status":"execution_error", "error":message})
        }
    };
    observed
        .as_object_mut()
        .unwrap()
        .extend(outcome.as_object().unwrap().clone());
    Ok(finish(observed))
}

fn sqlite_error(error: rusqlite::Error) -> String {
    match error {
        rusqlite::Error::SqliteFailure(code, _)
            if code.code == rusqlite::ErrorCode::OperationInterrupted =>
        {
            format!("SQLite probe timed out after {} seconds", sql::PROBE_SQL_TIMEOUT.as_secs())
        }
        _ => error.to_string(),
    }
}

/// Apply the same SQL subset check and row comparison as ordinary probes.
/// Count duplicate violators and compare diagnostics separately from queries.
fn check_data_tests(
    case: &Case,
    corpus: &Path,
    model: typeql_lsp::cli::ProbeModel,
) -> Result<(), String> {
    let tests = model.data_tests()?;
    let mut ids = BTreeSet::new();
    let mut queries = BTreeMap::new();
    let mut unproven = BTreeSet::new();
    for test in tests.as_array().ok_or("data tests are not a list")? {
        let id = test["id"].as_str().ok_or("data test without an address")?;
        if !ids.insert(id) {
            return Err(format!("duplicate data test address {id}"));
        }
        let fingerprint = test["fingerprint"].as_str().ok_or("missing fingerprint")?;
        if fingerprint.len() != 64
            || !fingerprint
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(format!("{id}: invalid data test fingerprint"));
        }
        if test["outcome"] == "no_evidence" {
            unproven.insert(id);
        }
        if test["outcome"] == "query" {
            let Some(sql) = test["sql"].as_str() else {
                return Err(format!("{id}: no query: {}", test["error"]));
            };
            queries.insert(id, (sql, &test["result_columns"]));
        }
    }
    if let Some(expected) = case.expected.get("no_evidence") {
        let expected = expected
            .as_array()
            .ok_or("no_evidence must list addresses")?
            .iter()
            .map(|id| id.as_str().ok_or("no_evidence must list addresses"))
            .collect::<Result<BTreeSet<_>, _>>()?;
        if expected != unproven {
            return Err(format!(
                "tests without evidence differ: expected {expected:?}, got {unproven:?}"
            ));
        }
    }
    let Some(expected) = case.expected.get("data_tests") else {
        return Ok(());
    };
    let expected = expected
        .as_object()
        .ok_or("data_tests must map addresses to rows")?;
    let wanted = expected.keys().map(String::as_str).collect::<BTreeSet<_>>();
    let listed = queries.keys().copied().collect::<BTreeSet<_>>();
    if wanted != listed {
        return Err(format!(
            "query tests differ: missing {:?}, unexpected {:?}",
            wanted.difference(&listed).collect::<Vec<_>>(),
            listed.difference(&wanted).collect::<Vec<_>>()
        ));
    }
    let tables = match case.expected["tables"].as_str() {
        Some(name) => read(&corpus.join("tables").join(format!("{name}.json")))?,
        None => json!([]),
    };
    for (id, (sql, columns)) in queries {
        let query = std::panic::catch_unwind(|| sql::ProbeQuery::parse(sql))
            .map_err(|_| format!("{id}: the query is outside the verified SQL subset"))?;
        let (_, mut rows) = sql::probe_rows(query, sql, &json!([]), &tables, &json!({}), false)
            .map_err(|error| format!("{id}: {}", sqlite_error(error)))?;
        let kinds = columns.as_array().ok_or("missing result columns")?;
        for row in &mut rows {
            for (index, column) in kinds.iter().enumerate() {
                if column["type"] == "Bool" {
                    let cell = row.get_mut(index).ok_or("missing Boolean column")?;
                    if !decode_bool(cell) {
                        return Err(format!("{id}: invalid adapter Bool {cell}"));
                    }
                }
            }
        }
        let got = row_bag(&json!({"columns": columns, "rows": rows}))?;
        let want = row_bag(&json!({"columns": columns, "rows": expected[id]}))?;
        if got != want {
            return Err(format!(
                "{id}: violators differ: expected {}, got {}",
                expected[id],
                json!(rows)
            ));
        }
    }
    Ok(())
}

fn sort_rows(rows: &mut [Value]) {
    rows.sort_by_cached_key(Value::to_string);
}

fn decode_bool(cell: &mut Value) -> bool {
    if cell.is_boolean() || cell.is_null() {
        return true;
    }
    // SQLite's BOOLEAN affinity can leave a nonzero REAL, e.g. 12.5
    // in the TO_BOOLEAN probes. Read it the same way SQLite reads a
    // Boolean in CASE, but only when the SQL plan declares this column Bool.
    if let Some((_, digits, _)) = cell
        .as_number()
        .and_then(|number| sql::decimal_parts(&number.to_string()))
    {
        *cell = json!(digits != "0");
        return true;
    }
    false
}

fn suite_cases(corpus: &Path, sdk: &Path) -> Result<Vec<Case>, String> {
    let mut suites = BTreeSet::new();
    let mut cases = Vec::new();
    let entries = || fs::read_dir(corpus).map_err(|error| error.to_string());
    for entry in entries()? {
        let path = entry.map_err(|error| error.to_string())?.path();
        if path.to_string_lossy().ends_with(".rows.json") {
            return Err(format!(
                "{}: rows sidecar must be inside its suite",
                path.display()
            ));
        }
        if path.extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        let suite = path.file_stem().unwrap().to_string_lossy().into_owned();
        let manifest = read(&path)?;
        let mut models = BTreeSet::new();
        let mut private_modules = BTreeSet::new();
        let mut row_files = BTreeSet::new();
        let mut reference_files = BTreeSet::new();
        let directory = corpus.join(&suite);
        for (name, expected) in manifest
            .as_object()
            .ok_or("expected probe manifest object")?
        {
            let mut case = Case {
                suite: suite.clone(),
                name: name.clone(),
                expected: expected.clone(),
            };
            let source = case.source(corpus, sdk);
            if !source.is_file() {
                return Err(format!(
                    "{}: model missing at {}",
                    case.id(),
                    source.display()
                ));
            }
            if case.expected.get("source").is_none() {
                models.insert(source);
            }
            private_modules.insert(directory.join(format!("{name}.d")));
            if case.expected["reference_sql"] == true {
                let path = case.reference(corpus);
                let text = fs::read_to_string(&path)
                    .map_err(|error| format!("{}: {error}", path.display()))?;
                case.expected["reference_words"] = json!(text.split_whitespace().count());
                reference_files.insert(path);
            }
            if case.expected["rows_file"] == true {
                let path = directory.join(format!("{name}.rows.json"));
                if case.expected.get("rows").is_some() {
                    return Err(format!("{}: rows specified twice", case.id()));
                }
                case.expected["rows"] = read_json(&path, true)?;
                row_files.insert(path);
            }
            cases.push(case);
        }
        if directory.is_dir() {
            for entry in fs::read_dir(&directory).map_err(|error| error.to_string())? {
                let path = entry.map_err(|error| error.to_string())?.path();
                if (path.extension().is_some_and(|ext| ext == "lua") && !models.contains(&path))
                    || (path.is_dir() && !private_modules.contains(&path))
                {
                    return Err(format!("{}: no manifest entry", path.display()));
                }
                if path.to_string_lossy().ends_with(".reference.sql") && !reference_files.contains(&path) {
                    return Err(format!(
                        "{}: no manifest entry with reference_sql: true",
                        path.display()
                    ));
                }
                if path.to_string_lossy().ends_with(".rows.json") && !row_files.contains(&path) {
                    return Err(format!(
                        "{}: no manifest entry with rows_file: true",
                        path.display()
                    ));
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
    let structure = structure
        .as_object_mut()
        .ok_or("expected structure_debt object")?;
    for case in cases {
        let id = case.id();
        if let Some(debt) = debts.remove(&id) {
            let intended = &case.expected;
            let observed = &debt["observed"];
            if compare_result(intended, observed).is_ok()
                || (intended["status"] == "ok"
                    && observed["status"] == "ok"
                    && intended.get("rows").is_none()
                    && intended["no_result"] != true)
            {
                return Err(format!("{id}: known_debt has no result discrepancy"));
            }
            case.expected["known_debt"] = debt;
        }
        if let Some(debt) = structure.remove(&id) {
            let differences = debt["metrics"]
                .as_object()
                .ok_or("missing structure debt metrics")?;
            if differences.is_empty()
                || differences.iter().any(|(key, discrepancy)| {
                    !STRUCTURE_METRICS.contains(&key.as_str())
                        || discrepancy["expected"].is_null()
                        || discrepancy["observed"].is_null()
                        || discrepancy["expected"] != case.expected["metrics"][key]
                        || discrepancy["expected"] == discrepancy["observed"]
                })
            {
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
    let files = files
        .into_iter()
        .map(|file| file.to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    typeql_lsp::lua_worker::check_files(&files)?;
    eprintln!("probe Lua syntax: {} files", files.len());
    Ok(())
}

const USAGE: &str = "usage: typeql-check --probes SDK [--gate] [--observe] [--all-choices] [FILTER]";

/// The check of row independence forces at most this many choices of
/// tables per probe.
const MOST_FORCED_CHOICES: usize = 8;

fn forced_choices(counts: impl Iterator<Item = u64>) -> impl ExactSizeIterator<Item = usize> {
    let total = counts.filter(|&n| n > 0)
        .fold(1u128, |product, n| product.saturating_mul(u128::from(n)));
    let last = (total - 1).min(usize::MAX as u128);
    let runs = if total > 1 { total.min(MOST_FORCED_CHOICES as u128) as usize } else { 0 };
    // Include both ends. One covering set can occupy the entire prefix
    // with variants of its stored formulas, as in g_diamond_20.
    (0..runs).map(move |i| (i as u128 * last / (runs - 1) as u128) as usize)
}

pub fn run(args: &[String]) -> Result<(), String> {
    let root = args.first().ok_or(USAGE)?;
    let sdk = Path::new(root)
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let mut observe_only = false;
    let mut gate = false;
    let mut all_choices = false;
    let mut filter = None;
    for arg in &args[1..] {
        match arg.as_str() {
            "--observe" if !observe_only => observe_only = true,
            "--gate" if !gate => gate = true,
            "--all-choices" if !all_choices => all_choices = true,
            name if !name.starts_with('-') && filter.is_none() => filter = Some(name),
            _ => return Err(USAGE.into()),
        }
    }
    let filter = filter.unwrap_or_default();
    let memory_limit = memory_limit(std::env::var("TYPEQL_PROBE_MEMORY_LIMIT_MB").ok().as_deref())?;
    // Every probe re-reads the same SDK and shared sources; analyze each text once.
    typeql_protocol::lua::memo::enable();
    let corpus = sdk.join("spec/probes");
    let growth = read(&corpus.join("rules/growth.json"))?;
    let mut family_cases = BTreeSet::new();
    let mut node_cases = BTreeSet::new();
    let mut work_cases = BTreeSet::new();
    for rule in growth
        .as_object()
        .ok_or("expected growth rules object")?
        .values()
    {
        let members = rule["models"].as_array().ok_or("missing growth samples")?;
        for pair in members {
            let id = pair[1].as_str().ok_or("expected family case ID")?;
            family_cases.insert(id);
            if rule["metric"] == "nodes" {
                node_cases.insert(id);
            }
            if rule["metric"].as_str().is_some_and(is_work_metric) {
                work_cases.insert(id);
            }
        }
    }
    let start = Instant::now();
    let mut cases = suite_cases(&corpus, &sdk)?;
    let shared = SharedModules::read(&corpus, &cases)?;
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
    std::env::set_var("TYPEQL_STORE_FILE", ":memory:");
    let next = AtomicUsize::new(0);
    let results = Mutex::new(Vec::new());
    let workers = std::thread::available_parallelism()
        .map_or(1, |cpus| cpus.get().saturating_mul(4))
        .min(cases.len())
        .min(16);
    let in_flight = (0..workers).map(|_| Mutex::new(None)).collect::<Vec<_>>();
    let finished = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        if let Some(limit) = memory_limit {
            let (in_flight, finished, scratch) = (&in_flight, &finished, &scratch);
            scope.spawn(move || watch_memory(limit, in_flight, finished, workers, scratch));
        }
        for slot in &in_flight {
            let finished = &finished;
            let next = &next;
            let cases = &cases;
            let results = &results;
            let (corpus, sdk, scratch, shared) = (&corpus, &sdk, &scratch, &shared);
            let (node_cases, work_cases) = (&node_cases, &work_cases);
            std::thread::Builder::new()
                .stack_size(32 << 20)
                .spawn_scoped(scope, move || {
                    let _finished = Finished(finished);
                    loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    let Some(case) = cases.get(index) else { break };
                    *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some((case.id(), Instant::now()));
                    let mut timing = Timing::default();
                    let run = |timing: &mut Timing, forced: Option<usize>, list: bool| {
                        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            observe(
                                case,
                                &corpus,
                                &sdk,
                                &scratch,
                                &shared,
                                timing,
                                node_cases.contains(case.id().as_str()),
                                observe_only || work_cases.contains(case.id().as_str()),
                                forced,
                                list,
                            )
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
                        }
                    };
                    let mut actual = run(&mut timing, None, false);
                    // The planner maps each index to a combination of covering
                    // sets. Check its rows against the manifest and retain the
                    // default plan's metrics. Fixtures that deliberately break
                    // their declarations cannot promise the same rows.
                    if all_choices
                        && case.expected["status"] == "ok"
                        && case.expected.get("known_debt").is_none()
                        && case.expected.get("lying_fixture").is_none()
                    {
                        // A single-table choice can hide other identity groups
                        // in the ordinary result. Always ask for the listing.
                        // Listing all covers does more search than an ordinary
                        // plan. Keep it out of observations and growth checks.
                        let listed = run(&mut Timing::default(), None, true);
                        let mut forced_failures = Vec::new();
                        if let Err(error) = compare_result(&case.expected, &listed)
                            .and_then(|()| declared_nonnull(&listed))
                        {
                            forced_failures.push(format!("listing choices: {error}"));
                        }
                        let alternatives = listed["materializations"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|choice| choice["alternatives"].as_u64());
                        let choices = forced_choices(alternatives);
                        let runs = choices.len();
                        for k in choices {
                            let forced = run(&mut Timing::default(), Some(k), true);
                            if let Err(error) = compare_result(&case.expected, &forced)
                                .and_then(|()| declared_nonnull(&forced))
                            {
                                forced_failures.push(format!("forced choice {k}: {error}"));
                            }
                        }
                        actual["forced_choices"] = json!(runs);
                        if !forced_failures.is_empty() {
                            actual["forced_choice_failures"] = json!(forced_failures);
                        }
                    }
                    // Inspection aid: TYPEQL_PROBE_PRINT also prints observations of a checked run.
                    if observe_only || std::env::var_os("TYPEQL_PROBE_PRINT").is_some() {
                        println!("{}", json!({"case":case.id(),"actual":actual,"parser_runs":timing.parser_runs}));
                    }
                    *slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    results.lock().unwrap().push((index, actual, timing));
                    }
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
        totals.data_tests += timing.data_tests;
        let case = &cases[*index];
        let id = case.id();
        if !observe_only {
            for failure in actual["forced_choice_failures"].as_array().into_iter().flatten() {
                failures += 1;
                eprintln!("{id}: {}", failure.as_str().unwrap_or_default());
            }
            if actual["metrics"]["row_deduplication"].as_u64().unwrap_or(0) > 0 {
                failures += 1;
                eprintln!("{id}: row-level DISTINCT or UNION without ALL");
            }
            if let Some(debt) = case.expected.get("known_debt") {
                debts += 1;
                if let Err(error) = compare_debt(&case.expected, debt, actual) {
                    failures += 1;
                    eprintln!("{id}: {error}");
                }
            } else if let Err(error) = compare_result(&case.expected, actual) {
                failures += 1;
                eprintln!("{id}: {error}");
            }
            if let Err(error) = compare_metrics(&case.expected, &actual["metrics"]) {
                failures += 1;
                eprintln!("{id}: {error}");
            }
            // A fixture that breaks its declarations on purpose cannot keep
            // what the types promise.
            if case.expected.get("lying_fixture").is_none() {
                if let Err(error) = declared_nonnull(actual) {
                    failures += 1;
                    eprintln!("{id}: {error}");
                }
            }
            if case.expected.get("structure_debt").is_some() {
                structure_debts += 1;
            }
            if let Some(error) = actual["data_tests_error"].as_str() {
                failures += 1;
                eprintln!("{id}: data tests: {error}");
            } else if case.checks_data() && actual["data_tests_checked"] != true {
                failures += 1;
                eprintln!("{id}: data tests were not run");
            }
        }
        measurements.insert(id, actual);
    }
    if !observe_only {
        failures += check_growth(&growth, &measurements, &filter)?;
    }
    eprintln!(
        "checked {debts} result debts and {structure_debts} structure debts, {failures} failures"
    );
    eprintln!(
        "probe elapsed sums: setup {:.2}s, rebuild {:.2}s (Lua start {:.2}s), plan {:.2}s, SQL inspection {:.2}s, SQLite {:.2}s, data tests {:.2}s",
        totals.setup.as_secs_f64(), totals.rebuild.as_secs_f64(),
        typeql_lsp::worker::probe_lua_start_time().as_secs_f64(),
        totals.plan.as_secs_f64(), totals.inspect_sql.as_secs_f64(), totals.sqlite.as_secs_f64(),
        totals.data_tests.as_secs_f64(),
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

/// Memory (resident and swapped) allowed to the whole run. A probe whose model grows without
/// bound would otherwise drive the machine into swap long before the results are
/// printed; the run aborts instead and names the probes in flight. About twice
/// the largest suite peak (pb/, 4.4 GB with 16 workers).
const DEFAULT_MEMORY_LIMIT_MB: u64 = 9216;

/// `TYPEQL_PROBE_MEMORY_LIMIT_MB`: megabytes, `0` disables the limit.
fn memory_limit(value: Option<&str>) -> Result<Option<u64>, String> {
    let megabytes = match value.map(str::trim) {
        None | Some("") => DEFAULT_MEMORY_LIMIT_MB,
        Some(text) => text.parse::<u64>().map_err(|_| {
            format!("TYPEQL_PROBE_MEMORY_LIMIT_MB: expected megabytes, got {text:?}")
        })?,
    };
    Ok((megabytes > 0).then(|| megabytes << 20))
}

type InFlight = Mutex<Option<(String, Instant)>>;

/// Counts workers that stopped, including by a panic.
struct Finished<'a>(&'a AtomicUsize);

impl Drop for Finished<'_> {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::Release);
    }
}

/// The runaway is almost always the probe that has run longest.
fn longest_first(
    now: Instant,
    probes: impl IntoIterator<Item = (String, Instant)>,
) -> Vec<(String, Duration)> {
    let mut probes = probes
        .into_iter()
        .map(|(id, start)| (id, now.saturating_duration_since(start)))
        .collect::<Vec<_>>();
    probes.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    probes
}

fn watch_memory(
    limit: u64,
    in_flight: &[InFlight],
    finished: &AtomicUsize,
    workers: usize,
    scratch: &Path,
) {
    while finished.load(Ordering::Acquire) < workers {
        if let Some(resident) = resident_bytes().filter(|resident| *resident > limit) {
            let probes = longest_first(
                Instant::now(),
                in_flight
                    .iter()
                    .filter_map(|slot| slot.lock().unwrap_or_else(|e| e.into_inner()).clone()),
            );
            eprintln!(
                "probe run aborted: memory in use {} MB (resident and swapped) exceeds the limit of {} MB \
                 (TYPEQL_PROBE_MEMORY_LIMIT_MB, 0 disables it); probes in flight, longest first:",
                resident >> 20,
                limit >> 20
            );
            for (id, elapsed) in probes {
                eprintln!("  {id}: {:.1}s", elapsed.as_secs_f64());
            }
            let _ = fs::remove_dir_all(scratch);
            // Lua children are spawned with PR_SET_PDEATHSIG and die with this process.
            std::process::exit(3);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[cfg(target_os = "linux")]
fn resident_bytes() -> Option<u64> {
    // Swapped pages count too: under memory pressure a runaway keeps growing
    // in swap while its resident part stops at what the machine has left.
    let status = fs::read_to_string("/proc/self/status").ok()?;
    let kilobytes = |name: &str| {
        status
            .lines()
            .find_map(|line| line.strip_prefix(name))
            .and_then(|rest| rest.split_whitespace().next()?.parse::<u64>().ok())
    };
    Some((kilobytes("VmRSS:")? + kilobytes("VmSwap:").unwrap_or(0)) << 10)
}

#[cfg(not(target_os = "linux"))]
fn resident_bytes() -> Option<u64> {
    None
}

fn compare_debt(intended: &Value, debt: &Value, actual: &Value) -> Result<(), String> {
    if let Err(error) = compare_result(&debt["observed"], actual) {
        let reason = &debt["reason"];
        if compare_result(intended, actual).is_ok()
            || (intended["status"] == "ok"
                && intended.get("rows").is_none()
                && actual["status"] == "ok"
                && actual["no_result"] != true)
        {
            return Err(format!(
                "known debt now passes ({reason}); remove the debt and verify its SQL snapshot"
            ));
        }
        return Err(format!("known debt changed ({reason}): {error}"));
    }
    Ok(())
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
    let columns_match = expected["columns"] == actual["columns"]
        || matches!((expected["columns"].as_array(), actual["columns"].as_array()),
        (Some(expected), Some(actual)) if expected.len() == actual.len()
            && expected.iter().zip(actual).all(|(expected, actual)| {
                expected["name"] == actual["name"]
                    && expected["type"] == actual["type"]
                    && (expected["nullable"].is_null() || expected["nullable"] == actual["nullable"])
            }));
    if !columns_match {
        return Err(format!(
            "expected columns {}, got {}",
            expected["columns"], actual["columns"]
        ));
    }
    match want {
        "plan_only" => {}
        "ok" if expected["no_result"] == true && actual["no_result"] == true => {}
        "ok" => {
            let want = row_bag(expected)?;
            let got = row_bag(actual)?;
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
            if matches!(
                (diagnostic_keys(&expected["diagnostics"]), diagnostic_keys(&actual["diagnostics"])),
                (Some(want), Some(got)) if want == got
            ) => {}
        "execution_error"
            if expected["error"].is_string() && expected["error"] == actual["error"] => {}
        // A failure without a diagnostic is never an intended result: record
        // one only as the observation of a known debt.
        "runner_error"
            if expected["error"].is_string() && expected["error"] == actual["error"] => {}
        "runner_error" => {
            return Err(format!(
                "expected runner error {}, got {}",
                expected["error"], actual["error"]
            ))
        }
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

/// A result column declared non-null holds no NULL in the rows. The
/// declaration follows from the logical type of the column alone, so a NULL
/// there shows a type that promises more than its formula gives.
fn declared_nonnull(actual: &Value) -> Result<(), String> {
    let (Some(columns), Some(rows)) = (actual["columns"].as_array(), actual["rows"].as_array())
    else {
        return Ok(());
    };
    let broken = columns
        .iter()
        .enumerate()
        .filter(|(index, column)| {
            column["nullable"] == false
                && rows.iter().any(|row| {
                    let cell = match column["name"].as_str() {
                        Some(name) if row.is_object() => row.get(name),
                        _ => row.get(*index),
                    };
                    cell.is_none_or(Value::is_null)
                })
        })
        .map(|(_, column)| column["name"].as_str().unwrap_or_default())
        .collect::<Vec<_>>();
    if broken.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "a column declared non-null holds NULL: {}",
            broken.join(", ")
        ))
    }
}

fn row_bag(outcome: &Value) -> Result<BTreeMap<String, usize>, String> {
    let columns = outcome["columns"]
        .as_array()
        .ok_or("missing result columns")?;
    let rows = outcome["rows"].as_array().ok_or("missing row bag")?;
    let mut bag = BTreeMap::new();
    for row in rows {
        let length = row
            .as_array()
            .map(Vec::len)
            .or_else(|| row.as_object().map(serde_json::Map::len));
        if length != Some(columns.len()) {
            return Err(format!("row width differs from the result columns: {row}"));
        }
        let cells = columns
            .iter()
            .enumerate()
            .map(|(index, column)| {
                let name = column["name"].as_str().ok_or("missing column name")?;
                let cell = if row.is_object() {
                    row.get(name)
                } else {
                    row.get(index)
                }
                .ok_or_else(|| format!("missing {name} in row {row}"))?;
                let number = cell
                    .as_number()
                    .map(ToString::to_string)
                    .or_else(|| cell[EXACT_NUMBER].as_str().map(str::to_owned));
                let Some(number) = number else {
                    return Ok(cell.clone());
                };
                let parts = sql::decimal_parts(&number).ok_or("invalid numeric cell")?;
                Ok(json!({EXACT_NUMBER: parts}))
            })
            .collect::<Result<Vec<Value>, String>>()?;
        *bag.entry(Value::Array(cells).to_string()).or_default() += 1;
    }
    Ok(bag)
}

fn diagnostic_keys(diagnostics: &Value) -> Option<Vec<(&str, u64, Option<&str>)>> {
    let mut keys = diagnostics
        .as_array()?
        .iter()
        .map(|diagnostic| {
            let code = match diagnostic.get("code") {
                Some(code) => Some(code.as_str()?),
                None => None,
            };
            Some((
                diagnostic["path"].as_str()?,
                diagnostic["line"].as_u64()?,
                code,
            ))
        })
        .collect::<Option<Vec<_>>>()?;
    keys.sort_unstable();
    Some(keys)
}

fn compare_metrics(case: &Value, actual: &Value) -> Result<(), String> {
    let expected = &case["metrics"];
    if actual.is_null() {
        return if expected.is_null() {
            Ok(())
        } else {
            Err("compiled SQL and its metrics are missing".into())
        };
    }
    let mut differences = Vec::new();
    if actual["unread_cte_columns"].as_u64().is_some_and(|count| count != 0) {
        differences.push(format!("{} unread CTE columns", actual["unread_cte_columns"]));
    }
    // A condition of both sides of a pair is its `ON`, never `WHERE` of a
    // `CROSS JOIN` (docs/sql-generation.md §7.2).
    if actual["pair_equalities"].as_u64().is_some_and(|count| count != 0) {
        differences.push(format!("{} equalities of CROSS JOIN pairs in WHERE", actual["pair_equalities"]));
    }
    // A divisor other than a literal is tested in SQL (`NULLIF`), whatever
    // its type promises (docs/sql-generation.md §7).
    if actual["unchecked_divisions"].as_u64().is_some_and(|count| count != 0) {
        differences.push(format!("{} divisions by an untested divisor", actual["unchecked_divisions"]));
    }
    if case["reference_sql"] == true {
        for (key, defect) in READABILITY_METRICS {
            if actual[key].as_u64().is_some_and(|count| count != 0) {
                differences.push(format!("{} {defect}", actual[key]));
            }
        }
    }
    if let (Some(words), Some(reference)) =
        (actual["words"].as_u64(), case["reference_words"].as_u64())
    {
        if words as f64 > reference as f64 * REFERENCE_WORDS_RATIO {
            differences.push(format!(
                "{words} SQL words exceed {REFERENCE_WORDS_RATIO} x {reference} words of the hand-written reference"
            ));
        }
    }
    // Both fallbacks can return the correct rows. Track missing demand
    // independently of the result for stored properties and restricted stages.
    let choice_misses = expected.get("materialization_misses").cloned().unwrap_or(json!(0));
    if actual.get("materialization_misses").is_some_and(|count| *count != choice_misses) {
        differences.push(format!(
            "materialization_misses expected {choice_misses}, got {}",
            actual["materialization_misses"]
        ));
    }
    let misses = expected.get("reader_condition_misses").cloned().unwrap_or(json!(0));
    if actual.get("reader_condition_misses").is_some_and(|count| *count != misses) {
        differences.push(format!(
            "reader_condition_misses expected {misses}, got {}",
            actual["reader_condition_misses"]
        ));
    }
    if let Some(restricted) = expected.get("restricted_stage_inputs") {
        if actual["restricted_stage_inputs"] != *restricted {
            differences.push(format!(
                "restricted_stage_inputs expected {restricted}, got {}",
                actual["restricted_stage_inputs"]
            ));
        }
    }
    let debt = &case["structure_debt"];
    for key in STRUCTURE_METRICS {
        if let Some(record) = debt["metrics"].get(key) {
            if actual[key] != record["observed"] {
                differences.push(format!(
                    "structure debt {key} changed from {} to {} (target {}, {})",
                    record["observed"], actual[key], record["expected"], debt["reason"]
                ));
            }
        } else if (expected.get(key).is_some() || matches!(key, "joins" | "reads" | "grouping_sets"))
            && actual[key] != expected[key]
        {
            differences.push(format!(
                "{key} expected {}, got {}",
                expected[key], actual[key]
            ));
        }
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

    #[test]
    fn forced_choices_reach_inputs_after_eight_stored_variants() {
        let sample = |counts: &[u64]| forced_choices(counts.iter().copied()).collect::<Vec<_>>();
        assert!(sample(&[0, 1]).is_empty());
        assert_eq!(sample(&[2, 4]), (0..8).collect::<Vec<_>>());
        assert_eq!(sample(&[9]), [0, 1, 2, 3, 4, 5, 6, 8]); // B_INPUTS at 8
        assert_eq!(sample(&[3, 5]), [0, 2, 4, 6, 8, 10, 12, 14]);
        let huge = sample(&[u64::MAX; 3]);
        assert_eq!(huge[7], usize::MAX);
        assert!(huge.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn work_growth_reports_doublings_without_a_ceiling_and_requires_measurements() {
        let mut rule = json!({"g": {
            "metric": "engine_steps", "models": [[8,"a"],[16,"b"]], "observe_only": true
        }});
        let a = json!({"metrics": {"engine_steps": 1}});
        let b = json!({"metrics": {"engine_steps": u64::MAX}});
        let mut observations = BTreeMap::from([("a".to_owned(), &a), ("b".to_owned(), &b)]);
        assert_eq!(check_growth(&rule, &observations, ""), Ok(0));
        rule["g"]["limit"] = json!({"fixed": 1, "per_step": 1});
        assert!(check_growth(&rule, &observations, "").is_err());
        rule["g"].as_object_mut().unwrap().remove("limit");
        observations.remove("b");
        assert!(check_growth(&rule, &observations, "").is_err());
    }

    #[test]
    fn reports_sql_work_per_node_and_change_since_each_previous_sample() {
        let models = json!([[4, "a"], [8, "b"], [16, "c"]]);
        let [a, b, c] = [0, 10, 25].map(|work| {
            json!({"metrics": {"sql_plan_steps": work, "sql_printed_nodes": 5}})
        });
        let observations = BTreeMap::from([
            ("a".to_owned(), &a),
            ("b".to_owned(), &b),
            ("c".to_owned(), &c),
        ]);
        assert_eq!(
            report_work("sql_plan_steps", models.as_array().unwrap(), &observations).unwrap(),
            "4 → 0 [0.00/node], 8 → 10 [2.00/node], 16 → 25 (2.50×) [5.00/node]"
        );
    }

    #[test]
    fn growth_still_checks_sql_structure() {
        let rules = json!({"g": {
            "metric": "joins", "models": [[8,"a"],[16,"b"]], "limit": {"fixed": 1, "per_step": 0}
        }});
        let a = json!({"metrics": {"joins": 1}});
        let b = json!({"metrics": {"joins": 2}});
        let observations = BTreeMap::from([("a".to_owned(), &a), ("b".to_owned(), &b)]);
        assert_eq!(check_growth(&rules, &observations, ""), Ok(1));
    }

    #[test]
    fn memory_limit_defaults_parses_megabytes_and_zero_disables_it() {
        let default = Some(DEFAULT_MEMORY_LIMIT_MB << 20);
        assert_eq!(memory_limit(None), Ok(default));
        assert_eq!(memory_limit(Some(" ")), Ok(default));
        assert_eq!(memory_limit(Some("100")), Ok(Some(100 << 20)));
        assert_eq!(memory_limit(Some("0")), Ok(None));
        assert!(memory_limit(Some("4G")).is_err());
        assert!(memory_limit(Some("-1")).is_err());
    }

    #[test]
    fn probes_in_flight_are_reported_longest_first() {
        let now = Instant::now();
        let started = |seconds| now - Duration::from_secs(seconds);
        let report = longest_first(
            now,
            [("a/short".into(), started(1)), ("b/runaway".into(), started(90)), ("c/mid".into(), started(5))],
        );
        let ids = report.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>();
        assert_eq!(ids, ["b/runaway", "c/mid", "a/short"]);
        assert!(report[0].1 >= Duration::from_secs(90));
    }

    #[test]
    fn pair_equalities_count_role_keys_where_pairs_are_formed() {
        let pairs = |sql: &str| sql::ProbeQuery::parse(sql).metrics(false)["pair_equalities"].clone();
        // A role's value found after the pairs is not a key of the pairing.
        let late = r#"WITH "p" AS (SELECT "a"."k" AS "k", "b"."id" AS "id", "b"."item" AS "item" FROM "t" AS "a" CROSS JOIN "u" AS "b" WHERE ("a"."s" = "b"."s") AND ("a"."at" < "b"."at")) SELECT "p"."id" FROM "p" LEFT JOIN "v" AS "c" ON "p"."item" = "c"."key" WHERE "p"."k" = "c"."k""#;
        assert_eq!(pairs(late), json!(1));
        let placed = r#"SELECT "a"."id" FROM "t" AS "a" CROSS JOIN "u" AS "b" WHERE ("a"."s" = "b"."s") AND (CASE WHEN "a"."x" IS NOT NULL THEN "a"."k" END = "b"."k") AND ("a"."k" = 1)"#;
        assert_eq!(pairs(placed), json!(2));
    }

    #[test]
    fn pair_conditions_count_conditions_evaluated_on_pairs() {
        let conditions =
            |sql: &str| sql::ProbeQuery::parse(sql).metrics(false)["pair_conditions"].clone();
        // A one-role condition after the pairing, read through a CTE of pairs.
        let late = r#"WITH "p" AS (SELECT "a"."k" AS "k", "b"."id" AS "id", "b"."item" AS "item" FROM "t" AS "a" CROSS JOIN "u" AS "b" WHERE ("a"."s" = "b"."s")), "g" AS (SELECT "p"."id" AS "id", COUNT(1) AS "n" FROM "p" LEFT JOIN "v" AS "c" ON "p"."item" = "c"."key" WHERE ("c"."x" = 10) GROUP BY "p"."id") SELECT "g"."id" FROM "g" WHERE "g"."n" > 1"#;
        assert_eq!(conditions(late), json!(2));
        // The same condition on the role's rows before the pairing.
        let placed = r#"WITH "r" AS (SELECT "u"."id" AS "id", "u"."s" AS "s" FROM "u" LEFT JOIN "v" AS "c" ON "u"."item" = "c"."key" WHERE ("c"."x" = 10)), "g" AS (SELECT "b"."id" AS "id", COUNT(1) AS "n" FROM "t" AS "a" CROSS JOIN "r" AS "b" WHERE ("a"."s" = "b"."s") GROUP BY "b"."id") SELECT "g"."id" FROM "g" WHERE "g"."n" > 1"#;
        assert_eq!(conditions(placed), json!(1));
        // A pairing condition printed in `ON` is evaluated on the pairs too;
        // an equality of columns there is a join key.
        let on = r#"SELECT "a"."id" FROM "t" AS "a" INNER JOIN "u" AS "b" ON ("a"."s" = "b"."s") AND ("a"."at" < "b"."at") WHERE ("a"."k" = 1)"#;
        assert_eq!(conditions(on), json!(2));
        let pairs = |sql: &str| sql::ProbeQuery::parse(sql).metrics(false)["pair_equalities"].clone();
        assert_eq!(pairs(on), json!(0));
    }

    #[test]
    fn unchecked_divisions_count_divisors_without_a_test() {
        let divisions = |sql: &str| sql::ProbeQuery::parse(sql).metrics(false)["unchecked_divisions"].clone();
        assert_eq!(divisions(r#"SELECT "a"."x" / NULLIF("a"."y", 0), "a"."x" / 2, "a"."x" / 1.5 FROM "t" AS "a""#), json!(0));
        assert_eq!(divisions(r#"SELECT "a"."x" / "a"."y" FROM "t" AS "a""#), json!(1));
        // A divisor read by the name of its tested definition is tested.
        assert_eq!(divisions(r#"WITH "v" AS (SELECT "a"."x", NULLIF("a"."y", 0) AS "d" FROM "t" AS "a") SELECT "v"."x" / "v"."d" FROM "v""#), json!(0));
    }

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
        assert!(suite_cases(&temp.0, &temp.0)
            .err()
            .unwrap()
            .contains("suite has no manifest"));
    }

    #[test]
    fn unrecorded_model_fails() {
        let temp = fixture();
        fs::write(temp.0.join("suite.json"), "{}").unwrap();
        fs::write(temp.0.join("suite/model.lua"), "return nil").unwrap();
        assert!(suite_cases(&temp.0, &temp.0)
            .err()
            .unwrap()
            .contains("no manifest entry"));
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
        assert!(
            error.contains("model.lua") && error.contains("no manifest entry"),
            "{error}"
        );
    }

    #[test]
    fn manifest_entry_without_model_fails() {
        let temp = fixture();
        fs::write(temp.0.join("suite.json"), r#"{"model":{}}"#).unwrap();
        assert!(suite_cases(&temp.0, &temp.0)
            .err()
            .unwrap()
            .contains("model missing"));
    }

    #[test]
    fn duplicate_json_keys_fail_at_any_depth() {
        let temp = fixture();
        let manifest = temp.0.join("suite.json");
        for invalid in [
            r#"{"model":{},"model":{}}"#,
            r#"{"model":{"status":"ok","status":"diagnostic"}}"#,
        ] {
            fs::write(&manifest, invalid).unwrap();
            let error = suite_cases(&temp.0, &temp.0).err().unwrap();
            assert!(error.contains("duplicate JSON key"), "{error}");
        }
    }

    #[test]
    fn rows_sidecar_must_be_named_by_the_manifest() {
        let temp = fixture();
        fs::write(temp.0.join("suite/model.lua"), "return nil").unwrap();
        fs::write(temp.0.join("suite/model.rows.json"), "[]").unwrap();
        let manifest = temp.0.join("suite.json");
        fs::write(&manifest, r#"{"model":{}}"#).unwrap();
        let error = suite_cases(&temp.0, &temp.0).err().unwrap();
        assert!(
            error.contains("model.rows.json") && error.contains("rows_file: true"),
            "{error}"
        );
        fs::write(&manifest, r#"{"model":{"rows_file":true}}"#).unwrap();
        assert_eq!(
            suite_cases(&temp.0, &temp.0).unwrap()[0].expected["rows"],
            json!([])
        );
    }

    #[test]
    fn structure_debt_needs_the_target_and_only_excuses_its_recorded_regression() {
        let metrics = json!({"joins":1,"reads":{},"grouping_sets":0});
        let actual = json!({"joins":2,"reads":{},"grouping_sets":0});
        let fixture = || Case {
            suite: "suite".into(),
            name: "model".into(),
            expected: json!({"metrics":metrics}),
        };
        let ledger = |target| {
            json!({"suite/model":{"reason":"debt","metrics":{
                "joins":{"expected":target,"observed":2}
            }}})
        };
        let mut cases = [fixture()];
        attach_debts(&mut cases, json!({}), ledger(1)).unwrap();
        assert!(compare_metrics(&cases[0].expected, &actual).is_ok());
        assert!(compare_metrics(&fixture().expected, &actual)
            .unwrap_err()
            .contains("joins expected 1"));
        assert!(attach_debts(&mut [fixture()], json!({}), ledger(0)).is_err());
        let mut recovered = actual;
        recovered["joins"] = json!(1);
        assert!(compare_metrics(&cases[0].expected, &recovered)
            .unwrap_err()
            .contains("structure debt joins changed"));
    }

    #[test]
    fn a_debt_with_no_discrepancy_fails() {
        let expected = json!({
            "status":"ok",
            "columns":[{"name":"value","type":"Integer","nullable":false}],
            "rows":[[1]],
        });
        let case = Case {
            suite: "suite".into(),
            name: "model".into(),
            expected: expected.clone(),
        };
        let debt = json!({"suite/model":{"reason":"debt","observed":expected}});
        let error = attach_debts(&mut [case], debt, json!({})).unwrap_err();
        assert!(
            error.contains("known_debt has no result discrepancy"),
            "{error}"
        );
    }

    #[test]
    fn row_comparison_checks_values_and_the_compiled_schema() {
        let columns = json!([
            {"name":"a","type":"Number","nullable":true},
            {"name":"b","type":"String","nullable":false},
        ]);
        let snapshot = |rows| json!({"status":"ok","columns":columns,"rows":rows});
        let expected = snapshot(json!([[10, "10.0"], [10, "10.0"], [null, "[]"]]));
        assert!(compare_result(
            &expected,
            &snapshot(json!([
                {"b":"10.0","a":10.0},{"b":"[]","a":null},{"a":1e1,"b":"10.0"}
            ]))
        )
        .is_ok());
        for rows in [
            json!([[true, "10.0"], [10, "10.0"], [null, "[]"]]),
            json!([["10", "10.0"], [10, "10.0"], [null, "[]"]]),
            json!([[10, "10"], [10, "10.0"], [null, "[]"]]),
            json!([[10, "10.0"], [10, "10.0"], [null, "[ ]"]]),
            json!([[10, "10.0"], [10, "10.0"], [0, "[]"]]),
            json!([[10, "10.0"], [null, "[]"]]),
        ] {
            let observed = snapshot(rows);
            assert!(compare_result(&expected, &observed).is_err(), "{observed}");
        }
        let mut observed = expected.clone();
        observed["columns"][0]["type"] = json!("Integer");
        assert!(compare_result(&expected, &observed).is_err());
        observed = expected.clone();
        observed["columns"][0]["nullable"] = json!(false);
        assert!(compare_result(&expected, &observed).is_err());
        observed["columns"] = columns.clone();
        observed["columns"].as_array_mut().unwrap().reverse();
        assert!(compare_result(&expected, &observed).is_err());
        let exact = |n| snapshot(decode_json(serde_json::from_str(n).unwrap(), true, 0).unwrap());
        assert!(compare_result(
            &exact(r#"[[9007199254740993,"x"]]"#),
            &exact(r#"[[9007199254740992.0,"x"]]"#)
        )
        .is_err());
        assert!(compare_result(
            &exact(r#"[[9223372036854775807000000000000,"x"]]"#),
            &exact(r#"[[9.223372036854776e30,"x"]]"#)
        )
        .is_err());
    }

    #[test]
    fn a_null_in_a_column_declared_non_null_is_reported() {
        let outcome = |rows| {
            json!({"status":"ok","rows":rows,"columns":[
                {"name":"a","type":"Integer","nullable":false},
                {"name":"b","type":"String","nullable":true},
            ]})
        };
        assert!(declared_nonnull(&outcome(json!([[1, null], [2, "x"]]))).is_ok());
        assert!(declared_nonnull(&outcome(json!([{"b":null,"a":1}]))).is_ok());
        for rows in [json!([[1, "x"], [null, "y"]]), json!([{"b":"x","a":null}])] {
            let error = declared_nonnull(&outcome(rows)).unwrap_err();
            assert!(error.ends_with(": a"), "{error}");
        }
        assert!(declared_nonnull(&json!({"status":"diagnostic"})).is_ok());
    }

    #[test]
    fn a_recovered_typed_oracle_reports_that_the_debt_now_passes() {
        let expected = json!({
            "status":"ok",
            "columns":[{"name":"flag","type":"Bool","nullable":null}],
            "rows":[[true],[false],[null]],
        });
        let debt = json!({"reason":"SQLite failure","observed":{
            "status":"execution_error","error":"fixture error"
        }});
        let mut actual = expected.clone();
        actual["columns"][0]["nullable"] = json!(true);
        for (row, mut adapter) in actual["rows"].as_array_mut().unwrap().iter_mut().zip([
            json!(1.0),
            json!(false),
            Value::Null,
        ]) {
            assert!(decode_bool(&mut adapter));
            row[0] = adapter;
        }
        assert!(compare_debt(&expected, &debt, &actual)
            .unwrap_err()
            .contains("known debt now passes"));
        assert!(!decode_bool(&mut json!("true")));
        let mut sqlite_real = json!(12.5);
        assert!(decode_bool(&mut sqlite_real));
        assert_eq!(sqlite_real, json!(true));
    }

    #[test]
    fn diagnostics_match_code_and_location_as_a_bag() {
        let expected = json!({"status":"diagnostic","diagnostics":[
            {"path":"project.lua","line":2,"code":"module_failure"},
            {"path":"project.lua","line":2},
        ]});
        let mut actual = json!({"status":"diagnostic","diagnostics":[
            {"path":"project.lua","line":2,"message":"wording can change"},
            {"path":"project.lua","line":2,"code":"module_failure","message":"new wording"},
        ]});
        assert!(compare_result(&expected, &actual).is_ok());
        actual["diagnostics"][1]["code"] = json!("lua_syntax");
        assert!(compare_result(&expected, &actual).is_err());
        actual["diagnostics"][1]["code"] = json!("module_failure");
        actual["diagnostics"][0]["line"] = json!(3);
        assert!(compare_result(&expected, &actual).is_err());
        actual["diagnostics"][0]["line"] = json!(2);
        actual["diagnostics"][0]["path"] = json!("other.lua");
        assert!(compare_result(&expected, &actual).is_err());
        actual["diagnostics"].as_array_mut().unwrap().remove(0);
        assert!(compare_result(&expected, &actual).is_err());
    }
}

fn is_work_metric(metric: &str) -> bool {
    metric == "token_requests" || WORK_METRICS.iter().any(|(name, _)| metric == *name)
}

fn report_work(
    metric: &str,
    models: &[Value],
    observations: &BTreeMap<String, &Value>,
) -> Result<String, String> {
    let mut previous = None;
    let mut samples = Vec::new();
    for model in models {
        let n = model[0].as_u64().ok_or("expected family size")?;
        let id = model[1].as_str().ok_or("expected family case ID")?;
        let actual = observations
            .get(id)
            .ok_or_else(|| format!("missing observation for {id}"))?;
        let metrics = &actual["metrics"];
        let work = metrics[metric]
            .as_u64()
            .ok_or_else(|| format!("missing {metric} for {id}"))?;
        let mut sample = format!("{n} → {work}");
        if let Some((size, count)) = previous {
            if n <= size {
                return Err(format!("expected increasing family sizes at {id}"));
            }
            if count > 0 {
                sample.push_str(&format!(" ({:.2}×)", work as f64 / count as f64));
            }
        }
        if metric == "sql_plan_steps" {
            let nodes = metrics["sql_printed_nodes"]
                .as_u64()
                .ok_or_else(|| format!("missing sql_printed_nodes for {id}"))?;
            if nodes > 0 {
                sample.push_str(&format!(" [{:.2}/node]", work as f64 / nodes as f64));
            }
        }
        samples.push(sample);
        previous = Some((n, work));
    }
    Ok(samples.join(", "))
}

fn check_growth(
    rules: &Value,
    observations: &BTreeMap<String, &Value>,
    filter: &str,
) -> Result<usize, String> {
    let mut failures = 0;
    for (name, rule) in rules.as_object().ok_or("expected growth rules object")? {
        let metric = rule["metric"].as_str().ok_or("missing growth metric")?;
        let models = rule["models"].as_array().ok_or("missing growth samples")?;
        if !filter.is_empty()
            && !models
                .iter()
                .all(|model| model[1].as_str().is_some_and(|id| id.contains(filter)))
        {
            continue;
        }
        if is_work_metric(metric) {
            if models.is_empty()
                || rule["observe_only"] != true
                || rule.as_object().is_some_and(|fields| {
                    fields.keys().any(|key| !matches!(key.as_str(), "metric" | "models" | "observe_only"))
                })
            {
                return Err(format!("{name}: work metrics require an observation series without limits"));
            }
            let series = report_work(metric, models, observations)?;
            eprintln!("{name}: {metric} {series}");
            continue;
        }
        let samples = models
            .iter()
            .map(|sample| {
                let n = sample[0].as_i64().ok_or("expected family size")?;
                let id = sample[1].as_str().ok_or("expected family case ID")?;
                let size = observations
                    .get(id)
                    .and_then(|actual| actual["metrics"][metric].as_i64());
                Ok((n, id, size))
            })
            .collect::<Result<Vec<_>, String>>()?;
        if let Some(limit) = rule.get("limit") {
            let fixed = limit["fixed"].as_i64().ok_or("missing fixed SQL size limit")?;
            let per_step = limit["per_step"]
                .as_i64()
                .ok_or("missing SQL size limit per unit")?;
            let power = match limit.get("power") {
                None => 1,
                Some(value) => value
                    .as_u64()
                    .and_then(|value| u32::try_from(value).ok())
                    .filter(|&value| value > 0)
                    .ok_or("invalid SQL size limit power")?,
            };
            if samples.is_empty() || fixed < 0 || per_step < 0 {
                return Err(format!("{name}: invalid SQL size limit"));
            }
            for (n, id, size) in samples {
                let maximum = n
                    .checked_pow(power)
                    .and_then(|size| per_step.checked_mul(size))
                    .and_then(|variable| fixed.checked_add(variable))
                    .ok_or("SQL size limit overflow")?;
                match size {
                    Some(size) if size <= maximum => {}
                    _ => {
                        failures += 1;
                        eprintln!("{name}: {id}: {metric} {size:?}, limit {maximum}");
                    }
                }
            }
            continue;
        }
        let samples = samples
            .into_iter()
            .map(|(n, id, size)| {
                size.map(|size| (n, size))
                    .ok_or_else(|| format!("{name}: missing {metric} for {id}"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        if samples.len() < 3 || samples.windows(2).any(|w| w[0].0 >= w[1].0) {
            return Err(format!(
                "{name}: need at least three increasing family sizes"
            ));
        }
        let debt = rule["nonlinear_debt"].as_str();
        let mut nonlinear = false;
        for triple in samples.windows(3) {
            let [(a, x), (b, y), (c, z)] = triple else {
                unreachable!()
            };
            if (z - y) * (b - a) != (y - x) * (c - b) {
                nonlinear = true;
                if let Some(reason) = debt {
                    eprintln!("{name}: growth debt ({reason}): {metric} {triple:?}");
                } else {
                    failures += 1;
                    eprintln!("{name}: non-linear {metric}: {triple:?}");
                }
            }
        }
        if debt.is_some() && !nonlinear {
            failures += 1;
            eprintln!("{name}: {metric} is now linear; remove the growth debt");
        }
    }
    Ok(failures)
}
