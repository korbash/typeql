use super::*;
use crate::saved::{SavedReply, SavedRequest};
use std::{collections::BTreeMap, fs};
use typeql_core::interrupt::{WorkCounters, WorkKind};
use typeql_core::read_model::{DisplayRequest, DisplayTarget, ExplorerRequest};

mod automatic_storage;
mod cost_selection;
mod handle_lifetime;
mod history;
mod projections;
mod quick_evaluation;
mod restored_providers;
mod returned_views;
mod revision_consistency;

struct Project {
    root: PathBuf,
    model: Option<Arc<ModelBuilder>>,
    watch: bool,
}

impl Project {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("typeql-calls-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let library = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        fs::write(
            root.join("typeql.json"),
            json!({"library":library}).to_string(),
        )
        .unwrap();
        Self { root, model: None, watch: false }
    }

    fn write(&self, path: &str, body: Option<&str>) {
        let path = self.root.join(path);
        match body {
            Some(body) => {
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(&path, body).unwrap();
            }
            None if path.exists() => fs::remove_file(&path).unwrap(),
            None => {}
        }
        if let Some(model) = &self.model {
            model.did_save(&path).unwrap();
        }
    }

    fn model(&mut self) -> &ModelBuilder {
        self.model.get_or_insert_with(|| {
            ModelBuilder::owned_with_watcher(Workspace::load(&self.root).unwrap(), self.watch).unwrap()
        })
    }

    fn observation(&mut self) -> (Vec<String>, Value) {
        let root = crate::platform::normalized(&self.root);
        let target = DisplayTarget::File {
            path: format!("{root}/project.lua"),
        };
        let model = self.model();
        let normalize = |value: &Value| value.to_string().replace(&root, "ROOT");
        let SavedReply::Checked(errors) =
            model.execute_saved(SavedRequest::Check, || false).unwrap()
        else {
            panic!("expected check diagnostics");
        };
        let mut errors = errors
            .as_array()
            .unwrap()
            .iter()
            .map(normalize)
            .collect::<Vec<_>>();
        errors.sort();
        let request = DisplayRequest {
            max_lag: None,
            selector: target,
            scope: None,
        };
        let sql = match model.execute_saved(
            SavedRequest::Explorer(Box::new(ExplorerRequest::Compile(request))),
            || false,
        ) {
            Ok(SavedReply::Explorer(mut result)) => {
                // Cold and incremental projects have independent revision counters.
                // Verify each stamp locally before comparing the entire projection.
                let revision = model.host.published().unwrap().revision().unwrap();
                let version = result.as_object_mut().unwrap().remove("version");
                assert_eq!(version, Some(json!(revision)));
                normalize(&result)
            }
            Err(error) => normalize(&json!({
                "reason": format!("{:?}", error.reason),
                "message": error.message,
                "data": error.data,
            })),
            Ok(_) => panic!("expected compiled SQL"),
        };
        (errors, serde_json::from_str(&sql).unwrap())
    }

    fn saved_names(&mut self) -> BTreeSet<String> {
        let root = crate::platform::normalized(&self.root);
        let report = self.model().rebuild(|| false).unwrap();
        report["names"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row[0]["kind"] != "diagnostic")
            .map(|row| row.to_string().replace(&root, "ROOT"))
            .collect()
    }

    fn restart(&mut self) {
        if let Some(model) = self.model.take() {
            model.shutdown();
        }
    }
}

#[derive(serde::Deserialize)]
#[serde(untagged)]
enum ReviewEdit {
    Source(Option<String>),
    Rename { #[serde(rename = "move")] destination: String },
    Touch { touch: bool },
    SameMtime { same_mtime: String },
}

#[derive(serde::Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum ReviewOperation {
    Move { source: String, target: String },
    Remove { path: String },
    Directory { path: String },
    Write { path: String, source: String },
    Touch { path: String, fixed: bool },
    Symlink { path: String, target: String },
    SwapContents { first: String, second: String },
}

#[derive(serde::Deserialize)]
struct ReviewStep {
    #[serde(default, rename = "__nocheck__")]
    coalesce: bool,
    #[serde(default, rename = "__ops__")]
    operations: Vec<ReviewOperation>,
    #[serde(default, rename = "__restart__")]
    restart: bool,
    #[serde(flatten)]
    edits: BTreeMap<String, ReviewEdit>,
}

fn assert_review_state(warm: &mut Project, saved: &BTreeMap<&str, String>, description: &str) -> (Vec<String>, Value) {
    let mut cold = Project::new();
    for (path, source) in saved.iter().rev() {
        cold.write(path, Some(source));
    }
    assert_same_builds(warm, &mut cold, description)
}

fn assert_same_builds(warm: &mut Project, cold: &mut Project, description: &str) -> (Vec<String>, Value) {
    let observed = warm.observation();
    assert_eq!(observed, cold.observation(), "{description}: diagnostics and SQL");
    let warm_names = warm.saved_names();
    let cold_names = cold.saved_names();
    assert!(
        warm_names == cold_names,
        "{description}: extra names {:?}, missing names {:?}",
        warm_names.difference(&cold_names).take(4).collect::<Vec<_>>(),
        cold_names.difference(&warm_names).take(4).collect::<Vec<_>>(),
    );
    observed
}

fn compare_review_group(prefixes: &[&str]) {
    let fixture = include_str!("../../../spec/fixtures/callable-rebuild-sequences.json");
    let cases: BTreeMap<String, Vec<ReviewStep>> = serde_json::from_str(fixture).unwrap();
    for (case, steps) in &cases {
        if !prefixes.iter().any(|prefix| case.starts_with(prefix)) {
            continue;
        }
        let mut warm = Project::new();
        let mut saved = BTreeMap::new();
        let mut order_observation = None;
        for (index, step) in steps.iter().enumerate() {
            for (file, edit) in &step.edits {
                match edit {
                    ReviewEdit::Source(source) => {
                        warm.write(file, source.as_deref());
                        if let Some(source) = source {
                            saved.insert(file.as_str(), source.clone());
                        } else {
                            saved.remove(file.as_str());
                        }
                    }
                    ReviewEdit::Rename { destination } => {
                        let destination_path = warm.root.join(destination);
                        fs::create_dir_all(destination_path.parent().unwrap()).unwrap();
                        fs::rename(warm.root.join(file), destination_path).unwrap();
                        let source = saved.remove(file.as_str()).unwrap();
                        saved.insert(destination.as_str(), source);
                    }
                    ReviewEdit::Touch { touch } => {
                        assert!(*touch);
                        warm.write(file, Some(&saved[file.as_str()]));
                    }
                    ReviewEdit::SameMtime { .. } => unreachable!("round 3 fixture only"),
                }
            }
            if step.coalesce {
                continue;
            }
            let description = format!("{case}, saved state {index}");
            let observed = assert_review_state(&mut warm, &saved, &description);
            if case.starts_with("order_") && index < 3 {
                if let Some(previous) = &order_observation {
                    assert_eq!(&observed, previous, "{description}: provider file order");
                } else {
                    order_observation = Some(observed);
                }
            }
            if index == 1 {
                warm.restart();
                assert_review_state(&mut warm, &saved, &format!("{description} after restart"));
            }
        }
    }
}

#[cfg(unix)]
fn apply_review_operation(project: &Project, operation: &ReviewOperation) {
    let path = |name| project.root.join(name);
    match operation {
        ReviewOperation::Move { source, target } => {
            fs::rename(path(source), path(target)).unwrap();
        }
        ReviewOperation::Remove { path: entry } => {
            let entry = path(entry);
            if fs::symlink_metadata(&entry).unwrap().is_dir() {
                fs::remove_dir_all(entry).unwrap();
            } else {
                fs::remove_file(entry).unwrap();
            }
        }
        ReviewOperation::Directory { path: directory } => {
            fs::create_dir_all(path(directory)).unwrap();
        }
        ReviewOperation::Write { path: file, source } => {
            let file = path(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, source).unwrap();
        }
        ReviewOperation::Touch { path: file, fixed } => {
            let modified = if *fixed {
                std::time::UNIX_EPOCH + std::time::Duration::from_secs(978_307_200)
            } else {
                std::time::SystemTime::now()
            };
            fs::File::open(path(file)).unwrap().set_modified(modified).unwrap();
        }
        ReviewOperation::Symlink { path: link, target } => {
            let link = path(link);
            std::os::unix::fs::symlink(path(target), &link).unwrap();
            if let Some(model) = &project.model {
                model.did_save(&link).unwrap();
            }
        }
        ReviewOperation::SwapContents { first, second } => {
            let (first, second) = (path(first), path(second));
            let before = fs::read(&first).unwrap();
            fs::write(&first, fs::read(&second).unwrap()).unwrap();
            fs::write(&second, before).unwrap();
        }
    }
}

#[cfg(unix)]
fn copy_review_tree(source: &Path, target: &Path) {
    for entry in fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        if entry.file_name() == ".typeql" || entry.file_name() == "typeql.json" {
            continue;
        }
        let destination = target.join(entry.file_name());
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            fs::create_dir(&destination).unwrap();
            copy_review_tree(&entry.path(), &destination);
        } else if kind.is_symlink() {
            std::os::unix::fs::symlink(fs::read_link(entry.path()).unwrap(), destination).unwrap();
        } else {
            fs::copy(entry.path(), destination).unwrap();
        }
    }
}

#[cfg(unix)]
fn compare_round3_group(prefixes: &[&str]) {
    let fixture = include_str!("../../../spec/fixtures/callable-rebuild-round3.json");
    let cases: BTreeMap<String, Vec<ReviewStep>> = serde_json::from_str(fixture).unwrap();
    for (case, steps) in &cases {
        if !prefixes.iter().any(|prefix| case.starts_with(prefix)) {
            continue;
        }
        let mut warm = Project::new();
        warm.watch = case.starts_with("c10") || case.starts_with("c12");
        let compare = |warm: &mut Project, label: &str| {
            let mut cold = Project::new();
            copy_review_tree(&warm.root, &cold.root);
            assert_same_builds(warm, &mut cold, &format!("{case}, {label}"));
        };
        for (index, step) in steps.iter().enumerate() {
            for operation in &step.operations {
                apply_review_operation(&warm, operation);
            }
            for (file, edit) in &step.edits {
                let path = warm.root.join(file);
                match edit {
                    ReviewEdit::Source(source) => warm.write(file, source.as_deref()),
                    ReviewEdit::Rename { destination } => {
                        let destination = warm.root.join(destination);
                        fs::create_dir_all(destination.parent().unwrap()).unwrap();
                        fs::rename(path, destination).unwrap();
                    }
                    ReviewEdit::SameMtime { same_mtime } => {
                        let time = fs::metadata(&path).unwrap().modified().unwrap();
                        fs::write(&path, same_mtime).unwrap();
                        fs::File::open(path).unwrap().set_modified(time).unwrap();
                    }
                    ReviewEdit::Touch { .. } => unreachable!("use a typed touch operation"),
                }
            }
            if step.restart {
                warm.restart();
            }
            if !step.coalesce {
                compare(&mut warm, &format!("saved state {}", index + 1));
            }
        }
        warm.restart();
        compare(&mut warm, "final state after restart");
    }
}

#[cfg(unix)]
#[test]
fn round3_paths_and_file_kinds_match_cold() {
    compare_round3_group(&["c"]);
}

#[test]
fn restarting_a_watched_model_releases_the_store_with_an_old_handle_alive() {
    let mut project = Project::new();
    project.watch = true;
    project.write("project.lua", Some("return tq.Unit"));
    let original = project.observation();
    let stopped = project.model.as_ref().unwrap().clone();

    project.restart();

    assert_eq!(project.observation(), original);
    assert!(!stopped.is_alive());
}

#[cfg(unix)]
#[test]
fn round3_failed_providers_and_waiters_match_cold() {
    compare_round3_group(&["self_", "y"]);
}

#[cfg(unix)]
#[test]
fn round3_factory_replay_and_readers_match_cold() {
    compare_round3_group(&["r", "x", "sameargs", "m", "d"]);
}

#[test]
fn review_saved_paths_match_cold() {
    compare_review_group(&["f"]);
}

#[test]
fn review_callable_publications_match_cold() {
    compare_review_group(&["g0", "h"]);
}

#[test]
fn review_callable_failures_match_cold() {
    compare_review_group(&["g1", "cycle_", "alias_"]);
}

#[test]
fn waiting_files_report_unavailable_exports_with_other_wait_sites() {
    let mut project = Project::new();
    project.write("left.lua", Some("local r=tq.use('right')\nlocal x=r.build()\ntq.namespace('left').build=function() return x end"));
    project.write("right.lua", Some("local l=tq.use('left')\nlocal x=l.build()\ntq.namespace('right').build=function() return x end"));
    let report = project.model().rebuild(|| false).unwrap();
    let errors = report["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 2, "{errors:?}");
    for (error, name) in errors.iter().zip(["right", "left"]) {
        assert_eq!(error["line"], 2);
        assert_eq!(error["message"], format!("no exported Lua function {name}.build"));
    }
    assert_eq!(errors[0]["related"][0]["name"], "right is waiting for left.build");
    assert!(errors[0]["related"][0]["path"].as_str().unwrap().ends_with("right.lua"));
    assert_eq!(errors[0]["related"][0]["line"], 2);
    let path = crate::platform::normalized(&project.root.join("right.lua"));
    let SavedReply::Diagnostic(report) = project
        .model()
        .execute_saved(SavedRequest::Diagnostic { path }, || false)
        .unwrap()
    else {
        panic!("expected editor diagnostics");
    };
    let report = serde_json::to_value(report).unwrap();
    assert_eq!(
        report["items"][0]["relatedInformation"][0]["message"],
        "left is waiting for right.build"
    );
}

#[test]
fn missing_nested_export_reports_the_call_chain() {
    let mut project = Project::new();
    project.write("outer.lua", Some("local p=tq.use('inner')\ntq.namespace('outer').build=function() return p.build() end"));
    project.write("inner.lua", Some("local p=tq.use('missing')\ntq.namespace('inner').build=function() return p.build() end"));
    project.write("project.lua", Some("local p=tq.use('outer')\nreturn p.build()"));
    let report = project.model().rebuild(|| false).unwrap();
    let errors = report["errors"].as_array().unwrap();
    assert_eq!(errors.len(), 1, "{errors:?}");
    let error = &errors[0];
    assert!(error["path"].as_str().unwrap().ends_with("inner.lua"));
    assert_eq!(error["message"], "no exported Lua function missing.build");
    let callers = error["related"].as_array().unwrap();
    assert_eq!(callers.len(), 2);
    for (site, file) in callers.iter().zip(["project.lua", "outer.lua"]) {
        assert!(site["path"].as_str().unwrap().ends_with(file), "{callers:?}");
    }
}

#[test]
fn review_callable_returns_and_recovery_match_cold() {
    compare_review_group(&["g2", "s"]);
}

#[test]
fn review_callable_isolation_and_order_match_cold() {
    compare_review_group(&["l", "r", "order_"]);
}

fn compare_rebuild_wave_sequences(
    select: impl Fn(&str) -> bool,
    check_diagnostics: impl Fn(usize, &[String]),
) {
    let fixture = include_str!("../../../spec/fixtures/callable-rebuild-round6.json");
    let cases: BTreeMap<String, Vec<ReviewStep>> = serde_json::from_str(fixture).unwrap();
    let cells = |project: &mut Project| project.model().rebuild(|| false).unwrap()["cells"].clone();
    for (case, steps) in cases.iter().filter(|(case, _)| select(case)) {
        for prefix in ["a_", "z_"] {
            let paths = steps
                .iter()
                .flat_map(|step| step.edits.keys())
                .map(|file| {
                    let (role, stem) = file.split_once('/').unwrap();
                    let prefix = if role == "P" { prefix } else { "" };
                    (file, format!("{prefix}{stem}.lua"))
                })
                .collect::<BTreeMap<_, _>>();
            let mut warm = Project::new();
            let mut saved = BTreeMap::new();
            for (step, edit) in steps.iter().enumerate() {
                for (file, change) in &edit.edits {
                    let ReviewEdit::Source(source) = change else {
                        panic!("expected a source edit in {case}");
                    };
                    let path = paths[file].as_str();
                    warm.write(path, source.as_deref());
                    if let Some(source) = source {
                        saved.insert(path, source);
                    } else {
                        saved.remove(path);
                    }
                }
                if edit.coalesce {
                    continue;
                }
                let description = format!("{case}, prefix {prefix}, saved state {}", step + 1);
                let mut cold = Project::new();
                for (path, source) in &saved {
                    cold.write(path, Some(source));
                }
                let (diagnostics, _) = assert_same_builds(&mut warm, &mut cold, &description);
                assert_eq!(cells(&mut warm), cells(&mut cold), "{description}: current cells");
                check_diagnostics(step + 1, &diagnostics);
            }
        }
    }
}

#[test]
fn round6_parked_metric_rekeys_match_cold() {
    compare_rebuild_wave_sequences(|case| case.starts_with("c03"), |_, _| {});
}

#[test]
fn round6_mutual_namespace_cycle_and_repair_match_cold() {
    compare_rebuild_wave_sequences(
        |case| case.starts_with("e03"),
        |step, diagnostics| {
            let (count, message) = match step {
                2 | 4 => (3, "cyclic metric names: ma.a -> mb.b -> ma.a"),
                5 => (2, "no metric a"),
                _ => (0, ""),
            };
            assert_eq!(diagnostics.len(), count, "step {step}: {diagnostics:?}");
            for diagnostic in diagnostics {
                let diagnostic: Value = serde_json::from_str(diagnostic).unwrap();
                assert_eq!(diagnostic["message"], message);
                if step == 5 {
                    assert!(diagnostic.get("related").is_none(), "{diagnostic}");
                }
            }
        },
    );
}

#[test]
fn round6_metric_selection_changes_match_cold() {
    compare_rebuild_wave_sequences(
        |case| !case.starts_with("c03") && !case.starts_with("e03"),
        |_, _| {},
    );
}

#[test]
fn directory_membership_is_discovered_without_notifications() {
    let mut warm = Project::new();
    warm.write("project.lua", Some(VIEW));
    warm.write("a.lua", Some(ONE));
    let mut saved = BTreeMap::from([("project.lua", VIEW.into()), ("a.lua", ONE.into())]);
    assert_review_state(&mut warm, &saved, "original directory layout");
    fs::write(warm.root.join("a.lua"), TWO).unwrap();
    saved.insert("a.lua", TWO.into());
    assert_review_state(&mut warm, &saved, "edited an existing file without a notification");
    fs::create_dir_all(warm.root.join("new/deep")).unwrap();
    fs::rename(warm.root.join("a.lua"), warm.root.join("new/deep/a.lua")).unwrap();
    saved.remove("a.lua");
    saved.insert("new/deep/a.lua", TWO.into());
    assert_review_state(&mut warm, &saved, "moved into a new nested directory");
    fs::create_dir_all(warm.root.join("copy/deep")).unwrap();
    fs::copy(warm.root.join("new/deep/a.lua"), warm.root.join("copy/deep/a.lua")).unwrap();
    saved.insert("copy/deep/a.lua", TWO.into());
    assert_review_state(&mut warm, &saved, "copied into a new nested directory");
    fs::rename(warm.root.join("copy"), warm.root.join("renamed")).unwrap();
    saved.remove("copy/deep/a.lua");
    saved.insert("renamed/deep/a.lua", TWO.into());
    assert_review_state(&mut warm, &saved, "renamed a directory with a module");
    fs::remove_dir_all(warm.root.join("new")).unwrap();
    saved.remove("new/deep/a.lua");
    assert_review_state(&mut warm, &saved, "removed a directory with a module");
}

#[test]
fn restart_restores_only_the_callable_that_a_new_invocation_needs() {
    let mut project = Project::new();
    project.write("provider.lua", Some("tq.namespace('shared').answer=function(x) return x+1 end"));
    project.write("untouched.lua", Some("local ns=tq.use('shared'); local answer=ns.answer(1);return tq.Unit"));
    project.write("unrelated.lua", Some("return tq.Bool"));
    project.write("view.lua", Some("local ns=tq.use('shared'); local answer=ns.answer(2);return tq.Unit"));
    assert_eq!(project.model().rebuild(|| false).unwrap()["errors"], json!([]));
    project.restart();
    project.write("unrelated.lua", Some("return tq.Integer"));
    let report = project.model().rebuild(|| false).unwrap();
    assert_eq!(report["attempt"]["modules"], json!(["unrelated"]), "{report}");
    project.restart();
    project.write("view.lua", Some("local ns=tq.use('shared'); local answer=ns.answer(17);return tq.Unit"));
    let report = project.model().rebuild(|| false).unwrap();
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(report["attempt"]["modules"], json!(["view", "provider", "view"]), "{report}");
}

impl Drop for Project {
    fn drop(&mut self) {
        self.restart();
        let _ = fs::remove_dir_all(&self.root);
    }
}

const VIEW: &str = r#"
local shared=tq.use('shared')
local out=tq.file_namespace('output')
local view=tq.Unit:with_namespace(out)
view.answer=shared.answer()
return view
"#;

const ONE: &str = "tq.namespace('shared').answer=function() return 1 end\n";
const TWO: &str = "tq.namespace('shared').answer=function() return 2 end\n";
const WITHDRAWN: &str = "tq.namespace('shared').unrelated=tq.Unit\n";

type Edit<'a> = (&'a str, Option<&'a str>);

fn compare_states(initial: &[Edit<'_>], steps: &[&[Edit<'_>]]) {
    let mut warm = Project::new();
    let mut saved = BTreeMap::new();
    for (index, step) in std::iter::once(initial)
        .chain(steps.iter().copied())
        .enumerate()
    {
        for &(name, source) in step {
            warm.write(name, source);
            if let Some(source) = source {
                saved.insert(name, source);
            } else {
                saved.remove(name);
            }
        }
        let mut cold = Project::new();
        // Exercise different filesystem insertion orders (the warm project
        // also retains an earlier revision while the cold project starts empty).
        for (&path, &source) in saved.iter().rev() {
            cold.write(path, Some(source));
        }
        assert_eq!(
            warm.observation(),
            cold.observation(),
            "saved state {index}"
        );
    }
}

#[test]
fn namespace_calls_match_cold_after_every_save() {
    compare_states(&[("project.lua", Some(VIEW))], &[
        &[("z_supplier.lua", Some(ONE))],
        &[("z_supplier.lua", Some(TWO))],
        &[("z_supplier.lua", Some(WITHDRAWN))],
        &[("z_supplier.lua", Some(ONE))],
        &[("z_supplier.lua", None), ("a_supplier.lua", Some(ONE))],
        &[("z_supplier.lua", Some(TWO))],
        &[("a_supplier.lua", None)],
        &[("z_supplier.lua", Some("tq.namespace('shared').answer = function("))],
        &[("z_supplier.lua", Some(ONE))],
        &[("z_supplier.lua", Some("tq.namespace('shared').answer=function() return 8 end\nerror('supplier failed')"))],
        &[("z_supplier.lua", Some(TWO))],
        &[("z_supplier.lua", None)],
        &[("z_supplier.lua", Some(ONE))],
    ]);
}

#[test]
fn new_namespace_functions_and_recursive_calls_have_located_diagnostics() {
    let left = "local b=tq.use('b')\ntq.namespace('a').build=function() return b.build() end";
    let right = "local a=tq.use('a')\ntq.namespace('b').build=function() return a.build() end";
    let consumer = "local a=tq.use('a')\nreturn a.build()";
    compare_states(
        &[("project.lua", Some(consumer)), ("left.lua", Some(left))],
        &[
            &[("right.lua", Some(right))],
            &[(
                "right.lua",
                Some("tq.namespace('b').build=function() return tq.Unit end"),
            )],
        ],
    );
    let mut project = Project::new();
    project.write("left.lua", Some(left));
    project.write("right.lua", Some(right));
    project.write("project.lua", Some(consumer));
    let diagnostics = project.observation().0.join("\n");
    assert!(
        diagnostics.contains("cyclic exported Lua call"),
        "{diagnostics}"
    );
    project.write("right.lua", None);
    let diagnostics = project.observation().0.join("\n");
    assert!(
        diagnostics.contains("no exported Lua function b.build"),
        "{diagnostics}"
    );
    assert!(diagnostics.contains("left.lua"), "{diagnostics}");
}

#[test]
fn files_are_independent_and_require_is_diagnosed() {
    let mut project = Project::new();
    project.write("project.lua", Some("return tq.Unit"));
    project.write("seen.lua", Some("tq.namespace('independent').Seen=tq.Unit"));
    project.write(
        ".typeql/unseen.lua",
        Some("error('service directory executed')"),
    );
    project.write("nested/child.lua", Some("return require('typeql')"));
    let report = project.model().rebuild(|| false).unwrap();
    assert!(report["names"].to_string().contains("Seen"), "{report}");
    let errors = report["errors"].to_string();
    assert!(
        errors.contains("child.lua") && errors.contains("require is unavailable"),
        "{errors}"
    );
    assert!(!errors.contains("service directory executed"), "{errors}");
}

#[test]
fn repeated_factory_calls_transfer_source_once_per_caller() {
    let work = WorkCounters::default();
    let _counts = work.enter();
    let mut project = Project::new();
    project.write("a_provider.lua", Some("tq.namespace('batch').get=function(x) return x.i end"));
    let caller = "local ns=tq.use('batch')\nfor i=1,16 do assert(ns.get({i=i})==i) end";
    for path in ["b.lua", "c.lua"] {
        project.write(path, Some(caller));
    }
    let report = project.model().rebuild(|| false).unwrap();
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(report["attempt"]["memo_hits"], 0);
    assert_eq!(work.count(WorkKind::FactorySourceTransfers), 2);
    project.write("b.lua", Some(&caller.replace("16", "17")));
    let report = project.model().rebuild(|| false).unwrap();
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(work.count(WorkKind::FactorySourceTransfers), 3);
}

#[test]
fn ambiguous_member_uses_the_selected_declarations_and_imports_after_repair() {
    let mut project = Project::new();
    let source = r#"local raw = tq.namespace('raw')
local left = tq.use('left')
local right = tq.use('right', {rename = {cost = 'amount'}})
raw.Row = tq.dimension{key=tq.Integer}
raw.Row:with_namespace(left):declare('amount', tq.Number)
raw.Row:with_namespace(right):declare('cost', tq.Number)
local value = raw.Row.amount
"#;
    let check_conflict = |project: &mut Project| {
        let report = project.model().rebuild(|| false).unwrap();
        let error = report["errors"].as_array().unwrap().iter()
            .find(|error| error["message"] == "ambiguous metric amount")
            .unwrap_or_else(|| panic!("missing ambiguity: {report}"));
        let related = error["related"].as_array().unwrap().iter()
            .filter_map(|site| site["name"].as_str())
            .collect::<std::collections::BTreeSet<_>>();
        for label in ["left.amount", "right.cost", "tq.use(left)", "tq.use(right)"] {
            assert!(related.contains(label), "{label}: {error}");
        }
    };
    project.write("project.lua", Some(source));
    check_conflict(&mut project);
    let repaired = source.replace("cost = 'amount'", "cost = 'other'");
    project.write("project.lua", Some(&repaired));
    assert_eq!(project.model().rebuild(|| false).unwrap()["errors"], json!([]));
    project.write("project.lua", Some(source));
    check_conflict(&mut project);
}

#[test]
fn factory_capture_mutations_stay_in_the_invocation() {
    let mut project = Project::new();
    project.write("project.lua", Some(VIEW));
    project.write("a_other.lua", Some("local a=tq.use('shared')\na.answer()"));
    project.write(
        "z_supplier.lua",
        Some(
            r#"
local state=setmetatable({}, {__metatable=false,__index={counter=0}})
local print_value=tostring
math.fixture_tag='supplier'
local function next_count()
    assert(math.fixture_tag=='supplier')
    assert(print_value({})=='table: #1')
    state.counter=state.counter+1
    math.fixture_tag='mutated'
    return state.counter
end
tq.namespace('shared').answer=next_count
"#,
        ),
    );
    let (errors, sql) = project.observation();
    assert!(errors.is_empty(), "{errors:?}");
    assert!(
        sql["sql"]
            .as_str()
            .is_some_and(|text| text.contains("1 AS \"answer\"")),
        "{sql}"
    );
    project.write(
        "a_other.lua",
        Some("local a=tq.use('shared')\na.answer();a.answer()"),
    );
    assert_eq!(project.observation(), (errors, sql));
}

#[test]
fn module_work_follows_changed_files_and_callable_users() {
    let mut local_requests = None;
    for size in [50, 200, 800] {
        let work = WorkCounters::default();
        let _counts = work.enter();
        let mut project = Project::new();
        for index in 0..size {
            project.write(&format!("file{index}.lua"), Some("return tq.Unit"));
        }
        let parses = project.model().host.parse_work().clone();
        let mut profile = |model: &ModelBuilder, phase: &str, expected: u64| {
            let requests = parses.token_requests();
            let runs = parses.parser_runs();
            let scheduled = work.count(WorkKind::ModuleSchedule);
            let visits = work.count(WorkKind::CellWaveVisits);
            let report = model.rebuild(|| false).unwrap();
            let attempt = &report["attempt"];
            let requests = parses.token_requests() - requests;
            let runs = parses.parser_runs() - runs;
            let scheduled = work.count(WorkKind::ModuleSchedule) - scheduled;
            let visits = work.count(WorkKind::CellWaveVisits) - visits;
            eprintln!(
                "files={size} phase={phase} token_requests={requests} parser_runs={runs} \
                 scheduled={scheduled} wave_visits={visits} new_cells={} writes={}",
                attempt["new_cells"], attempt["writes"]
            );
            assert_eq!(report["errors"], json!([]), "{phase}: {report}");
            assert_eq!(attempt["modules_executed"], expected, "{phase}: {attempt}");
            assert_eq!(scheduled, expected, "{phase}");
            assert!(runs <= requests, "{phase}");
            if phase == "local" {
                // Unrelated files must not add tokenizations to this edit.
                assert_eq!(requests, *local_requests.get_or_insert(requests));
            }
            if expected == 0 {
                assert_eq!(attempt["status"], "noop");
                assert_eq!((requests, runs, visits), (0, 0, 0));
                assert_eq!(attempt["writes"], 0);
                assert_eq!(attempt["new_cells"], 0);
            } else {
                assert_eq!(attempt["status"], "success");
                assert!(requests > 0, "{phase}");
            }
        };
        profile(project.model(), "cold", size);
        profile(project.model(), "repeat", 0);
        let before_save = (parses.token_requests(), parses.parser_runs());
        project.write("file0.lua", Some("return tq.String"));
        assert_eq!((parses.token_requests(), parses.parser_runs()), before_save);
        profile(project.model(), "local", 1);
    }
    let mut project = Project::new();
    let chain = 24;
    for index in 0..chain {
        let source = if index == 0 {
            "tq.namespace('m0').value=function() return 1 end".into()
        } else {
            format!("local previous=tq.use('m{}')\nlocal value=previous.value()\ntq.namespace('m{index}').value=function() return value end", index-1)
        };
        project.write(&format!("file{index:03}.lua"), Some(&source));
    }
    assert_eq!(
        project.model().rebuild(|| false).unwrap()["errors"],
        json!([])
    );
    project.write(
        "file000.lua",
        Some("tq.namespace('m0').value=function() return 2 end"),
    );
    let report = project.model().rebuild(|| false).unwrap();
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(report["attempt"]["modules_executed"], chain, "{report}");
    project.write(
        "file023.lua",
        Some("tq.namespace('m23').value=function() return 3 end"),
    );
    assert_eq!(
        project.model().rebuild(|| false).unwrap()["attempt"]["modules_executed"],
        1
    );
}

#[test]
fn discovery_order_keeps_identical_cells_names_and_diagnostics() {
    fn snapshot(project: &mut Project) -> Value {
        let report = project.model().rebuild(|| false).unwrap();
        json!([report["cells"], report["names"], report["errors"]])
    }
    let mut project = Project::new();
    let files = [
        ("project.lua", VIEW),
        ("b.lua", TWO),
        ("a.lua", ONE),
        ("unrelated.lua", "tq.namespace('additional').Object=tq.Bool"),
    ];
    for (path, code) in files {
        project.write(path, Some(code));
    }
    let forward = snapshot(&mut project);
    project.restart();
    fs::remove_dir_all(project.root.join(".typeql")).unwrap();
    // Clear the fixture store but keep the absolute project path, including
    // the locations used to identify diagnostic Names.
    for (path, _) in files {
        project.write(path, None);
    }
    for (path, code) in files.into_iter().rev() {
        project.write(path, Some(code));
    }
    let backward = snapshot(&mut project);
    assert_eq!(forward, backward);
    assert!(!forward[2].as_array().unwrap().is_empty()); // The duplicate is diagnosed.
}

#[test]
fn image_role_distinguishes_the_projection_it_reads_from_its_own_name() {
    let modules = [
        "local D = n.Devices\nn.Groups = tq.tuple{number = D.number, y = D.number}:image()",
        "local R = n.Visible\nlocal result = R.device:image{'number'}\nn.Devices = result",
        "n.Visible = tq.dimension{key = tq.String}\nn.Visible:declare('device', tq.String)",
    ]
    .map(|body| {
        format!("local n = tq.namespace('sensor')\ntq.use(n)\ntq.set_default_namespace(n)\n{body}")
    });
    // Both images publish number. The tuple projection under construction
    // cannot supply its own scalar input, even while both domains are unknown.
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let mut project = Project::new();
        for (i, index) in order.into_iter().enumerate() {
            project.write(&format!("f{i}.lua"), Some(&modules[index]));
        }
        let report = project.model().rebuild(|| false).unwrap();
        assert_eq!(report["errors"], json!([]), "{order:?}");
        let projections = report["names"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| {
                row[0] == "sensor"
                    && row[1]
                        .as_str()
                        .is_some_and(|key| key.split('\0').next() == Some("number"))
            })
            .count();
        assert_eq!(projections, 2, "{order:?}");
        if order == [0, 1, 2] {
            let mut late = Project::new();
            late.write("f0.lua", Some(&modules[0]));
            late.write("f1.lua", Some(&modules[1]));
            let missing = late.model().rebuild(|| false).unwrap();
            let errors = missing["errors"].as_array().unwrap();
            assert!(!errors.is_empty());
            assert!(errors
                .iter()
                .all(|error| error["message"] == "no namespace export sensor.Visible"));
            late.write("f2.lua", Some(&modules[2]));
            let repaired = late.model().rebuild(|| false).unwrap();
            assert_eq!(repaired["attempt"]["modules_executed"], 1);
            assert_eq!(repaired["errors"], json!([]));
            assert_eq!(repaired["cells"], report["cells"]);
        }
    }
}

#[test]
fn late_inputs_repair_prepared_projections_guarded_casts_and_catalogs() {
    let provider = r#"
local ns = tq.namespace('late_inputs')
ns.Kind = tq.Integer | tq.String
ns.Row = tq.dimension{key=tq.Integer}
local row = ns.Row:with_namespace(ns)
row:declare('value', ns.Kind)
"#;
    let consumer = r#"
local ns = tq.use('late_inputs')
local row = ns.Row:with_namespace(ns)
local product = tq.product{material = ns.Kind, rank = tq.Integer}
ns.Materials = product.material:defined()
local value = row.value
row.converted = row:case{{value:is(tq.Integer), value:as_type(tq.Integer)}}
local catalog = tq.catalog{schema=row, rows={{ID=1, VALUE='one'}}}
catalog.ID = row.id.key[1]
catalog.VALUE = row.value
ns.Rows = catalog
row:require_storage{from={ns.Rows}}
"#;
    for (provider_path, consumer_path) in [("a.lua", "b.lua"), ("b.lua", "a.lua")] {
        let mut project = Project::new();
        project.write(provider_path, Some(provider));
        project.write(consumer_path, Some(consumer));
        project.write("project.lua", Some("return tq.use('late_inputs').Row"));
        let (diagnostics, compiled) = project.observation();
        assert!(diagnostics.is_empty(), "{provider_path}: {diagnostics:?}");
        assert!(compiled["sql"].is_string(), "{compiled:?}");
    }
}

#[test]
fn cold_module_order_preserves_results_as_the_model_grows() {
    for size in [20, 40, 80] {
        let pairs = size / 2;
        let good = (0..size).collect::<Vec<_>>();
        let bad = (pairs..size).chain(0..pairs).collect::<Vec<_>>();
        let shuffled = |mut seed: u64| {
            let mut order = good.clone();
            for i in (1..size).rev() {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                order.swap(i, ((seed >> 32) as usize) % (i + 1));
            }
            order
        };
        let orders = [good.clone(), bad, shuffled(123), shuffled(456)];
        let mut reference = None;
        for (index, order) in orders.iter().enumerate() {
            let work = WorkCounters::default();
            let _counts = work.enter();
            let mut project = Project::new();
            for (position, &module) in order.iter().enumerate() {
                let i = module % pairs;
                let source = if module < pairs {
                    format!(
                        r#"local ns = tq.namespace('order_work')
tq.use(ns)
ns.Row{i} = tq.dimension{{key=tq.Integer}}
local row = ns.Row{i}
local fields = row:with_namespace(ns)
fields.id{i} = fields.id.key[1]
fields:declare('value{i}', tq.Integer)
local rows = row:materialized_as{{database='fixture', table='rows{i}', key={{'ID'}}}}
rows.ID = fields.id.key[1]
rows.VALUE = fields.value{i}
ns.Rows{i} = rows
row:require_storage{{from={{ns.Rows{i}}}}}
"#
                    )
                } else {
                    format!(
                        r#"local ns = tq.use('order_work')
local row = ns.Row{i}
row:with_namespace(ns).size{i} = row.value{i} + row.value{i}
row:with_namespace(ns).total{i} = row.size{i} + row.id{i}
"#
                    )
                };
                project.write(&format!("module{position:03}.lua"), Some(&source));
            }
            project.write(
                "project.lua",
                Some("local ns = tq.use('order_work')\nreturn ns.Row0"),
            );
            let report = project.model().rebuild(|| false).unwrap();
            let executions = report["attempt"]["modules_executed"].as_u64().unwrap();
            eprintln!(
                "{size} modules, order {index}: executions={executions} steps={} cells={} cycle_nodes={}",
                work.count(WorkKind::EngineSteps),
                work.count(WorkKind::CellWaveVisits),
                work.count(WorkKind::NameCycleVisits),
            );
            assert_eq!(executions, size as u64 + 1);
            assert_eq!(report["errors"], json!([]), "{size} modules, order {index}");
            let names = report["names"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|row| row[0] == "order_work")
                .map(|row| {
                    (
                        row[1].as_str().unwrap().to_owned(),
                        row[2]["metadata"]["kind"].as_str().unwrap().to_owned(),
                    )
                })
                .collect::<BTreeSet<_>>();
            assert_eq!(names.len(), 6 * pairs);
            let (diagnostics, compiled) = project.observation();
            assert!(diagnostics.is_empty(), "{diagnostics:?}");
            assert!(compiled["sql"].is_string(), "{compiled:?}");
            // Renumbering file paths changes the editor's definition locations.
            let result = (
                names,
                compiled["sql"].clone(),
                compiled["parameters"].clone(),
                compiled["result_columns"].clone(),
            );
            if let Some(reference) = &reference {
                assert_eq!(&result, reference, "{size} modules, order {index}");
            } else {
                reference = Some(result);
            }
        }
    }
}

#[test]
fn a_new_publication_replaces_a_missing_call_after_an_unrelated_save() {
    let second_view = VIEW.replace("shared.answer()", "shared.alternative()");
    compare_states(
        &[
            ("project.lua", Some(VIEW)),
            ("z_supplier.lua", Some(WITHDRAWN)),
        ],
        &[
            &[
                ("z_supplier.lua", Some(ONE)),
                ("unused.lua", Some("return tq.Bool")),
            ],
            &[
                ("project.lua", Some(&second_view)),
                ("z_supplier.lua", Some(TWO)),
            ],
            &[(
                "other.lua",
                Some("tq.namespace('shared').alternative=function() return 5 end"),
            )],
            &[("unused.lua", Some("return tq.Number"))],
            &[("z_supplier.lua", Some(WITHDRAWN))],
            &[("project.lua", Some(VIEW))],
            &[("other.lua", None), ("z_supplier.lua", Some(TWO))],
        ],
    );
}

fn check_memo_transport(provider: &str, assertions: &str, executions: u64, hits: u64) {
    let mut project = Project::new();
    project.write(
        "a_provider.lua",
        Some(&format!("local fx = tq.namespace('fx')\n{provider}")),
    );
    project.write(
        "b_consumer.lua",
        Some(&format!(
            "local fx = tq.use('fx')\nfor i=1,2 do\n{assertions}\nend"
        )),
    );
    let report = project.model().rebuild(|| false).unwrap();
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(report["attempt"]["constructor_calls"], executions, "{report}");
    assert_eq!(report["attempt"]["memo_hits"], hits, "{report}");
}

#[test]
fn memo_transport_bypasses_unrepresentable_arguments() {
    check_memo_transport(
        r#"fx.kind = function(x) return x == math.huge end
fx.nan = function(x) return x ~= x end
fx.byte = function(x) return x:byte() end
fx.self = function(x) return rawequal(x, x.self) end"#,
        r#"assert(fx.kind(math.huge))
assert(fx.nan(0/0))
assert(fx.byte(string.char(255)) == 255)
local t = {}
t.self = t
assert(fx.self(t))"#,
        8,
        0,
    );
}

#[test]
fn memo_transport_cancels_only_the_write_for_unrepresentable_results() {
    check_memo_transport(
        r#"fx.bytes = function() return string.char(255) end
fx.keys = function() return {[string.char(255)] = 9} end
fx.numbers = function() return -math.huge, nil, {0/0} end
fx.deep = function()
    local t = 42
    for i=1,256 do t = {t} end
    return t
end
fx.cycle = function()
    local t = {}
    t.self = t
    return t, t
end"#,
        r#"assert(fx.bytes():byte() == 255)
assert(fx.keys()[string.char(255)] == 9)
local a, b, c = fx.numbers()
assert(a == -math.huge and b == nil and c[1] ~= c[1])
local t = fx.deep()
for j=1,256 do t = t[1] end
assert(t == 42)
local x, y = fx.cycle()
assert(rawequal(x, y) and rawequal(x, x.self))"#,
        9,
        1,
    );
}
