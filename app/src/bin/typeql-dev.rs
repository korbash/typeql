//! Portable SDK build/check/package orchestration, enabled only for development.
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
fn run(command: &mut Command) -> Result<()> {
    eprintln!("{command:?}");
    let status = command.status()?;
    if !status.success() {
        return Err(format!("command failed: {status}").into());
    }
    Ok(())
}
fn copy(source: &Path, destination: &Path) -> Result<()> {
    fs::create_dir_all(destination.parent().unwrap())?;
    let temporary = destination.with_extension("typeql-tmp");
    // Unix rename atomically replaces a running executable. Windows does not
    // allow replacing a loaded DLL/executable: report that error to the caller.
    let result = fs::copy(source, &temporary).and_then(|_| fs::rename(&temporary, destination));
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result?;
    Ok(())
}
fn cargo(sdk: &Path, project: &str, operation: &str, args: &[&str]) -> Result<()> {
    run(Command::new("cargo")
        .current_dir(sdk)
        .args([
            operation,
            "--manifest-path",
            &format!("{project}/Cargo.toml"),
        ])
        .args(args))
}
fn native(sdk: &Path) -> Result<()> {
    cargo(sdk, "core", "build", &["--release"])?;
    let artifact = format!(
        "{}typeql_core{}",
        env::consts::DLL_PREFIX,
        env::consts::DLL_SUFFIX
    );
    copy(
        &sdk.join("core/target/release").join(artifact),
        &sdk.join(native_module()),
    )
}
fn native_module() -> &'static str {
    if cfg!(windows) {
        "lua/typeql/_native.dll"
    } else {
        "lua/typeql/_native.so"
    }
}
fn server(profile: &str) -> String {
    format!("app/target/{profile}/typeql-lsp{}", env::consts::EXE_SUFFIX)
}
fn build(sdk: &Path, release: bool) -> Result<()> {
    native(sdk)?;
    cargo(
        sdk,
        "app",
        "build",
        if release {
            &["--release", "--bin", "typeql-lsp"]
        } else {
            &["--bin", "typeql-lsp"]
        },
    )?;
    if release {
        copy(
            &sdk.join(server("release")),
            &sdk.join(format!("bin/typeql{}", env::consts::EXE_SUFFIX)),
        )?;
        cargo(
            sdk,
            "app",
            "build",
            &[
                "--release",
                "--features",
                "sql-check",
                "--bin",
                "typeql-check",
            ],
        )?;
        copy(
            &sdk.join(format!(
                "app/target/release/typeql-check{}",
                env::consts::EXE_SUFFIX
            )),
            &sdk.join(format!("bin/typeql-check{}", env::consts::EXE_SUFFIX)),
        )?;
    }
    Ok(())
}
fn zed(sdk: &Path) -> Result<()> {
    build(sdk, true)?;
    cargo(
        sdk,
        "editors/zed",
        "build",
        &["--release", "--target", "wasm32-wasip2"],
    )?;
    copy(
        &sdk.join("editors/zed/target/wasm32-wasip2/release/typeql_zed.wasm"),
        &sdk.join("editors/zed/extension.wasm"),
    )
}
fn lua() -> Result<std::ffi::OsString> {
    let candidates = env::var_os("TYPEQL_LUA")
        .or_else(|| env::var_os("LUA"))
        .map(|v| vec![v])
        .unwrap_or_else(|| ["lua5.4", "lua54", "lua"].map(Into::into).to_vec());
    for candidate in &candidates {
        if Command::new(candidate)
            .args(["-e", "assert(_VERSION == 'Lua 5.4')"])
            .output()
            .is_ok_and(|o| o.status.success())
        {
            return Ok(candidate.clone());
        }
    }
    Err(format!("Lua 5.4 is required; set TYPEQL_LUA (tried {candidates:?})").into())
}
fn walk(directory: &Path, files: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            walk(&entry.path(), files)?;
        } else {
            files.push(entry.path());
        }
    }
    Ok(())
}
fn test(sdk: &Path) -> Result<()> {
    // Integration fixtures use the debug syntax helper and Rust HTTP server.
    // Do not rebuild this running development tool (notably on Windows).
    cargo(sdk, "app", "build", &["--bin", "typeql-lsp", "--examples"])?;
    let lua = lua()?;
    let mut files = Vec::new();
    for directory in ["lua", "spec", "examples"] {
        walk(&sdk.join(directory), &mut files)?;
    }
    files.push(sdk.join("typeql-scm-1.rockspec"));
    for file in files
        .into_iter()
        .filter(|p| p.extension().is_some_and(|e| e == "lua" || e == "rockspec"))
    {
        // loadfile compiles without executing the chunk, on stock Lua 5.4.
        run(Command::new(&lua)
            .current_dir(sdk)
            .args(["-e", "assert(loadfile(arg[0])); os.exit(0)", "--"])
            .arg(file))?;
    }
    cargo(sdk, "protocol", "test", &[])?;
    cargo(sdk, "core", "test", &[])?;
    cargo(sdk, "app", "test", &[])?;
    cargo(sdk, "app", "test", &["--example", "sql_check"])?;
    for args in [
        &["spec/run.lua"][..],
        &["examples/dimensions/main.lua", "--check"],
        &["examples/dimensions/builtins.lua", "--check"],
    ] {
        run(Command::new(sdk.join(server("release")))
            .current_dir(sdk)
            .arg("--run")
            .args(args)
            .env("TYPEQL_STORE_FILE", ":memory:")
            .env("TYPEQL_LUA", &lua))?;
    }
    run(Command::new("cargo")
        .current_dir(sdk)
        .args([
            "run",
            "--manifest-path",
            "app/Cargo.toml",
            "--example",
            "sql_check",
            "--",
        ])
        .arg(sdk)
        .arg("spec/dimension_sql_fixtures.lua")
        .env("TYPEQL_STORE_FILE", ":memory:")
        .env("TYPEQL_LUA", &lua)
        .env("LUA", lua))?;
    run(
        Command::new(sdk.join(format!("bin/typeql-check{}", env::consts::EXE_SUFFIX)))
            .current_dir(sdk)
            .env("TYPEQL_STORE_FILE", ":memory:")
            .arg("spec.sql_suite"),
    )
}
fn main() -> ExitCode {
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    // Artifact destinations below refer to native host builds. Reject Cargo
    // target overrides rather than silently installing a stale host binary.
    let result = (|| -> Result<()> {
        if env::var_os("CARGO_BUILD_TARGET").is_some() || env::var_os("CARGO_TARGET_DIR").is_some()
        {
            return Err("Use a native host build without CARGO_BUILD_TARGET/CARGO_TARGET_DIR for SDK installation".into());
        }
        match env::args().nth(1).as_deref() {
            Some("package") => package(sdk),
            Some("native") => native(sdk),
            Some("debug") => build(sdk, false),
            Some("build") => build(sdk, true),
            Some("zed") => zed(sdk),
            Some("check") => { build(sdk,true)?; test(sdk) },
            _ => Err("usage: cargo run --manifest-path app/Cargo.toml --features dev --bin typeql-dev -- native|debug|build|zed|check|package".into()),
        }
    })();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
fn package(sdk: &Path) -> Result<()> {
    zed(sdk)?;
    if !sdk.join("web/dist/explorer/browser/index.html").is_file() {
        return Err("Build Angular assets before packaging".into());
    }
    let dest = sdk.join(format!(
        "dist/typeql-{}-{}",
        env::consts::OS,
        env::consts::ARCH
    ));
    if dest.exists() {
        fs::remove_dir_all(&dest)?;
    }
    fs::create_dir_all(&dest)?;
    // app enables serde_json/preserve_order; keep package manifests sorted as
    // they were in the standalone build crate, independent of directory order.
    let mut manifest = std::collections::BTreeMap::new();
    use sha2::{Digest, Sha256};
    for item in [
        "lua",
        "bin",
        "sdk.json",
        "web/dist/explorer",
        "editors/zed/extension.wasm",
        "editors/zed/extension.toml",
    ] {
        let p = sdk.join(item);
        let mut files = vec![];
        if p.is_file() {
            files.push(p)
        } else {
            walk(&p, &mut files)?;
        }
        for path in files {
            let rel = path.strip_prefix(sdk)?;
            copy(&path, &dest.join(rel))?;
            manifest.insert(
                rel.to_string_lossy().replace('\\', "/"),
                serde_json::json!(format!("{:x}", Sha256::digest(fs::read(&path)?))),
            );
        }
    }
    let mut metadata: serde_json::Value =
        serde_json::from_slice(&fs::read(dest.join("sdk.json"))?)?;
    metadata["development"] = serde_json::json!(false);
    metadata["revision"] = serde_json::json!(env::var("TYPEQL_SOURCE_REVISION")
        .or_else(|_| env::var("TANGLED_COMMIT_SHA"))
        .map_err(|_| {
            "Set TYPEQL_SOURCE_REVISION to the exact published source commit when packaging"
        })?);
    metadata["platform"] = serde_json::json!(format!("{}-{}", env::consts::OS, env::consts::ARCH));
    metadata["dependencies"] = serde_json::json!([
        "Lua 5.4 shared runtime",
        "platform dynamic libraries (inspect with ldd/otool/dumpbin)"
    ]);
    metadata.sort_all_objects();
    fs::write(dest.join("sdk.json"), serde_json::to_vec_pretty(&metadata)?)?;
    manifest.insert(
        "sdk.json".into(),
        serde_json::json!(format!(
            "{:x}",
            Sha256::digest(fs::read(dest.join("sdk.json"))?)
        )),
    );
    fs::write(
        dest.join("checksums.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    println!("{}", dest.display());
    Ok(())
}
