//! Acceptance tests of docs/migration-plan.md §2.C and §2.D, written black-box
//! against the target behaviour (architecture §3, semantics §7). Each is enabled
//! by the step named in its `ignore`. C.1-4 use the model API of step 2; C.5,
//! C.6 and D use the step 4 API (`tq.namespace`, `tq.use`, no `project`).
//! Target-only observation goes through the LSP request `typeql/inspect`, which
//! waits for the rebuild like any request. Implemented (step 2a):
//! `{"namespace":ns}` -> `{name: [candidate]}` and `{"namespace":ns,"name":n}` ->
//! `[candidate]`, where candidate = `{"cell": id, "location": {path, line},
//! "declared_by": module, "message": error text or null}`. Errors live in
//! `@error/<module>`. Planned: `{"cell":id}` -> `{"formula","result","refcount",
//! "users"}` or null (C.3); `domain` in candidates (step 4);
//! `{"access":{path,line,character}}` -> the candidate recorded by execution
//! for that `x.name` (D.7).
include!("support/saved_lsp.rs");

fn project(entry: &str, files: &[(&str, &str)]) -> Lsp {
    let root = std::env::temp_dir().join(format!("typeql-target-{}", uuid::Uuid::new_v4()));
    let sdk = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("typeql.json"),
        json!({"library":sdk,"entrypoint":entry}).to_string(),
    )
    .unwrap();
    for (path, source) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, source).unwrap();
    }
    Lsp::connect(root, false)
}
impl Lsp {
    fn inspect(&mut self, id: i64, params: Value) -> Value {
        self.send(json!({"id":id,"method":"typeql/inspect","params":params}));
        let reply = self.response(id);
        assert!(reply.get("error").is_none(), "{reply}");
        reply["result"].clone()
    }
    fn rebuild(&self) -> Value {
        let output = self.cli("rebuild");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }
    fn errors(&self) -> String {
        self.rebuild()["errors"].to_string()
    }
    /// Line (0-based) of the declaration that `textDocument/definition` selects.
    fn definition(&mut self, id: i64, path: &str, line: usize, character: usize) -> Option<u64> {
        let uri = file_uri(&self.root.join(path));
        self.send(json!({"id":id,"method":"textDocument/definition","params":{"textDocument":{"uri":uri},"position":{"line":line,"character":character}}}));
        let reply = self.response(id);
        assert!(reply.get("error").is_none(), "{reply}");
        reply["result"]["range"]["start"]["line"].as_u64()
    }
    fn run(&self, args: &[&str]) -> std::process::Output {
        Command::new(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/release/typeql-lsp"),
        )
        .args(args)
        .current_dir(&self.root)
        .env("TYPEQL_SELECTED_LAUNCHER", "test")
        .env_remove("TYPEQL_ROOT")
        .env_remove("TYPEQL_STORE_FILE")
        .output()
        .unwrap()
    }
}
/// Position (0-based line, character) of the first `needle` in `source`.
fn at(source: &str, needle: &str) -> (usize, usize) {
    let offset = source
        .find(needle)
        .unwrap_or_else(|| panic!("missing {needle}"));
    let prefix = &source[..offset];
    (
        prefix.matches('\n').count(),
        offset - prefix.rfind('\n').map_or(0, |n| n + 1),
    )
}
fn line_of(source: &str, needle: &str) -> u64 {
    at(source, needle).0 as u64
}

// ---- C. Graph (current model API at step 2) ----

const ITEMS: &str = "local tq=require('typeql')\nreturn function()\nlocal p=tq.project()\nlocal Item=p:dimension('Item',tq.Number)\nlocal a=p:metric(Item,'a',tq.Number)\nlocal b=p:metric(Item,'b',tq.Number)\nlocal total=p:metric(Item,'total',tq.Number,function(i) return i.a+i.b end)\nreturn {project=p,Item=Item}\nend\n";
fn items(source: &str) -> Lsp {
    let lsp = project("demo.model", &[("demo/model.lua", source)]);
    lsp.rebuild();
    lsp
}
fn cell(report: &Value, name: &str) -> Value {
    let cells = report["cells"]["demo.model"].as_object().unwrap();
    let (_, id) = cells
        .iter()
        .find(|(key, _)| key.ends_with(&format!("::{name}")))
        .unwrap_or_else(|| panic!("no cell named {name}: {report}"));
    id.clone()
}

#[test]
fn c1_cell_ids_are_stable_across_runs_and_positions() {
    let mut first = items(ITEMS);
    let mut second = items(&format!("\n\n-- moved\n\n{ITEMS}"));
    let (one, two) = (first.report(), second.report());
    for name in ["Item", "a", "b", "total"] {
        assert_eq!(cell(&one, name), cell(&two, name), "{name}");
    }
}

#[test]
#[ignore = "step 2"]
fn c2_changed_input_gives_a_new_dependent_cell_without_its_text_changing() {
    let mut lsp = items(ITEMS);
    let before = lsp.report();
    lsp.saved(
        "demo/model.lua",
        &ITEMS.replace("'a',tq.Number", "'a',tq.Number|tq.Null"),
    );
    lsp.rebuild();
    let after = lsp.report();
    assert_ne!(cell(&before, "a"), cell(&after, "a"));
    assert_ne!(cell(&before, "total"), cell(&after, "total"));
    assert_eq!(cell(&before, "b"), cell(&after, "b"));
}

#[test]
#[ignore = "step 2"]
fn c3_cells_without_users_are_deleted_with_their_refcount() {
    let mut lsp = items(ITEMS);
    let total = cell(&lsp.report(), "total");
    assert!(lsp.inspect(2, json!({"cell":total}))["refcount"].as_u64() > Some(0));
    lsp.saved(
        "demo/model.lua",
        &ITEMS.replace(
            "local total=p:metric(Item,'total',tq.Number,function(i) return i.a+i.b end)\n",
            "",
        ),
    );
    let report = lsp.rebuild();
    assert!(
        report["attempt"]["deleted_cells"].as_u64() > Some(0),
        "{report}"
    );
    assert!(lsp.inspect(3, json!({"cell":total})).is_null());
}

#[test]
fn c4_fixed_errors_disappear_and_dependents_report_the_original_cause() {
    let broken = ITEMS.replace("return i.a+i.b", "return i.a+i.missing_metric").replace(
        "return {project",
        "local uses=p:metric(Item,'uses',tq.Number,function(i) return i.total*2 end)\nreturn {project",
    );
    let mut lsp = items(&broken);
    let errors = lsp.inspect(2, json!({"namespace":"@error/demo.model"}));
    let text = errors.to_string();
    assert!(text.contains("missing_metric"), "{text}");
    let causes = errors.as_object().unwrap();
    assert!(
        causes.len() >= 2,
        "both the rejected declaration and its dependent must report errors: {errors}"
    );
    let original = causes.values().next().unwrap()[0]["message"]
        .as_str()
        .unwrap()
        .to_owned();
    for candidates in causes.values() {
        for candidate in candidates.as_array().unwrap() {
            assert_eq!(
                candidate["message"], original,
                "dependent changed the original cause"
            );
            assert_eq!(candidate["declared_by"], "demo.model");
        }
    }
    let name = causes.keys().next().unwrap().clone();
    assert_eq!(
        lsp.inspect(4, json!({"namespace":"@error/demo.model","name":name})),
        errors[&name]
    );
    lsp.saved("demo/model.lua", &broken.replace("i.missing_metric", "i.b"));
    lsp.rebuild();
    let errors = lsp.inspect(3, json!({"namespace":"@error/demo.model"}));
    assert!(errors.as_object().is_none_or(|e| e.is_empty()), "{errors}");
}

// ---- C.5, C.6 and D (step 4 API) ----

const PEOPLE: &str = "local tq=require('typeql')\nlocal core=tq.namespace 'core'\ncore.Human=tq.dimension(tq.Number)\ncore.Bot=tq.dimension(tq.Number)\ncore.User=core.Human|core.Bot\ncore.Anyone=core.Human|core.Bot\ncore.name=tq.metric(core.User,tq.String)\ncore.id=tq.metric(core.User,tq.Number,{inverse=true})\n";

#[test]
#[ignore = "step 6"]
fn c5_bases_are_nominal_and_structural_formulas_share_one_cell() {
    let mut lsp = project("people", &[("people.lua", PEOPLE)]);
    lsp.rebuild();
    let core = lsp.inspect(2, json!({"namespace":"core"}));
    let first = |name: &str| core[name][0].clone();
    assert_ne!(
        first("Human")["cell"],
        first("Bot")["cell"],
        "same carrier, distinct bases"
    );
    let (human, bot) = (
        lsp.inspect(3, json!({"cell":first("Human")["cell"]})),
        lsp.inspect(4, json!({"cell":first("Bot")["cell"]})),
    );
    assert_ne!(human["result"]["type_hash"], bot["result"]["type_hash"]);
    assert_eq!(
        first("User")["cell"],
        first("Anyone")["cell"],
        "structural union"
    );
}

#[test]
#[ignore = "step 5"]
fn c6_physical_binding_changes_sql_but_creates_no_logical_cells() {
    let storage = |column: &str| {
        format!("local tq=require('typeql')\nlocal core=tq.namespace 'core'\nlocal Users=tq.table('users',{{{column}=core.id,name=core.name}})\ncore.User:from(Users)\ncore.rows=tq.result('rows',{{{{'name',core.User.name}}}})\n")
    };
    let entry = "require('people')\nrequire('storage')\n";
    let mut lsp = project(
        "main",
        &[
            ("main.lua", entry),
            ("people.lua", PEOPLE),
            ("storage.lua", &storage("user_id")),
        ],
    );
    let before = lsp.run(&["sql", "rows"]);
    assert!(
        before.status.success(),
        "{}",
        String::from_utf8_lossy(&before.stderr)
    );
    let cells = lsp.report()["cells"].clone();
    lsp.saved("storage.lua", &storage("account_id"));
    let after = lsp.run(&["sql", "rows"]);
    let report = lsp.report();
    assert_eq!(report["attempt"]["new_cells"], 0, "{report}");
    assert_eq!(report["cells"], cells);
    assert_ne!(before.stdout, after.stdout);
    assert!(String::from_utf8_lossy(&after.stdout).contains("account_id"));
}

#[test]
#[ignore = "step 4"]
fn d1_assignment_exports_and_unassigned_declarations_stay_local() {
    let a = "local tq=require('typeql')\nlocal core=tq.namespace 'core'\ncore.User=tq.dimension(tq.Number)\ncore.name=tq.metric(core.User,tq.String)\nlocal hidden=tq.metric(core.User,'hidden',tq.String)\nlocal own=core.User.hidden\n";
    let b = "local tq=require('typeql')\nlocal core=tq.namespace 'core'\ntq.use 'core'\nlocal n=core.User.name\nlocal h=core.User.hidden\n";
    let mut lsp = project(
        "main",
        &[
            ("main.lua", "require('a')\nrequire('b')\n"),
            ("a.lua", a),
            ("b.lua", b),
        ],
    );
    let errors = lsp.errors();
    let core = lsp.inspect(2, json!({"namespace":"core"}));
    assert!(core["name"].is_array() && core["User"].is_array(), "{core}");
    assert!(core["hidden"].is_null(), "{core}");
    assert!(
        errors.contains("hidden") && errors.contains("b.lua"),
        "{errors}"
    );
    assert!(
        !errors.contains("a.lua"),
        "a local declaration resolves in its block: {errors}"
    );
}

#[test]
#[ignore = "step 4"]
fn d2_namespaces_span_files_and_files_span_namespaces() {
    let a = "local tq=require('typeql')\nlocal core=tq.namespace 'core'\ncore.User=tq.dimension(tq.Number)\ncore.name=tq.metric(core.User,tq.String)\n";
    let b = "local tq=require('typeql')\nlocal core,finance=tq.namespace 'core',tq.namespace 'finance'\ncore.email=tq.metric(core.User,tq.String)\nfinance.ltv=tq.metric(core.User,tq.Number)\n";
    let mut lsp = project(
        "main",
        &[
            ("main.lua", "require('a')\nrequire('b')\n"),
            ("a.lua", a),
            ("b.lua", b),
        ],
    );
    assert_eq!(lsp.errors(), "[]");
    let core = lsp.inspect(2, json!({"namespace":"core"}));
    let finance = lsp.inspect(3, json!({"namespace":"finance"}));
    for name in ["User", "name", "email"] {
        assert!(core[name].is_array(), "core.{name}: {core}");
    }
    assert!(
        finance["ltv"].is_array() && finance["email"].is_null(),
        "{finance}"
    );
}

const FINANCE: &str = "local tq=require('typeql')\nlocal core,finance=tq.namespace 'core',tq.namespace 'finance'\ncore.User=tq.dimension(tq.Number)\nfinance.ltv=tq.metric(core.User,tq.Number)\nfinance.arpu=tq.metric(core.User,tq.Number)\nfinance.debug_score=tq.metric(core.User,tq.Number)\n";

#[test]
#[ignore = "step 4"]
fn d3_import_views_chains_and_explicit_reexport_without_transitivity() {
    let valid = "local tq=require('typeql')\nlocal U=tq.namespace('core').User\n\
        do tq.use('finance',{only={'ltv'}});local _=U.ltv end\n\
        do tq.use('finance',{hide={'debug_score'}});local _=U.arpu end\n\
        do tq.use('finance',{rename={ltv='lifetime_value'}});local _=U.lifetime_value end\n\
        do tq.use('finance',{prefix='fin_'});local _=U.fin_ltv end\n\
        do tq.use('finance',{suffix='_fin'});local _=U.ltv_fin end\n\
        do tq.use('finance',{map=function(n) return n:upper() end});local _=U.LTV end\n\
        do tq.use(tq.ns('finance'):only{'ltv','arpu'}:suffix'_x');local _=U.arpu_x end\n\
        local core=tq.namespace 'core'\ncore:include(tq.ns('finance'):only{'ltv'}:suffix'_fin')\n\
        do tq.use 'core';local _=U.ltv_fin end\n";
    let invalid = "local tq=require('typeql')\nlocal U=tq.namespace('core').User\n\
        do tq.use('finance',{only={'ltv'}});local _=U.arpu end\n\
        do tq.use('finance',{hide={'debug_score'}});local _=U.debug_score end\n\
        do tq.use('finance',{rename={ltv='lifetime_value'}});local _=U.ltv end\n\
        do tq.use 'reexport';local _=U.ltv end\n";
    let reexport =
        "local tq=require('typeql')\nlocal r=tq.namespace 'reexport'\nr:include(tq.ns('core'))\n";
    let lsp = project(
        "main",
        &[
            (
                "main.lua",
                "require('finance')\nrequire('valid')\nrequire('reexport')\nrequire('invalid')\n",
            ),
            ("finance.lua", FINANCE),
            ("valid.lua", valid),
            ("reexport.lua", reexport),
            ("invalid.lua", invalid),
        ],
    );
    let errors: Vec<Value> = serde_json::from_value(lsp.rebuild()["errors"].clone()).unwrap();
    assert!(
        errors.iter().all(|e| e.to_string().contains("invalid.lua")),
        "{errors:?}"
    );
    // core re-exports ltv_fin from finance; reexport includes core but not finance.
    let lines: Vec<_> = errors.iter().filter_map(|e| e["line"].as_u64()).collect();
    for line in [3, 4, 5, 6] {
        assert!(
            lines.contains(&line),
            "line {line} must not resolve: {errors:?}"
        );
    }
}

#[test]
#[ignore = "step 4"]
fn d4_imports_are_block_scoped_and_functions_see_their_definition_site() {
    let helpers = "local tq=require('typeql')\nlocal M={}\ntq.use('finance',{suffix='_fin'})\nfunction M.value(users) return users.ltv_fin end\nreturn M\n";
    let consumer = "local tq=require('typeql')\nlocal U=tq.namespace('core').User\nlocal helpers=require('helpers')\n\
        local function risky(users) tq.use('finance',{suffix='_fin'});return users.ltv_fin end\n\
        local function plain(users) return users.ltv_fin end\n\
        local ok=helpers.value(U)\nreturn {risky(U),plain(U),ok}\n";
    let mut lsp = project(
        "main",
        &[
            ("main.lua", "require('finance')\nrequire('consumer')\n"),
            ("finance.lua", FINANCE),
            ("helpers.lua", helpers),
            ("consumer.lua", consumer),
        ],
    );
    let errors: Vec<Value> = serde_json::from_value(lsp.rebuild()["errors"].clone()).unwrap();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(
        errors[0]["line"],
        line_of(consumer, "local function plain") + 1
    );
    let (line, character) = at(helpers, "ltv_fin");
    assert_eq!(
        lsp.definition(2, "helpers.lua", line, character),
        Some(line_of(FINANCE, "finance.ltv"))
    );
}

#[test]
#[ignore = "step 4"]
fn d5_selection_specificity_conflicts_and_locals_over_imports() {
    let names = "local tq=require('typeql')\nlocal core=tq.namespace 'core'\ncore.Email=tq.dimension(tq.Number)\ncore.BotUser=tq.dimension(tq.Number)\ncore.User=core.Email|core.BotUser\ncore.name=tq.metric(core.User,tq.String)\nlocal bots=tq.namespace 'bots'\nbots.name=tq.metric(core.BotUser,tq.String)\nlocal other=tq.namespace 'other'\nother.name=tq.metric(core.User,tq.String)\n";
    let consumer = "local tq=require('typeql')\nlocal core=tq.namespace 'core'\ntq.use 'core'\ntq.use 'bots'\n\
        local b=core.BotUser.name\nlocal u=core.User.name\nlocal e=(core.Email|core.BotUser).name\n\
        do local own=tq.metric(core.User,'name',tq.String);local l=core.User.name end\n\
        do tq.use 'core';tq.use 'other';local c=core.User.name end\n";
    let mut lsp = project(
        "main",
        &[
            ("main.lua", "require('names')\nrequire('consumer')\n"),
            ("names.lua", names),
            ("consumer.lua", consumer),
        ],
    );
    let errors = lsp.errors();
    let mut pick = |id, needle: &str| {
        let (line, character) = at(consumer, needle);
        lsp.definition(id, "consumer.lua", line, character + needle.len() - 4)
    };
    let (core_name, bot_name) = (line_of(names, "core.name="), line_of(names, "bots.name="));
    assert_eq!(
        pick(2, "core.BotUser.name"),
        Some(bot_name),
        "narrower domain wins"
    );
    assert_eq!(
        pick(3, "u=core.User.name"),
        Some(core_name),
        "full before partial"
    );
    assert_eq!(pick(4, "core.BotUser).name"), Some(core_name));
    assert_eq!(
        pick(5, "l=core.User.name"),
        Some(line_of(consumer, "local own")),
        "local over import"
    );
    assert!(
        errors.contains("conflict") && errors.contains("names.lua"),
        "{errors}"
    );
}

#[test]
#[ignore = "step 4"]
fn d6_a_new_metric_in_an_imported_namespace_reselects_without_running_consumers() {
    let base = "local tq=require('typeql')\nlocal core=tq.namespace 'core'\ncore.Human=tq.dimension(tq.Number)\ncore.Bot=tq.dimension(tq.Number)\ncore.User=core.Human|core.Bot\ncore.name=tq.metric(core.User,tq.String)\n";
    let consumer = "local tq=require('typeql')\nlocal core=tq.namespace 'core'\ntq.use 'core'\ntq.use 'bots'\nlocal n=core.Bot.name\n";
    // `bots` starts without `name`; the consumer already looked the key up there.
    let base =
        format!("{base}local bots=tq.namespace 'bots'\nbots.tag=tq.metric(core.Bot,tq.String)\n");
    let base = base.as_str();
    let mut lsp = project(
        "main",
        &[
            ("main.lua", "require('base')\nrequire('consumer')\n"),
            ("base.lua", base),
            ("consumer.lua", consumer),
        ],
    );
    lsp.rebuild();
    let (line, character) = at(consumer, "name\n");
    assert_eq!(
        lsp.definition(2, "consumer.lua", line, character),
        Some(line_of(base, "core.name"))
    );
    // A narrower `name` appears in another imported namespace, from a new module.
    lsp.saved("extra.lua", "local tq=require('typeql')\nlocal core=tq.namespace 'core'\nlocal bots=tq.namespace 'bots'\nbots.name=tq.metric(core.Bot,tq.String)\n");
    lsp.saved(
        "main.lua",
        "require('base')\nrequire('extra')\nrequire('consumer')\n",
    );
    let report = lsp.rebuild();
    let modules = report["attempt"]["modules"].to_string();
    assert!(
        !modules.contains("consumer"),
        "consumer module was executed: {report}"
    );
    assert_eq!(
        lsp.definition(3, "consumer.lua", line, character),
        Some(3),
        "reselected to extra.lua"
    );
}

#[test]
#[ignore = "step 4"]
fn d7_hover_and_execution_choose_the_same_candidate_in_examples() {
    let sdk = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap();
    let mut files = Vec::new();
    let mut stack = vec![sdk.join("examples")];
    while let Some(directory) = stack.pop() {
        for entry in fs::read_dir(directory).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "lua") {
                let relative = path
                    .strip_prefix(sdk.join("examples"))
                    .unwrap()
                    .to_string_lossy()
                    .into_owned();
                files.push((relative, fs::read_to_string(&path).unwrap()));
            }
        }
    }
    let borrowed: Vec<_> = files
        .iter()
        .map(|(p, s)| (p.as_str(), s.as_str()))
        .collect();
    let mut lsp = project("project", &borrowed);
    assert_eq!(lsp.errors(), "[]");
    let mut id = 2;
    for (path, source) in &files {
        for (line, text) in source.lines().enumerate() {
            for (index, _) in text.match_indices('.') {
                let character = index + 1;
                if !text[character..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
                    continue;
                }
                let executed = lsp.inspect(
                    id,
                    json!({"access":{"path":path,"line":line,"character":character}}),
                );
                id += 1;
                if executed.is_null() {
                    continue; // not a model access (plain Lua table field)
                }
                let hovered = lsp.definition(id, path, line, character);
                id += 1;
                assert_eq!(
                    hovered,
                    executed["location"]["line"].as_u64().map(|l| l - 1),
                    "{path}:{}:{character}",
                    line + 1
                );
            }
        }
    }
}
