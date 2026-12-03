use super::*;
use crate::saved::{SavedReply, SavedRequest};
use std::{collections::BTreeMap, fs};
use typeql_core::interrupt::{WorkCounters, WorkKind};
use typeql_core::read_model::{DisplayRequest, DisplayTarget, ExplorerRequest};

struct Project {
    root: PathBuf,
    model: Option<Arc<ModelBuilder>>,
}

impl Project {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("typeql-require-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        let library = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        fs::write(
            root.join("typeql.json"),
            json!({"library":library,"entrypoint":"project"}).to_string(),
        )
        .unwrap();
        Self { root, model: None }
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
            ModelBuilder::owned_with_watcher(Workspace::load(&self.root).unwrap(), false).unwrap()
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
            selector: target,
            scope: None,
        };
        let sql = match model.execute_saved(
            SavedRequest::Explorer(Box::new(ExplorerRequest::Compile(request))),
            || false,
        ) {
            Ok(SavedReply::Explorer(result)) => normalize(&result),
            Err(error) => normalize(&json!({
                "reason": format!("{:?}", error.reason),
                "message": error.message,
                "data": error.data,
            })),
            Ok(_) => panic!("expected compiled SQL"),
        };
        (errors, serde_json::from_str(&sql).unwrap())
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        if let Some(model) = self.model.take() {
            model.shutdown();
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[derive(serde::Deserialize)]
struct Sequences {
    sources: BTreeMap<String, Vec<String>>,
    sequences: BTreeMap<String, Vec<BTreeMap<String, Option<String>>>>,
}

#[test]
fn saved_require_sequences_match_cold_at_every_step() {
    let suite: Sequences =
        serde_json::from_str(include_str!("../../../spec/fixtures/require-rebuild.json")).unwrap();
    let mut states = 0;
    let mut differences = Vec::new();
    for (name, steps) in suite.sequences {
        let mut warm = Project::new();
        let mut saved = BTreeMap::new();
        for (index, step) in steps.into_iter().enumerate() {
            for (file, source) in step {
                let source = source.map(|source| suite.sources[&source].concat());
                warm.write(&file, source.as_deref());
                if let Some(source) = source {
                    saved.insert(file, source);
                } else {
                    saved.remove(&file);
                }
            }
            let mut cold = Project::new();
            for (path, source) in &saved {
                cold.write(path, Some(source));
            }
            let (warm_errors, warm_sql) = warm.observation();
            let (cold_errors, cold_sql) = cold.observation();
            if warm_errors != cold_errors {
                differences.push(format!(
                    "{name}, step {}: warm diagnostics {warm_errors:?}, cold {cold_errors:?}",
                    index + 1
                ));
            }
            if warm_sql != cold_sql {
                let summary =
                    |value: &Value| value.to_string().chars().take(240).collect::<String>();
                differences.push(format!(
                    "{name}, step {}: warm view {}, cold {}",
                    index + 1,
                    summary(&warm_sql),
                    summary(&cold_sql)
                ));
            }
            states += 1;
        }
    }
    assert_eq!(states, 100);
    assert!(differences.is_empty(), "{}", differences.join("\n"));
    eprintln!("checked {states} saved states against cold builds");
}

#[test]
fn a_cycle_through_a_cached_symbolic_module_matches_cold() {
    let entry = "require('x')\nreturn true\n";
    let x = "require('y')\nreturn require('typeql').namespace('x')\n";
    let y = "return require('typeql').namespace('y')\n";
    let cyclic_y = format!("require('x')\n{y}");
    let mut warm = Project::new();
    let mut cold = Project::new();
    for project in [&warm, &cold] {
        project.write("project.lua", Some(entry));
        project.write("x.lua", Some(x));
    }
    warm.write("y.lua", Some(y));
    assert!(warm.observation().0.is_empty());
    warm.write("y.lua", Some(&cyclic_y));
    cold.write("y.lua", Some(&cyclic_y));
    let expected = cold.observation();
    assert!(!expected.0.is_empty());
    assert_eq!(warm.observation(), expected);
}

#[test]
fn module_graph_work_is_linear_on_cold_leaf_and_root_builds() {
    use std::fmt::Write;
    for (kind, depth) in [
        ("diamond", 8),
        ("diamond", 16),
        ("diamond", 32),
        ("chain", 50),
        ("chain", 200),
    ] {
        let mut project = Project::new();
        let mut entry = String::new();
        let (modules, edges) = if kind == "diamond" {
            for index in 0..depth {
                project.write(
                    &format!("l{index}.lua"),
                    Some(&format!(
                        "require('a{index}')\nrequire('b{index}')\nreturn {index}\n"
                    )),
                );
                for side in ['a', 'b'] {
                    project.write(
                        &format!("{side}{index}.lua"),
                        Some(&format!("return require('l{}')\n", index + 1)),
                    );
                }
            }
            // The depth-32 graph is larger than Lua's nested C-call stack.
            // Load its bottom half first, keeping every diamond edge.
            let preload = depth == 32;
            if preload {
                writeln!(entry, "require('l{}')", depth / 2).unwrap();
            }
            entry.push_str("require('l0')\n");
            (3 * depth + 2, 4 * depth + 1 + u64::from(preload))
        } else {
            // Load in reverse order to isolate planner work from Lua's C-stack limit.
            for index in (0..depth).rev() {
                project.write(
                    &format!("l{index}.lua"),
                    Some(&format!("return require('l{}')\n", index + 1)),
                );
                writeln!(entry, "require('l{}')", index + 1).unwrap();
            }
            entry.push_str("require('l0')\n");
            (depth + 2, 2 * depth + 1)
        };
        let leaf = format!("l{depth}.lua");
        project.write(&leaf, Some("return 1\n"));
        project.write("project.lua", Some(&format!("{entry}return true\n")));
        let work = WorkCounters::default();
        let _measure = work.enter();
        for phase in ["cold", "leaf", "root"] {
            let previous_versions = work.count(WorkKind::ModuleVersions);
            let previous_visits = work.count(WorkKind::ModuleVisits);
            match phase {
                "leaf" => project.write(&leaf, Some("return 2\n")),
                "root" => project.write("project.lua", Some(&format!("{entry}return false\n"))),
                _ => {}
            }
            let report = project.model().rebuild(|| false).unwrap();
            assert_eq!(report["errors"], json!([]), "{kind} {depth} {phase}");
            let versions = work.count(WorkKind::ModuleVersions) - previous_versions;
            let visits = work.count(WorkKind::ModuleVisits) - previous_visits;
            eprintln!("{kind} {depth} {phase}: {modules} modules, {edges} edges, {versions} versions, {visits} visits");
            let executed = if phase == "root" { 1 } else { modules };
            assert_eq!(report["attempt"]["modules_executed"], executed);
            assert_eq!(versions, executed, "{kind} {depth} {phase}");
            assert!(
                visits <= 5 * modules + 3 * edges,
                "{kind} {depth} {phase}: {visits} visits"
            );
        }
    }
}
