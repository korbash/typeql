//! Module executions after the Lua process restarted: an unchanged provider
//! is executed again only to recreate the closures a new call needs.
use super::*;

const FAMILIES: &str = "tq.namespace('h').families=function(f) return f(1) end\n";
// The function argument cannot be memoized, so every execution of this
// provider needs the closure of the module above.
const HISTORY: &str = "
local h=tq.namespace('h')
tq.use(h)
local function family(x) return x+1 end
local v=h.families(family)
h.cur=function(x) return x+v end
";
const VIEW: &str = "
local h=tq.use('h')
local view=tq.Unit:with_namespace(tq.file_namespace('output'))
view.answer=h.cur(40)
return view
";
const READERS: usize = 24;

fn leaf(argument: u32) -> String {
    format!("local h=tq.use('h'); local a=h.cur({argument}); return tq.Unit")
}

/// A provider, a wide layer of readers and a second layer calling the first.
fn history_project() -> Project {
    layered_project(&[], |i| format!("h.cur({i})"))
}

/// The same layers. Each reader of the first keeps the value of `value(i)`;
/// `files` are added to the project or replace its files.
fn layered_project(files: &[(&str, &str)], value: impl Fn(usize) -> String) -> Project {
    let mut project = Project::new();
    project.write("fam.lua", Some(FAMILIES));
    project.write("hist.lua", Some(HISTORY));
    project.write("project.lua", Some(VIEW));
    for i in 0..READERS {
        project.write(
            &format!("c{i:02}.lua"),
            Some(&format!(
                "local h=tq.use('h'); local a={}\ntq.namespace('c{i:02}').get=function(x) return a+x end",
                value(i)
            )),
        );
        project.write(
            &format!("d{i:02}.lua"),
            Some(&format!("local a=tq.use('c{i:02}').get({i}); return tq.Unit")),
        );
    }
    project.write("leaf.lua", Some(&leaf(1000)));
    for (path, source) in files {
        project.write(path, Some(source));
    }
    assert_eq!(project.model().rebuild(|| false).unwrap()["errors"], json!([]));
    project
}

fn rebuilt(project: &mut Project) -> (Value, BTreeMap<String, usize>) {
    let report = project.model().rebuild(|| false).unwrap();
    let mut runs = BTreeMap::new();
    for module in report["attempt"]["modules"].as_array().unwrap() {
        *runs.entry(module.as_str().unwrap().to_owned()).or_default() += 1;
    }
    (report, runs)
}

fn assert_matches_cold(warm: &mut Project, description: &str) {
    let mut cold = Project::new();
    copy_review_tree(&warm.root, &cold.root);
    assert_same_builds(warm, &mut cold, description);
}

const APPLY: &str = "h.apply=function(f) return f(v) end\n";
const PROFILES: &str = "tq.namespace('p').owner=function(f) return f(2) end\n";
// The top level runs unmemoized functions of two providers. Nothing reads
// the dimension and its metric: only the names of this module keep them.
const STATES: &str = "
local h=tq.use('h')
local s=tq.namespace('s')
tq.set_default_namespace(s)
tq.use(s)
local function id(x) return x end
local a=h.apply(id)
local b=tq.use('p').owner(id)
s.State=tq.dimension{key=tq.Integer}
s.State:declare('number', tq.Number)
s.State.twice=s.State.number*2
s.get=function(x) return x+a+b end
";
const OTHER: &str = "
local function id(x) return x end
local v=tq.use('h').apply(id)
tq.namespace('q').f=function(x) return x+v end
";

fn chain_leaf(function: &str, argument: u32) -> String {
    let (namespace, name) = function.split_once('.').unwrap();
    format!("local a=tq.use('{namespace}').{name}({argument}); return tq.Unit")
}

/// The cell and name rows written by the attempt.
fn semantic_writes(report: &Value) -> BTreeMap<String, Value> {
    let tables = report["attempt"]["write_tables"].as_object().unwrap();
    let rows = tables
        .iter()
        .filter(|(table, _)| table.starts_with("cells") || table.starts_with("names"));
    rows.map(|(table, count)| (table.clone(), count.clone())).collect()
}

#[test]
fn a_restored_chain_executes_each_unchanged_provider_once() {
    let mut project = Project::new();
    project.write("fam.lua", Some(FAMILIES));
    project.write("hist.lua", Some(&(HISTORY.to_owned() + APPLY)));
    project.write("prof.lua", Some(PROFILES));
    project.write("states.lua", Some(STATES));
    project.write("q.lua", Some(OTHER));
    project.write("project.lua", Some("return tq.Unit"));
    project.write("leaf.lua", Some(&chain_leaf("s.get", 1)));
    assert_eq!(project.model().rebuild(|| false).unwrap()["errors"], json!([]));
    project.write("leaf.lua", Some(&chain_leaf("s.get", 2)));
    let (live, _) = rebuilt(&mut project);
    assert_eq!(live["attempt"]["modules"], json!(["leaf"]), "live process");

    project.restart();
    project.write("leaf.lua", Some(&chain_leaf("s.get", 3)));
    let (report, _) = rebuilt(&mut project);
    eprintln!("live edit: {}\nedit after restart: {}", live["attempt"], report["attempt"]);
    assert_eq!(report["errors"], json!([]), "{report}");
    // The saved execution of states ran functions of hist and prof, the one
    // of hist a function of fam. Each closure is there when its caller starts.
    assert_eq!(
        report["attempt"]["modules"],
        json!(["leaf", "fam", "hist", "prof", "states", "leaf"]),
        "{report}"
    );
    // Recreating closures declares what is already saved: the attempt
    // writes the cells and names of the edit alone.
    assert_eq!(semantic_writes(&report), semantic_writes(&live), "{}", report["attempt"]);
    assert_matches_cold(&mut project, "leaf edit, chain of restored providers");

    // The process holds the closure of hist now. Another provider that ran
    // its function is restored without it.
    project.write("leaf.lua", Some(&chain_leaf("q.f", 1)));
    let (report, _) = rebuilt(&mut project);
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(report["attempt"]["modules"], json!(["leaf", "q", "leaf"]), "{report}");
    assert_matches_cold(&mut project, "provider restored beside a live closure");
}

#[test]
fn a_provider_waiting_for_its_own_closure_keeps_its_untouched_readers() {
    let mut project = history_project();
    project.write("leaf.lua", Some(&leaf(1001)));
    let (report, _) = rebuilt(&mut project);
    assert_eq!(report["attempt"]["modules"], json!(["leaf"]), "live process");

    project.restart();
    project.write("leaf.lua", Some(&leaf(1002)));
    let (report, _) = rebuilt(&mut project);
    assert_eq!(report["errors"], json!([]), "{report}");
    // The restored provider ran a function of fam in its saved execution:
    // that closure is recreated first. None of its 48 other readers runs.
    assert_eq!(
        report["attempt"]["modules"],
        json!(["leaf", "fam", "hist", "leaf"]),
        "{report}"
    );
    assert_eq!(report["attempt"]["new_cells"], 0, "{}", report["attempt"]);
    assert_matches_cold(&mut project, "leaf edit after restart");
}

#[test]
fn readers_start_after_their_waiting_provider() {
    let mut project = history_project();
    project.restart();
    project.write("hist.lua", Some(&HISTORY.replace("x+v", "x+v+1")));
    let (report, runs) = rebuilt(&mut project);
    assert_eq!(report["errors"], json!([]), "{report}");
    // The edited provider waits for the closure of fam. Its readers and
    // their callers start once, after it has published the new function.
    assert_eq!(runs["hist"], 2, "{report}");
    assert_eq!(runs["fam"], 1, "{report}");
    for (module, count) in &runs {
        if module != "hist" {
            assert_eq!(*count, 1, "{module}: {report}");
        }
    }
    assert_eq!(runs.len(), 2 * READERS + 4, "{report}");
    assert_matches_cold(&mut project, "changed function after restart");
}

#[test]
fn a_restored_provider_that_withdraws_its_function_reruns_the_readers() {
    let mut project = history_project();
    project.restart();
    // The provider still waits for fam first. Its final exports decide.
    project.write("hist.lua", Some(&HISTORY.replace("h.cur=", "h.current=")));
    let (report, runs) = rebuilt(&mut project);
    let errors = report["errors"].as_array().unwrap();
    // The first layer, the leaf and the view lose the function. The second
    // layer loses the functions of the first.
    assert_eq!(errors.len(), 2 * READERS + 2, "{report}");
    assert!(
        errors.iter().all(|error| error["message"]
            .as_str()
            .is_some_and(|message| message.starts_with("no exported Lua function "))),
        "{report}"
    );
    for i in 0..READERS {
        assert!(runs.contains_key(&format!("c{i:02}")), "{report}");
    }
    assert_matches_cold(&mut project, "withdrawn function after restart");

    project.restart();
    project.write("hist.lua", Some(HISTORY));
    let (report, runs) = rebuilt(&mut project);
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(runs.len(), 2 * READERS + 4, "{report}");
    assert_matches_cold(&mut project, "function published again");
}

const PROVIDERS: usize = 8;

/// A function argument is never memoized: every execution of this module
/// needs the closures of its first `providers` providers.
fn consumer(providers: usize, result: u32) -> String {
    let mut source = String::from("local function one() return 1 end\nlocal s=0\n");
    for i in 0..providers {
        source += &format!("s=s+tq.use('p{i}').f(one)\n");
    }
    source + &format!("local r={result}\nreturn tq.Unit\n")
}

fn provider(i: usize, add: usize) -> String {
    format!("tq.namespace('p{i}').f=function(g) return g()+{add} end")
}

fn providers_project() -> Project {
    let mut project = Project::new();
    for i in 0..PROVIDERS {
        project.write(&format!("p{i}.lua"), Some(&provider(i, i)));
    }
    project.write("user.lua", Some(&consumer(PROVIDERS, 0)));
    project.write("project.lua", Some("return tq.Unit"));
    assert_eq!(project.model().rebuild(|| false).unwrap()["errors"], json!([]));
    project
}

#[test]
fn a_missing_closure_restores_the_closures_of_the_saved_execution() {
    let mut project = providers_project();
    project.restart();
    // The unchanged consumer starts again for the new function of p0.
    project.write("p0.lua", Some(&provider(0, 100)));
    let (report, runs) = rebuilt(&mut project);
    assert_eq!(report["errors"], json!([]), "{report}");
    // Its saved execution ran a function of every provider: it stops at the
    // first missing closure and starts once more with all of them.
    assert_eq!(runs["user"], 2, "{report}");
    assert_eq!(runs.len(), PROVIDERS + 1, "{report}");
    assert!(runs.iter().all(|(module, count)| module == "user" || *count == 1), "{report}");
    assert_matches_cold(&mut project, "saved providers restored together");
}

#[test]
fn an_edited_module_restores_only_the_providers_it_calls() {
    let mut project = providers_project();
    project.restart();
    // The saved execution called eight providers. The new source calls two.
    project.write("user.lua", Some(&consumer(2, 1)));
    let (report, runs) = rebuilt(&mut project);
    assert_eq!(report["errors"], json!([]), "{report}");
    let expected = [("p0", 1), ("p1", 1), ("user", 3)].map(|(module, count)| (module.to_owned(), count));
    assert_eq!(runs, BTreeMap::from(expected), "{report}");
    assert_matches_cold(&mut project, "fewer providers after an edit");

    // Every call of an edited module asks for its own closure.
    project.restart();
    project.write("user.lua", Some(&consumer(PROVIDERS, 2)));
    let (report, runs) = rebuilt(&mut project);
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(runs.len(), PROVIDERS + 1, "{report}");
    assert!(runs.iter().all(|(module, count)| module == "user" || *count == 1), "{report}");
    assert_matches_cold(&mut project, "all providers after an edit");
}

fn assert_unresolved(report: &Value, expected: usize) {
    let errors = report["errors"].as_array().unwrap();
    let unresolved = errors.iter().filter(|error| {
        error["message"]
            .as_str()
            .is_some_and(|message| message.starts_with("no exported Lua function "))
    });
    assert_eq!(unresolved.count(), expected, "{report}");
}

const SHARED: &str = "tq.namespace('g').x=function(x) return x end\n";

#[test]
fn readers_of_a_provider_that_never_publishes_start_once() {
    let work = WorkCounters::default();
    let _counts = work.enter();
    let mut project = layered_project(&[("g.lua", SHARED)], |i| {
        format!("tq.use('g').x({i})+h.cur({i})")
    });
    // The new function of g starts the first layer, while its other
    // provider stops at a function that nobody publishes.
    project.write("g.lua", Some(&SHARED.replace("return x", "return x+1")));
    project.write("hist.lua", Some(&HISTORY.replace("h.families(", "h.familiez(")));
    let holds = work.count(WorkKind::ModuleHolds);
    let (report, runs) = rebuilt(&mut project);
    let holds = work.count(WorkKind::ModuleHolds) - holds;
    let executions = &report["attempt"]["modules_executed"];
    eprintln!("misspelled call: readers={READERS} holds={holds} executions={executions}");
    // A module is parked behind a pending provider once: the first layer,
    // the leaf and the view behind the misspelled one, the second layer
    // behind the first.
    assert!(holds as usize <= runs.len(), "{holds} holds: {report}");
    // The provider, both layers, the leaf and the view.
    assert_eq!(report["errors"].as_array().unwrap().len(), 2 * READERS + 3, "{report}");
    assert_unresolved(&report, 2 * READERS + 3);
    assert_eq!(runs.len(), 2 * READERS + 4, "{report}");
    assert!(runs.values().all(|count| *count == 1), "{report}");
    assert_matches_cold(&mut project, "provider with a misspelled call");
}

fn assert_runs_once_except_twice(runs: &BTreeMap<String, usize>, twice: &str, report: &Value) {
    for (module, count) in runs {
        assert_eq!(*count, if module == twice { 2 } else { 1 }, "{module}: {report}");
    }
}

#[test]
fn a_restored_provider_that_fails_after_its_wait_reruns_the_readers_once() {
    const CHECK: &str = "tq.namespace('x').check=function(f) return f(1) end\n";
    let history = HISTORY.replace("h.cur=", "local w=tq.use('x').check(family)\nh.cur=");
    let mut project = layered_project(&[("x.lua", CHECK), ("hist.lua", &history)], |i| {
        format!("h.cur({i})")
    });
    project.restart();
    project.write("leaf.lua", Some(&leaf(1001)));
    project.write("x.lua", Some(&CHECK.replace("return f(1)", "error('boom')")));
    let (report, runs) = rebuilt(&mut project);
    // The provider starts for the new function of x, waits for the closure
    // of fam and then fails in that function. Both layers, the leaf and
    // the view lose its function.
    let errors = report["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 2 * READERS + 3, "{report}");
    assert_unresolved(&report, 2 * READERS + 2);
    assert!(errors.iter().any(|error| error["message"].as_str().unwrap().contains("boom")), "{report}");
    assert_eq!(runs.len(), 2 * READERS + 5, "{report}");
    assert_runs_once_except_twice(&runs, "hist", &report);
    assert_matches_cold(&mut project, "restored provider failed");
}

#[test]
fn readers_of_a_restored_provider_s_metric_are_not_executed() {
    let history = HISTORY.replace("tq.use(h)", "tq.set_default_namespace(h)\ntq.use(h)")
        + "h.Deal=tq.dimension{key=tq.Integer}\nh.Deal:declare('amount', tq.Number)\nh.Deal.double=h.Deal.amount*2\n";
    let mut project = Project::new();
    project.write("fam.lua", Some(FAMILIES));
    project.write("hist.lua", Some(&history));
    for i in 0..8 {
        project.write(
            &format!("m{i}.lua"),
            Some(&format!(
                "local h=tq.use('h')\nlocal out=tq.file_namespace('out')\nh.Deal:with_namespace(out).more=h.Deal.double+{i}\nreturn h.Deal:with_namespace(out)\n"
            )),
        );
    }
    project.write("project.lua", Some("local h=tq.use('h')\nreturn h.Deal:with_namespace(h)\n"));
    project.write("leaf.lua", Some(&leaf(1000)));
    assert_eq!(project.model().rebuild(|| false).unwrap()["errors"], json!([]));
    project.restart();
    project.write("leaf.lua", Some(&leaf(1001)));
    let (report, _) = rebuilt(&mut project);
    assert_eq!(report["errors"], json!([]), "{report}");
    // The provider declares its dimension, metric and function again:
    // none of their readers runs.
    assert_eq!(
        report["attempt"]["modules"],
        json!(["leaf", "fam", "hist", "leaf"]),
        "{report}"
    );
    assert_eq!(report["attempt"]["new_cells"], 0, "{}", report["attempt"]);
    assert_matches_cold(&mut project, "leaf edit, provider with a metric");
}

#[test]
fn a_removed_saved_provider_does_not_keep_the_parked_readers() {
    const REMOVED: &str = "tq.namespace('p').f=function(x) return x end\n";
    let mut project = layered_project(&[("p.lua", REMOVED)], |i| {
        format!("tq.use('p').f({i})+h.cur({i})")
    });
    project.restart();
    project.write("p.lua", None);
    project.write("hist.lua", Some(&HISTORY.replace("x+v", "x+v+1")));
    let (report, mut runs) = rebuilt(&mut project);
    // The first layer starts for the removed function and is parked until
    // the edited provider, which waits for the closure of fam, has published.
    assert_eq!(report["errors"].as_array().unwrap().len(), 2 * READERS, "{report}");
    assert_unresolved(&report, 2 * READERS);
    runs.remove("p");
    assert_eq!(runs.len(), 2 * READERS + 4, "{report}");
    assert_runs_once_except_twice(&runs, "hist", &report);
    assert_matches_cold(&mut project, "removed provider after restart");
}

#[test]
fn a_function_published_by_another_module_wakes_its_caller_after_a_restart() {
    let caller = |argument: u32| format!("local a=tq.use('ns2').g({argument}); return tq.Unit");
    let mut project = Project::new();
    project.write("fam.lua", Some(FAMILIES));
    project.write("hist.lua", Some(HISTORY));
    project.write("alias.lua", Some("tq.namespace('ns2').g=tq.use('h').cur\n"));
    project.write("project.lua", Some(VIEW));
    project.write("leaf.lua", Some(&caller(1000)));
    assert_eq!(project.model().rebuild(|| false).unwrap()["errors"], json!([]));
    project.restart();
    project.write("leaf.lua", Some(&caller(1001)));
    let (report, runs) = rebuilt(&mut project);
    // The closure belongs to hist, the awaited address to alias.
    assert_eq!(report["errors"], json!([]), "{report}");
    assert!(!runs.contains_key("alias"), "{report}");
    assert_matches_cold(&mut project, "leaf edit, function published under another name");
}
