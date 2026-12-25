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
    let mut project = Project::new();
    project.write("fam.lua", Some(FAMILIES));
    project.write("hist.lua", Some(HISTORY));
    project.write("project.lua", Some(VIEW));
    for i in 0..READERS {
        project.write(
            &format!("c{i:02}.lua"),
            Some(&format!(
                "local h=tq.use('h'); local a=h.cur({i})\ntq.namespace('c{i:02}').get=function(x) return a+x end"
            )),
        );
        project.write(
            &format!("d{i:02}.lua"),
            Some(&format!("local a=tq.use('c{i:02}').get({i}); return tq.Unit")),
        );
    }
    project.write("leaf.lua", Some(&leaf(1000)));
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
    // The restored provider itself waits for a closure. Its exports are
    // withdrawn only for that wait: none of its 48 other readers runs.
    assert_eq!(
        report["attempt"]["modules"],
        json!(["leaf", "hist", "fam", "hist", "leaf"]),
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

#[test]
fn a_second_missing_closure_restores_the_remaining_saved_providers() {
    const PROVIDERS: usize = 8;
    let consumer = |argument: u32| {
        let mut source = String::from("local s=0\n");
        for i in 0..PROVIDERS {
            source += &format!("s=s+tq.use('p{i}').f({argument})\n");
        }
        source + "return tq.Unit\n"
    };
    let mut project = Project::new();
    for i in 0..PROVIDERS {
        project.write(
            &format!("p{i}.lua"),
            Some(&format!("tq.namespace('p{i}').f=function(x) return x+{i} end")),
        );
    }
    for j in 0..10 {
        project.write(&format!("user{j}.lua"), Some(&consumer(j)));
    }
    assert_eq!(project.model().rebuild(|| false).unwrap()["errors"], json!([]));
    project.restart();
    project.write("user0.lua", Some(&consumer(100)));
    let (report, runs) = rebuilt(&mut project);
    assert_eq!(report["errors"], json!([]), "{report}");
    // Without the batch the module would start once per provider.
    assert_eq!(runs["user0"], 3, "{report}");
    assert_eq!(runs.len(), PROVIDERS + 1, "{report}");
    assert!(runs.iter().all(|(module, count)| module == "user0" || *count == 1), "{report}");
}
