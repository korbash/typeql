use super::*;
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
    time::Instant,
};

fn frontend(sdk: &Path) -> Result<()> {
    if typeql_frontend_assets::frontend_is_current(sdk)? {
        return Ok(());
    }
    let lock = fs::read(sdk.join("web/package-lock.json"))?;
    let stamp = sdk.join("web/node_modules/.typeql-lock");
    if fs::read(&stamp).ok().as_deref() != Some(lock.as_slice()) {
        run(Command::new("npm")
            .current_dir(sdk)
            .args(["--prefix", "web", "ci"]))?;
        fs::write(stamp, lock)?;
    }
    run(Command::new("npm")
        .current_dir(sdk)
        .args(["--prefix", "web", "run", "build"]))
}
fn lua(sdk: &Path) -> Result<()> {
    let mut files = Vec::new();
    for directory in ["lua", "spec", "examples"] {
        walk(&sdk.join(directory), &mut files)?;
    }
    files.retain(|p| {
        p.extension().is_some_and(|e| e == "lua")
            // The probe runner syntax-checks the entire corpus in one Lua VM.
            && !p.starts_with(sdk.join("spec/probes"))
    });
    files.sort();
    let next = AtomicUsize::new(0);
    let failures = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..std::thread::available_parallelism().map_or(1, |n| n.get()) {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                let Some(file) = files.get(i) else {
                    break;
                };
                match Command::new(sdk.join(server("release")))
                    .current_dir(sdk)
                    .arg("--check-lua")
                    .arg(file)
                    .output()
                {
                    Ok(o) if o.status.success() => {}
                    Ok(o) => failures.lock().unwrap().push(format!(
                        "{}: {}\n{}\n{}",
                        file.display(),
                        o.status,
                        String::from_utf8_lossy(&o.stdout),
                        String::from_utf8_lossy(&o.stderr)
                    )),
                    Err(error) => failures
                        .lock()
                        .unwrap()
                        .push(format!("{}: {error}", file.display())),
                }
            });
        }
    });
    let errors = failures.into_inner().unwrap();
    eprintln!(
        "Lua syntax: {} files, {} failures",
        files.len(),
        errors.len()
    );
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n").into())
    }
}
// Example models compared by the strict editor snapshot; each is independent.
const EDITOR_MODELS: [&str; 5] = ["project", "schema", "dimensions", "builtins", "reverse"];
// Only an explicit numbered migration deferral on the exact test can suppress
// its special --ignored invocation. Ordinary expensive-test ignores still run.
fn numbered_test_deferral(source: &str, test: &str) -> Option<String> {
    let pattern = format!(
        r#"(?m)^#\[ignore = "(step [1-7]: [^"\r\n]+)"\]\r?\nfn {}\("#,
        regex::escape(test)
    );
    regex::Regex::new(&pattern)
        .ok()?
        .captures(source)
        .map(|capture| capture[1].to_owned())
}
fn editor_migration_deferral(sdk: &Path) -> Result<Option<String>> {
    Ok(numbered_test_deferral(
        &fs::read_to_string(sdk.join("app/src/worker/editor_snapshot_tests.rs"))?,
        "public_examples_editor_snapshot_equivalence",
    ))
}

fn editor_command(sdk: &Path, model: Option<&str>) -> Command {
    let mut command = Command::new("cargo");
    command
        .current_dir(sdk)
        .args([
            "test",
            "--manifest-path",
            "app/Cargo.toml",
            "--release",
            "--lib",
            "worker::editor_snapshot_tests::public_examples_editor_snapshot_equivalence",
        ])
        .env_remove("TYPEQL_EDITOR_MODEL")
        .env_remove("TYPEQL_EDITOR_FILE")
        .env_remove("TYPEQL_EDITOR_BASELINE")
        .env_remove("TYPEQL_EDITOR_SNAPSHOT")
        .env_remove("TYPEQL_EDITOR_TRACE")
        .env("TYPEQL_EXPLORER_AUTOSTART", "0")
        .env("TYPEQL_EDITOR_BRIDGE", "0");
    match model {
        Some(model) => {
            command
                .args([
                    "--",
                    "--exact",
                    "--ignored",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env("TYPEQL_EDITOR_MODEL", model);
        }
        None => {
            command.arg("--no-run");
        }
    }
    command
}
fn editor(sdk: &Path) -> Result<()> {
    // Build once, then compare the example models in parallel, three at a
    // time, like the other process-spawning suites.
    run(&mut editor_command(sdk, None))?;
    let next = AtomicUsize::new(0);
    let failures = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some(model) = EDITOR_MODELS.get(index) else {
                    break;
                };
                if let Err(error) = run(&mut editor_command(sdk, Some(model))) {
                    failures.lock().unwrap().push(format!("{model}: {error}"));
                }
            });
        }
    });
    let failures = failures.into_inner().unwrap();
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n").into())
    }
}
// Capture nextest output and repeat useful diagnostics in the
// final summary, so an MCP client needs only the last 200 lines.
fn rust(sdk: &Path, project: &str, production: bool, diagnostics: &mut Vec<String>) -> Result<()> {
    let mut command = Command::new("cargo");
    command.current_dir(sdk).args([
        "nextest",
        "run",
        "--manifest-path",
        &format!("{project}/Cargo.toml"),
        "--config-file",
        if project == "app" {
            ".config/nextest-app.toml"
        } else {
            ".config/nextest.toml"
        },
        "--status-level",
        "pass",
        "--final-status-level",
        "flaky",
        "--no-fail-fast",
    ]);
    // These integration suites exercise production deadlines and launch the
    // release LSP directly. Keep their dependency explicit when ordering stages.
    let production_suites =
        "kind(test) & test(/^(saved_rebuild|engine_host_lsp|persistent_model|workspace_owner|lsp_security)::/)";
    // Saved-file A1-A8 and B1-B4 acceptance runs in the production suite.
    let filter = if project == "app" {
        format!(
            "not test(cold_start_tests) & {}({production_suites})",
            if production { "" } else { "not " }
        )
    } else {
        "not test(cold_start_tests)".to_owned()
    };
    command.args(["-E", &filter]);
    super::command::cargo_environment(&mut command);
    let output = command.output()?;
    use std::io::Write;
    std::io::stdout().write_all(&output.stdout)?;
    std::io::stderr().write_all(&output.stderr)?;
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let duration = regex::Regex::new(r"\[\s*([0-9.]+)s\]")?;
    let lines: Vec<_> = text.lines().collect();
    for (index, line) in lines.iter().enumerate() {
        let slow = duration
            .captures(line)
            .and_then(|m| m[1].parse::<f64>().ok())
            .is_some_and(|seconds| seconds > 10.0);
        if slow || line.contains("FAIL") || line.contains("FLAKY") || line.contains("RETRY") {
            diagnostics.push(format!("{project}: {line}"));
        }
        if line.contains("panicked at") {
            diagnostics.push(format!(
                "{project}: {}",
                lines[index..(index + 5).min(lines.len())].join("\n")
            ));
        }
    }
    if !output.status.success() && !lines.iter().any(|l| l.contains("panicked at")) {
        diagnostics.push(format!(
            "{project}: {}\n{}",
            output.status,
            lines
                .iter()
                .rev()
                .take(20)
                .copied()
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<Vec<_>>()
                .join("\n")
        ));
    }
    if output.status.success() {
        Ok(())
    } else {
        Err(format!("{project} tests failed").into())
    }
}
/// These SDK fixture roots belong to the gate. The owner lock, rather than
/// discovery metadata or a PID, proves whether a process still owns the root.
fn owner_running(root: &Path) -> Result<bool> {
    let file = match fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(root.join(".typeql/workspace-owner.lock"))
    {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    match file.try_lock() {
        Ok(()) => Ok(false),
        Err(std::fs::TryLockError::WouldBlock) => Ok(true),
        Err(error) => Err(error.into()),
    }
}
fn stop_owners_with(sdk: &Path, mut stop: impl FnMut(&Path) -> Result<()>) -> Result<()> {
    let mut errors = Vec::new();
    for root in [
        sdk.to_path_buf(),
        sdk.join("examples"),
        sdk.join("spec/sql_models"),
        sdk.join("spec/compile_models"),
    ] {
        if !owner_running(&root)? {
            continue;
        }
        let result = stop(&root);
        if owner_running(&root)? {
            errors.push(format!(
                "owner is still running in {} after stop: {:?}",
                root.display(),
                result.err()
            ));
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("\n").into())
    }
}
fn stop_owners(sdk: &Path) -> Result<()> {
    let binary = sdk.join(format!("bin/typeql{}", env::consts::EXE_SUFFIX));
    stop_owners_with(sdk, |root| {
        run(Command::new(&binary)
            .current_dir(root)
            .args(["owner", "stop"])
            .env_remove("TYPEQL_ROOT")
            .env_remove("TYPEQL_STORE_FILE"))
    })
}
struct StopOwners<'a> {
    sdk: &'a Path,
    finished: bool,
}
impl StopOwners<'_> {
    fn finish(&mut self) -> Result<()> {
        self.finished = true;
        stop_owners(self.sdk)
    }
}
impl Drop for StopOwners<'_> {
    fn drop(&mut self) {
        if !self.finished {
            if let Err(error) = stop_owners(self.sdk) {
                eprintln!("gate cleanup failed: {error}");
            }
        }
    }
}
pub fn check(sdk: &Path, full: bool) -> Result<()> {
    fs::create_dir_all(sdk.join("target"))?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(sdk.join("target/typeql-gate.lock"))?;
    lock.try_lock()
        .map_err(|e| format!("another gate/check is running: {e}"))?;
    // Declared after the lock: owners stop on every exit, before it is released.
    let mut owners = StopOwners {
        sdk,
        finished: false,
    };
    diagnostics::prune();
    let started = Instant::now();
    let mut rows = Vec::new();
    let mut details = Vec::new();
    let mut failed = false;
    macro_rules! step {
        ($name:expr, $action:expr) => {{
            let timer = Instant::now();
            eprintln!("gate: {}", $name);
            let result: Result<()> = $action;
            let ok = result.is_ok();
            if let Err(error) = result {
                details.push(format!("{}: {error}", $name));
                failed = true;
            }
            rows.push((
                $name.to_string(),
                timer.elapsed(),
                if ok { "PASS" } else { "FAIL" },
            ));
            ok
        }};
    }
    // Stage order: crates whose tests do not use the release LSP run first, so
    // a failure there does not wait for the release build. App tests (worker
    // fixtures, editor snapshots, production suites) copy the release
    // typeql-lsp, so the release build must precede them; do not move it after
    // the app stage, and do not move it back to the start.
    // Existing build images may lack Helm. Report that gap explicitly instead
    // of treating an unexecuted deployment suite as a pass.
    let deploy_ok = if Command::new("bash")
        .args([
            "-c",
            "command -v helm >/dev/null && command -v jq >/dev/null && command -v flock >/dev/null",
        ])
        .status()
        .is_ok_and(|s| s.success())
    {
        step!(
            "offline deployment",
            run(Command::new("bash").current_dir(sdk).arg("deploy/test.sh"))
        )
    } else {
        rows.push((
            "offline deployment (needs bash, Helm, jq and flock)".into(),
            std::time::Duration::ZERO,
            "SKIP",
        ));
        true
    };
    let mut rust_ok = deploy_ok && step!("frontend", frontend(sdk));
    if rust_ok {
        for project in [
            "protocol",
            "core",
            "tools/typeql-dev",
            "tools/frontend-assets",
        ] {
            rust_ok &= step!(
                format!("Rust {project}"),
                rust(sdk, project, false, &mut details)
            );
            if full && project != "tools/typeql-dev" {
                step!(
                    format!("Rust doctests {project}"),
                    cargo(sdk, project, "test", &["--doc"])
                );
            }
        }
    }
    let ready = (full || rust_ok)
        && step!("release binaries", build(sdk, true))
        && step!(
            "debug fixtures",
            cargo(sdk, "app", "build", &["--bin", "typeql-lsp", "--examples"])
        );
    if !ready {
        for name in ["release binaries", "debug fixtures", "Rust app"] {
            if !rows.iter().any(|(row, _, _)| row == name) {
                rows.push((name.to_string(), std::time::Duration::ZERO, "SKIP"));
            }
        }
    }
    if ready {
        rust_ok &= step!("Rust app", rust(sdk, "app", false, &mut details));
        if full {
            step!("Rust doctests app", cargo(sdk, "app", "test", &["--doc"]));
        }
        step!(
            "SQL probe runner tests",
            cargo(sdk, "app", "test", &["--release", "--features", "sql-check", "--bin", "typeql-check"])
        );
        if full || rust_ok {
            // The production saved_rebuild suite owns the 20-module functional
            // acceptance. The 20k timing budget is scheduled for migration step 7.
            if let Some(reason) = editor_migration_deferral(sdk)? {
                eprintln!("gate: strict editor equivalence SKIP: {reason}");
                details.push(format!("strict editor equivalence: SKIP: {reason}"));
                rows.push((
                    "strict editor equivalence".to_owned(),
                    std::time::Duration::ZERO,
                    "SKIP",
                ));
            } else {
                step!("strict editor equivalence", editor(sdk));
            }
            let production_ok = step!("Rust app production", rust(sdk, "app", true, &mut details));
            if full || production_ok {
                step!("Lua syntax", lua(sdk));
                step!(
                    "Lua and SQL suites",
                    stop_owners(sdk).and_then(|()| sql_and_lua(sdk))
                );
                step!(
                    "SQL regression probes",
                    {
                        let mut probes = Command::new(
                            sdk.join(format!("bin/typeql-check{}", env::consts::EXE_SUFFIX))
                        );
                        probes.current_dir(sdk).args(["--probes", "."]);
                        if !full {
                            probes.arg("--gate");
                        }
                        run(&mut probes)
                    }
                );
                // Rows do not depend on the choice of tables (semantics
                // §5.4.2): the stored-set probes under every forced choice.
                step!(
                    "SQL probes under forced table choices",
                    {
                        let mut probes = Command::new(
                            sdk.join(format!("bin/typeql-check{}", env::consts::EXE_SUFFIX))
                        );
                        probes
                            .current_dir(sdk)
                            .args(["--probes", ".", "--all-choices", "materializations"]);
                        run(&mut probes)
                    }
                );
                step!("Zed", zed(sdk));
            } else {
                for name in [
                    "Lua syntax",
                    "Lua and SQL suites",
                    "SQL regression probes",
                    "SQL probes under forced table choices",
                    "Zed",
                ] {
                    rows.push((name.to_string(), std::time::Duration::ZERO, "SKIP"));
                }
            }
        } else {
            for name in [
                "strict editor equivalence",
                "Rust app production",
                "Lua syntax",
                "Lua and SQL suites",
                "SQL regression probes",
                "SQL probes under forced table choices",
                "Zed",
            ] {
                rows.push((name.to_string(), std::time::Duration::ZERO, "SKIP"));
            }
        }
        if full {
            step!(
                "cold start",
                cargo(
                    sdk,
                    "app",
                    "test",
                    &[
                        "--lib",
                        "cold_start_tests",
                        "--",
                        "--include-ignored",
                        "--test-threads=1"
                    ]
                )
            );
            step!(
                "one-record commit scaling",
                cargo(
                    sdk,
                    "core",
                    "test",
                    &[
                        "--release",
                        "--lib",
                        "one_record_commit_scaling_stays_within_fourfold",
                        "--",
                        "--ignored",
                        "--test-threads=1",
                        "--nocapture"
                    ]
                )
            );
        }
    }
    step!("workspace owners stopped", owners.finish());
    // The merge queue names the exact commit it gates. Package the artifacts
    // this run has just built; `sdk promote` publishes them once main moves.
    // An empty value (a queue that does not name the commit) stages nothing.
    if let Some(revision) = env::var(crate::sdk_store::STAGE_REVISION)
        .ok()
        .filter(|r| !r.is_empty())
    {
        if full {
            details.push("sdk store: staging runs only in gate, not check".into());
        } else if failed {
            rows.push((
                "sdk store staging".into(),
                std::time::Duration::ZERO,
                "SKIP",
            ));
        } else {
            step!("sdk store staging", crate::sdk_store::stage(sdk, &revision));
        }
    }
    eprintln!("\nGate summary ({:.2}s)", started.elapsed().as_secs_f64());
    for (name, elapsed, status) in rows {
        eprintln!("{} | {:.2}s | {}", name, elapsed.as_secs_f64(), status);
    }
    for detail in details {
        eprintln!("{detail}");
    }
    if failed {
        Err("gate failed (see summary above)".into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod owner_cleanup_tests {
    use super::*;
    fn fixture() -> PathBuf {
        let root = env::temp_dir().join(format!(
            "typeql-gate-owners-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(root.join("examples/.typeql")).unwrap();
        fs::create_dir_all(root.join(".typeql")).unwrap();
        root
    }
    fn hold(root: &Path) -> fs::File {
        let file = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(root.join(".typeql/workspace-owner.lock"))
            .unwrap();
        file.lock().unwrap();
        file
    }
    #[test]
    fn stops_fixture_owners_and_accepts_already_stopped_roots() {
        let root = fixture();
        let paths = [
            root.clone(),
            root.join("examples"),
            root.join("spec/sql_models"),
            root.join("spec/compile_models"),
        ];
        fs::create_dir_all(paths[2].join(".typeql")).unwrap();
        fs::create_dir_all(paths[3].join(".typeql")).unwrap();
        let mut locks = paths
            .iter()
            .map(|path| Some(hold(path)))
            .collect::<Vec<_>>();
        let mut calls = Vec::new();
        stop_owners_with(&root, |path| {
            calls.push(path.to_path_buf());
            locks[paths
                .iter()
                .position(|candidate| candidate == path)
                .unwrap()]
            .take();
            Ok(())
        })
        .unwrap();
        assert_eq!(calls, paths);
        stop_owners_with(&root, |_| panic!("already stopped")).unwrap();
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn failed_stop_is_fatal_if_owner_remains_but_still_cleans_the_other_root() {
        let root = fixture();
        let first = hold(&root);
        let mut second = Some(hold(&root.join("examples")));
        let error = stop_owners_with(&root, |path| {
            if path != root {
                second.take();
            }
            Err("connection closed".into())
        })
        .unwrap_err();
        assert!(error.to_string().contains(root.to_str().unwrap()));
        assert!(second.is_none());
        drop(first);
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod migration_deferral_tests {
    use super::numbered_test_deferral;
    const EDITOR: &str = "public_examples_editor_snapshot_equivalence";
    #[test]
    fn numbered_deferral_applies_only_to_the_adjacent_exact_test() {
        let source = "#[test]\n#[ignore = \"step 5: unavailable example kernels\"]\nfn public_examples_editor_snapshot_equivalence() {}\n";
        assert_eq!(
            numbered_test_deferral(source, EDITOR).as_deref(),
            Some("step 5: unavailable example kernels")
        );
        assert_eq!(numbered_test_deferral(source, "another_test"), None);
    }
    #[test]
    fn general_unrelated_and_malformed_ignores_do_not_defer_editor_gate() {
        for source in [
            "#[ignore = \"full-position release editor gate\"]\nfn public_examples_editor_snapshot_equivalence() {}",
            "#[ignore = \"step 5: unrelated\"]\nfn another_test() {}\nfn public_examples_editor_snapshot_equivalence() {}",
            "#[ignore = \"step 5\"]\nfn public_examples_editor_snapshot_equivalence() {}",
            "#[ignore = \"step 0: invalid step\"]\nfn public_examples_editor_snapshot_equivalence() {}",
        ] { assert_eq!(numbered_test_deferral(source, EDITOR), None, "{source}"); }
    }
}
