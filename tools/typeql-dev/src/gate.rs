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
    files.retain(|p| p.extension().is_some_and(|e| e == "lua"));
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
const EDITOR_MODELS: [&str; 4] = ["project", "dimensions", "builtins", "reverse"];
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
    let production_suites = "binary(=engine_host_lsp) | binary(=persistent_model) | binary(=workspace_owner) | binary(=lsp_security)";
    // The 2k propagation scenario runs once, in release, as its own stage.
    let filter = if project == "app" {
        format!(
            "not test(cold_start_tests) & not test(=worker::tests::change_propagation_gate_twenty_modules) & {}({production_suites})",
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
pub fn check(sdk: &Path, full: bool) -> Result<()> {
    fs::create_dir_all(sdk.join("target"))?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(sdk.join("target/typeql-gate.lock"))?;
    lock.try_lock()
        .map_err(|e| format!("another gate/check is running: {e}"))?;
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
    let mut rust_ok = step!("frontend", frontend(sdk));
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
        if full || rust_ok {
            // Propagation counters are asserted on one generated module by the
            // ordinary app suite; 2k and 20k timing scenarios run in full check.
            step!("strict editor equivalence", editor(sdk));
            let production_ok = step!("Rust app production", rust(sdk, "app", true, &mut details));
            if full || production_ok {
                step!("Lua syntax", lua(sdk));
                step!("Lua and SQL suites", sql_and_lua(sdk));
                step!("Zed", zed(sdk));
            } else {
                for name in ["Lua syntax", "Lua and SQL suites", "Zed"] {
                    rows.push((name.to_string(), std::time::Duration::ZERO, "SKIP"));
                }
            }
        } else {
            for name in [
                "strict editor equivalence",
                "Rust app production",
                "Lua syntax",
                "Lua and SQL suites",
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
                "change propagation 2k (release)",
                cargo(
                    sdk,
                    "app",
                    "test",
                    &[
                        "--release",
                        "--lib",
                        "change_propagation_gate_twenty_modules",
                        "--",
                        "--test-threads=1",
                        "--nocapture"
                    ]
                )
            );
            step!(
                "change propagation 20k",
                cargo(
                    sdk,
                    "app",
                    "test",
                    &[
                        "--release",
                        "--lib",
                        "change_propagation_full_twenty_thousand_declarations",
                        "--",
                        "--ignored",
                        "--test-threads=1",
                        "--nocapture"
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
                        "one_record_commit_scaling_stays_within_twenty_percent",
                        "--",
                        "--ignored",
                        "--test-threads=1",
                        "--nocapture"
                    ]
                )
            );
            step!(
                "responsiveness",
                cargo(
                    sdk,
                    "app",
                    "test",
                    &[
                        "--release",
                        "--test",
                        "responsiveness",
                        "--",
                        "--ignored",
                        "--test-threads=1",
                        "--nocapture"
                    ]
                )
            );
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
