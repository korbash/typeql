//! Portable SDK build/check/package orchestration.
mod cache;
mod command;
mod diagnostics;
mod gate;
mod metrics;
mod sdk_store;
mod snowflake;
mod snowflake_refresh;
use command::{cargo_environment, run};
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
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
    run(cargo_command(sdk, project, operation).args(args))
}
fn cargo_command(sdk: &Path, project: &str, operation: &str) -> Command {
    let mut command = Command::new("cargo");
    command.current_dir(sdk).args([
        operation,
        "--manifest-path",
        &format!("{project}/Cargo.toml"),
    ]);
    command
}
fn server(profile: &str) -> String {
    format!("app/target/{profile}/typeql-lsp{}", env::consts::EXE_SUFFIX)
}
// Cargo target and installed name. Build, stage and verify the same set.
const RELEASE_BINARIES: [(&str, &str); 6] = [
    ("typeql-lsp", "typeql"),
    ("typeql-check", "typeql-check"),
    ("typeql-refresh-snowflake", "typeql-refresh-snowflake"),
    ("typeql-server", "typeql-server"),
    ("typeql-refresh-sqlite", "typeql-refresh-sqlite"),
    ("typeql-data-tests-sqlite", "typeql-data-tests-sqlite"),
];

fn build(sdk: &Path, release: bool) -> Result<()> {
    let mut build = cargo_command(sdk, "app", "build");
    if release {
        build.args(["--release", "--features", "sql-check"]);
        for (target, _) in RELEASE_BINARIES {
            build.args(["--bin", target]);
        }
        if let Some(revision) = [
            sdk_store::STAGE_REVISION,
            "TYPEQL_SOURCE_REVISION",
            "TANGLED_COMMIT_SHA",
        ]
        .into_iter()
        .find_map(|name| env::var(name).ok().filter(|value| !value.is_empty()))
        {
            sdk_store::check_revision(&revision)?;
            let package = RuntimeManifest::new(sdk, &revision)?;
            build.env("TYPEQL_EMBEDDED_SDK_REVISION", revision);
            build.env("TYPEQL_EMBEDDED_SDK_CHECKSUMS", package.digest());
        }
    } else {
        build.args(["--bin", "typeql-lsp"]);
    }
    run(&mut build)?;
    if release {
        let exe = env::consts::EXE_SUFFIX;
        for (target, installed) in RELEASE_BINARIES {
            copy(
                &sdk.join(format!("app/target/release/{target}{exe}")),
                &sdk.join(format!("bin/{installed}{exe}")),
            )?;
        }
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
fn sql_and_lua(sdk: &Path) -> Result<()> {
    cargo(sdk, "app", "test", &["--example", "sql_check"])?;
    let test = "lua_worker::sdk_specs::sdk_specs";
    run_exact_test(
        cargo_command(sdk, "app", "test").args([
            "--lib",
            test,
            "--",
            "--exact",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ]),
        test,
    )?;
    for manifest in [
        "spec.dimension_sql_fixtures",
        "spec.sql_suite",
        "spec.compile_sql_fixtures",
    ] {
        run(
            Command::new(sdk.join(format!("bin/typeql-check{}", env::consts::EXE_SUFFIX)))
                .current_dir(sdk)
                .env("TYPEQL_STORE_FILE", ":memory:")
                .arg(manifest),
        )?;
    }
    Ok(())
}
fn main() -> ExitCode {
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    // Artifact destinations below refer to native host builds. Reject Cargo
    // target overrides rather than silently installing a stale host binary.
    let result = (|| -> Result<()> {
        if env::var_os("CARGO_BUILD_TARGET").is_some() || env::var_os("CARGO_TARGET_DIR").is_some()
        {
            return Err("Use a native host build without CARGO_BUILD_TARGET/CARGO_TARGET_DIR for SDK installation".into());
        }
        match env::args().nth(1).as_deref() {
            Some("metrics") => metrics::run(sdk, &env::args().skip(2).collect::<Vec<_>>()),
            Some("package") => package(sdk),
            Some("debug") => build(sdk, false),
            Some("build") => build(sdk, true),
            Some("zed") => { diagnostics::prune(); zed(sdk) },
            Some("gate") => gate::check(sdk, false),
            Some("check") => gate::check(sdk, true),
            Some("cache") => cache::prune(sdk).map_err(Into::into),
            Some("sdk") => sdk_store::run(sdk, &env::args().skip(2).collect::<Vec<_>>()),
            Some("snowflake") => snowflake::run(sdk, &env::args().skip(2).collect::<Vec<_>>()),
            Some("snowflake-refresh") => snowflake_refresh::run(sdk, &env::args().skip(2).collect::<Vec<_>>()),
            _ => Err("usage: cargo run --manifest-path tools/typeql-dev/Cargo.toml -- debug|build|zed|gate|check|package|sdk|cache|metrics|snowflake|snowflake-refresh".into()),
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
    let revision = env::var("TYPEQL_SOURCE_REVISION")
        .or_else(|_| env::var("TANGLED_COMMIT_SHA"))
        .map_err(|_| {
            "Set TYPEQL_SOURCE_REVISION to the exact published source commit when packaging"
        })?;
    let dest = sdk.join(format!(
        "dist/typeql-{}-{}",
        env::consts::OS,
        env::consts::ARCH
    ));
    if dest.exists() {
        fs::remove_dir_all(&dest)?;
    }
    write_package(sdk, &dest, &revision)?;
    println!("{}", dest.display());
    Ok(())
}
const RUNTIME_TREES: [&str; 2] = ["lua", "web/dist/explorer"];

struct RuntimeManifest {
    metadata: Vec<u8>,
    checksums: Vec<u8>,
}

impl RuntimeManifest {
    fn new(sdk: &Path, revision: &str) -> Result<Self> {
        use sha2::{Digest, Sha256};
        if !sdk.join("web/dist/explorer/browser/index.html").is_file() {
            return Err("Build Angular assets before building a release package".into());
        }
        let mut metadata: serde_json::Value =
            serde_json::from_slice(&fs::read(sdk.join("sdk.json"))?)?;
        metadata["development"] = false.into();
        metadata["revision"] = revision.into();
        metadata["platform"] = format!("{}-{}", env::consts::OS, env::consts::ARCH).into();
        metadata["dependencies"] =
            serde_json::json!(["platform dynamic libraries (inspect with ldd/otool/dumpbin)"]);
        metadata.sort_all_objects();
        let metadata = serde_json::to_vec_pretty(&metadata)?;
        let mut manifest = std::collections::BTreeMap::new();
        manifest.insert(
            "sdk.json".to_owned(),
            format!("{:x}", Sha256::digest(&metadata)),
        );
        for item in RUNTIME_TREES {
            for path in package_files(sdk, item)? {
                let rel = path.strip_prefix(sdk)?.to_string_lossy().replace('\\', "/");
                manifest.insert(rel, format!("{:x}", Sha256::digest(fs::read(&path)?)));
            }
        }
        Ok(Self {
            metadata,
            checksums: serde_json::to_vec_pretty(&manifest)?,
        })
    }

    fn digest(&self) -> String {
        use sha2::{Digest, Sha256};
        format!("{:x}", Sha256::digest(&self.checksums))
    }
}

fn package_files(sdk: &Path, item: &str) -> Result<Vec<PathBuf>> {
    let path = sdk.join(item);
    let mut files = Vec::new();
    if path.is_file() {
        files.push(path);
    } else {
        walk(&path, &mut files)?;
    }
    files.retain(|file| crate_package_file(file));
    Ok(files)
}

/// The executable authenticates runtime resources. The store's SHA256SUMS
/// additionally covers the executables and editor extension.
fn write_package(sdk: &Path, dest: &Path, revision: &str) -> Result<()> {
    let package = RuntimeManifest::new(sdk, revision)?;
    let digest = package.digest();
    verify_binaries(sdk, revision, &digest)?;
    fs::create_dir_all(dest)?;
    for item in RUNTIME_TREES.into_iter().chain([
        "bin",
        "editors/zed/extension.wasm",
        "editors/zed/extension.toml",
    ]) {
        for path in package_files(sdk, item)? {
            copy(&path, &dest.join(path.strip_prefix(sdk)?))?;
        }
    }
    fs::write(dest.join("sdk.json"), package.metadata)?;
    fs::write(dest.join("checksums.json"), package.checksums)?;
    Ok(())
}

fn verify_binaries(sdk: &Path, revision: &str, digest: &str) -> Result<()> {
    for (_, name) in RELEASE_BINARIES {
        let binary = sdk.join(format!("bin/{name}{}", env::consts::EXE_SUFFIX));
        for (flag, expected) in [("--sdk-revision", revision), ("--sdk-checksums", digest)] {
            let output = Command::new(&binary).arg(flag).output()?;
            if !output.status.success()
                || String::from_utf8_lossy(&output.stdout).trim() != expected
            {
                return Err(format!(
                    "SDK {name} was not built for package revision {revision} ({flag})"
                )
                .into());
            }
        }
    }
    Ok(())
}

fn crate_package_file(path: &Path) -> bool {
    path.extension()
        .is_none_or(|ext| ext != "so" && ext != "dll" && ext != "rockspec")
}

fn run_exact_test(command: &mut Command, name: &str) -> Result<()> {
    cargo_environment(command);
    eprintln!("{command:?}");
    let output = command.stderr(Stdio::inherit()).output()?;
    io::stdout().write_all(&output.stdout)?;
    if !output.status.success() {
        return Err(format!("command failed: {}", output.status).into());
    }
    verify_exact_test(&String::from_utf8_lossy(&output.stdout), name)
}

fn verify_exact_test(stdout: &str, name: &str) -> Result<()> {
    let summary = stdout
        .lines()
        .rev()
        .find(|line| line.starts_with("test result:"));
    if summary
        .is_some_and(|line| line.starts_with("test result: ok. 1 passed; 0 failed; 0 ignored;"))
    {
        Ok(())
    } else {
        Err(format!(
            "Expected one passing test for {name}, found {}",
            summary.unwrap_or("no test summary")
        )
        .into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_test_verification_rejects_a_successful_run_with_no_matching_tests() {
        let name = "lua_worker::sdk_specs::sdk_specs";
        let passed = "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured;";
        let zero = "test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured;";
        verify_exact_test(passed, name).unwrap();
        let error = verify_exact_test(&format!("{passed}\n{zero}"), name).unwrap_err();
        assert!(error.to_string().contains(name));
        assert!(error.to_string().contains("0 passed"));
        assert!(verify_exact_test("", name).is_err());
    }

    #[test]
    fn deployment_names_only_packaged_executables() {
        // The server image holds the package at /opt/typeql/sdk. The chart,
        // its examples, the image check and the install guide may name there
        // only executables that every release builds, verifies and packages.
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut files = vec![root.join("docs/typeql-server-install.md")];
        walk(&root.join("deploy"), &mut files).unwrap();
        let prefix = "/opt/typeql/sdk/bin/";
        let mut named = 0;
        for file in &files {
            let text = fs::read_to_string(file).unwrap();
            for (at, _) in text.match_indices(prefix) {
                let name: String = text[at + prefix.len()..]
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                    .collect();
                // A shell variable is checked when its script runs.
                if name.is_empty() {
                    continue;
                }
                assert!(
                    RELEASE_BINARIES.iter().any(|&(_, packaged)| packaged == name),
                    "{} names {prefix}{name}, which no release packages",
                    file.display()
                );
                named += 1;
            }
        }
        assert!(named > 0, "no deployment file names a packaged executable");
        let build = fs::read_to_string(root.join("deploy/image/build.sh")).unwrap();
        let packaged = RELEASE_BINARIES.map(|(_, name)| name).join(" ");
        assert!(build
            .lines()
            .any(|line| line == format!("required=({packaged})")));
    }
}
