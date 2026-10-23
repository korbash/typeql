//! Explicit, local performance check. Copies Lua sources into private temporary
//! consumers; never writes into the selected model or publishes its contents.
use serde_json::{json, Value};
use std::{
    fs,
    io::BufReader,
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    time::Instant,
};
use typeql_lsp::{
    model_builder::ModelBuilder,
    platform::file_uri,
    protocol::{read_message, write_message},
    syntax::{self, Position},
    worker::Worker,
    workspace::Workspace,
};
struct Temporary(PathBuf);
impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn copy_lua(source: &Path, target: &Path) -> Result<(), String> {
    fs::create_dir_all(target).map_err(|e| e.to_string())?;
    for entry in fs::read_dir(source).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name();
        if matches!(
            name.to_str(),
            Some(".jj" | ".git" | ".typeql" | "node_modules" | "target")
        ) {
            continue;
        }
        let path = entry.path();
        if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
            copy_lua(&path, &target.join(name))?;
        } else if path.extension().is_some_and(|e| e == "lua") {
            fs::copy(&path, target.join(name)).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}
struct InProcess {
    child: Child,
    input: ChildStdin,
    output: BufReader<std::process::ChildStdout>,
}
impl Drop for InProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl InProcess {
    fn start(workspace: &Workspace, interpreter: &Path) -> Result<Self, String> {
        let mut command = Command::new(interpreter);
        workspace.configure(&mut command);
        let mut child = command
            .arg(workspace.library.join("lua/typeql/runtime/lsp_worker.lua"))
            .arg("--stdio")
            .env_remove("TYPEQL_ENGINE_FD")
            .env_remove("TYPEQL_ENGINE_PIPE")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            input: child.stdin.take().unwrap(),
            output: BufReader::new(child.stdout.take().unwrap()),
            child,
        })
    }
    fn request(&mut self, operation: &str, request: &Value) -> Result<Value, String> {
        write_message(
            &mut self.input,
            &json!({"operation":operation,"request":request,"overlays":[],"report_model_inputs":true}),
        )?;
        let response = read_message(&mut self.output)?.ok_or("native worker exited")?;
        if response["ok"] != true {
            return Err(format!("{}: {}", response["code"], response["error"]));
        }
        Ok(response["result"].clone())
    }
}
fn p95(mut samples: Vec<f64>) -> f64 {
    samples.sort_by(f64::total_cmp);
    samples[(samples.len() * 95).div_ceil(100).saturating_sub(1)]
}
fn contents(value: &Value, root: &Path) -> String {
    value["contents"]["value"]
        .as_str()
        .unwrap_or("")
        .lines()
        .filter(|line| !line.contains("/e/"))
        .collect::<Vec<_>>()
        .join("\n")
        .replace(&file_uri(root), "PROJECT")
}
fn main() -> Result<(), String> {
    let arguments: Vec<_> = std::env::args().collect();
    let root = arguments
        .get(1)
        .ok_or("usage: engine_host_benchmark MODEL_ROOT EXPORTED.PATH BASELINE_SDK BASELINE_INTERPRETER [SAMPLES]")?;
    let expression = arguments.get(2).ok_or("missing exported path")?;
    if expression.split('.').any(|part| {
        part.is_empty()
            || !part
                .chars()
                .enumerate()
                .all(|(i, c)| c == '_' || c.is_ascii_alphabetic() || i > 0 && c.is_ascii_digit())
    }) {
        return Err("invalid exported path".into());
    }
    let samples = arguments
        .get(5)
        .map(|s| s.parse::<usize>())
        .transpose()
        .map_err(|e| e.to_string())?
        .unwrap_or(40)
        .max(20);
    let selected = Workspace::load(Path::new(root))?;
    let sdk_source = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let temporary = Temporary(
        std::env::temp_dir().join(format!("typeql-engine-benchmark-{}", uuid::Uuid::new_v4())),
    );
    // Freeze SDK artifacts too: concurrent development builds must not
    // invalidate a multi-minute measurement midway through its command.
    let sdk = temporary.0.join("sdk");
    copy_lua(&sdk_source.join("lua"), &sdk.join("lua"))?;
    fs::create_dir_all(sdk.join("bin")).map_err(|e| e.to_string())?;
    for path in [
        PathBuf::from(format!("bin/typeql{}", std::env::consts::EXE_SUFFIX)),
        PathBuf::from("sdk.json"),
    ] {
        fs::copy(sdk_source.join(&path), sdk.join(&path)).map_err(|e| e.to_string())?;
    }
    let baseline = PathBuf::from(arguments.get(3).ok_or("missing explicit baseline SDK")?);
    let baseline_metadata: Value =
        serde_json::from_slice(&fs::read(baseline.join("sdk.json")).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
    let interpreter = Path::new(
        arguments
            .get(4)
            .ok_or("missing explicit baseline interpreter")?,
    );
    let source = format!(
        "local m=require('{}')()\nlocal value=m.{expression}\nlocal result = value\n",
        selected.entrypoint
    );
    let position = Position {
        line: 2,
        character: 17,
    };
    let syntax = syntax::hover(&source, position)?.ok_or("no hover target")?;
    let mut projects = Vec::new();
    for mode in ["in-process", "remote"] {
        let root = temporary.0.join(mode);
        copy_lua(&selected.root, &root)?;
        fs::write(
            root.join("typeql.json"),
            json!({"library":if mode=="in-process" {&baseline} else {&sdk},"entrypoint":selected.entrypoint}).to_string(),
        )
        .map_err(|e| e.to_string())?;
        fs::write(root.join("benchmark-consumer.lua"), &source).map_err(|e| e.to_string())?;
        let workspace = Workspace::load(&root)?;
        let request = json!({"source":source,"uri":file_uri(&root.join("benchmark-consumer.lua")),"position":position,"syntax":syntax});
        projects.push((workspace, request));
    }
    if std::env::var_os("TYPEQL_BENCHMARK_REMOTE_ONLY").is_some() {
        let (workspace, request) = &projects[1];
        let started = Instant::now();
        let model = ModelBuilder::shared(workspace.clone())?;
        model.wait(|| false)?;
        eprintln!(
            "{}",
            json!({"remote_model_seconds":started.elapsed().as_secs_f64(),"host":model.host.stats()?})
        );
        let mut worker = Worker::default();
        worker.attach(model.clone());
        for _ in 0..5 {
            let started = Instant::now();
            worker.evaluate(&workspace.root, "hover", request.clone(), json!([]), None)?;
            eprintln!("hover_ms={}", started.elapsed().as_secs_f64() * 1000.);
        }
        drop(worker);
        model.shutdown();
        return Ok(());
    }
    let (native_workspace, native_request) = &projects[0];
    let started = Instant::now();
    let mut native = InProcess::start(native_workspace, interpreter)?;
    native.request("model", &json!({}))?;
    let native_model = started.elapsed().as_secs_f64();
    let (remote_workspace, remote_request) = &projects[1];
    let started = Instant::now();
    let model = ModelBuilder::shared(remote_workspace.clone())?;
    model.wait(|| false)?;
    let remote_model = started.elapsed().as_secs_f64();
    eprintln!(
        "{}",
        json!({"native_model_seconds":native_model,"remote_model_seconds":remote_model,"model_ratio":remote_model/native_model})
    );
    let mut remote = Worker::default();
    remote.attach(model.clone());
    remote.prepare(&remote_workspace.root, None);
    for _ in 0..3 {
        let a = native.request("hover", native_request)?;
        let b = remote.evaluate(
            &remote_workspace.root,
            "hover",
            remote_request.clone(),
            json!([]),
            None,
        )?;
        let a_text = contents(&a, &native_workspace.root)
            .replace(&file_uri(&native_workspace.library), "SDK");
        let b_text = contents(&b, &remote_workspace.root)
            .replace(&file_uri(&remote_workspace.library), "SDK");
        if a.is_null() || a_text != b_text {
            return Err("hover contents differ after normalizing project/SDK locations".into());
        }
    }
    let mut native_samples = Vec::new();
    let mut remote_samples = Vec::new();
    for _ in 0..samples {
        let start = Instant::now();
        native.request("hover", native_request)?;
        native_samples.push(start.elapsed().as_secs_f64() * 1000.);
        let start = Instant::now();
        remote.evaluate(
            &remote_workspace.root,
            "hover",
            remote_request.clone(),
            json!([]),
            None,
        )?;
        remote_samples.push(start.elapsed().as_secs_f64() * 1000.);
    }
    let native_p95 = p95(native_samples);
    let remote_p95 = p95(remote_samples);
    println!(
        "{}",
        json!({"baseline_revision":baseline_metadata["revision"],"samples":samples,"native_model_seconds":native_model,"remote_model_seconds":remote_model,"model_ratio":remote_model/native_model,"native_hover_p95_ms":native_p95,"remote_hover_p95_ms":remote_p95,"hover_ratio":remote_p95/native_p95,"host":model.host.stats()?})
    );
    drop(remote);
    model.shutdown();
    drop(model);
    drop(native);
    if remote_model > native_model * 1.2 || remote_p95 > native_p95 * 1.2 {
        return Err("EngineHost performance budget exceeded".into());
    }
    Ok(())
}
