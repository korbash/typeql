//! Explicit real-database acceptance. Never run this from gate or check.
use crate::{sdk_store::check_revision, verify_binaries, Result};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::{env, fs, time::SystemTime};

const TEST_DB: &str = "TYPEQL_REFRESH_TEST_DATABASE";

// Compile the complete driver in local unit tests without linking the app
// or requiring a network connection.
#[cfg(test)]
#[allow(dead_code)]
mod suite;

fn test_database(value: &str) -> Result<&str> {
    if !value.starts_with(|c: char| c.is_ascii_uppercase())
        || value.len() > 255
        || !value
            .bytes()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
    {
        return Err(
            "set TYPEQL_REFRESH_TEST_DATABASE to a dedicated uppercase test database".into(),
        );
    }
    Ok(value)
}

pub(super) fn run(source: &Path, args: &[String]) -> Result<()> {
    let (path, tail) = match args {
        [path] => (path, false),
        [path, flag] if flag == "--migration-tail" => (path, true),
        _ => {
            return Err("usage: snowflake-refresh /path/to/packaged/sdk [--migration-tail]".into())
        }
    };
    let database = env::var(TEST_DB).unwrap_or_default();
    let database = test_database(&database)?;
    let package = fs::canonicalize(path)?;
    let manifest: Value = serde_json::from_slice(&fs::read(package.join("sdk.json"))?)?;
    let revision = manifest["revision"]
        .as_str()
        .ok_or("missing SDK revision")?;
    check_revision(revision)?;
    if manifest["development"] != false {
        return Err("snowflake-refresh requires a release package".into());
    }
    let checksums = fs::read(package.join("checksums.json"))?;
    verify_binaries(
        &package,
        revision,
        &format!("{:x}", Sha256::digest(checksums)),
    )?;
    // The test driver links the SDK's transport for fixture setup. Only the
    // selected package supplies the CLI and the actual refresh executor.
    let mut build = crate::cargo_command(source, "app", "build");
    for (name, _) in env::vars_os() {
        if name.to_string_lossy().starts_with("SNOWFLAKE_") {
            build.env_remove(name);
        }
    }
    crate::run(build.args(["--example", "refresh_snowflake"]))?;

    let directory = source.join("target/snowflake-refresh");
    fs::create_dir_all(&directory)?;
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_nanos();
    let path = directory.join(format!("{revision}-{nanos}-{}.log", std::process::id()));
    let mut journal = fs::File::create_new(&path)?;
    println!("Snowflake refresh journal: {}", path.display());
    writeln!(journal, "revision={revision} started_unix_ns={nanos}")?;
    let driver = source.join(format!(
        "app/target/debug/examples/refresh_snowflake{}",
        env::consts::EXE_SUFFIX
    ));
    let mut command = Command::new(driver);
    command.env_clear();
    for key in [
        "PATH",
        "HOME",
        "TMPDIR",
        "TEMP",
        "TMP",
        "SystemRoot",
        "SNOWFLAKE_ACCOUNT",
        "SNOWFLAKE_USER",
        "SNOWFLAKE_WAREHOUSE",
        "SNOWFLAKE_ROLE",
        "SNOWFLAKE_PRIVATE_KEY",
        "SNOWFLAKE_PRIVATE_KEY_PASSPHRASE",
    ] {
        if let Some(value) = env::var_os(key) {
            command.env(key, value);
        }
    }
    if tail {
        command.env("TYPEQL_R9_MIGRATION_TAIL", "1");
    }
    let mut child = command
        .arg(&package)
        .current_dir(directory)
        .env(TEST_DB, database)
        .env("SNOWFLAKE_DATABASE", database)
        .env("SNOWFLAKE_SCHEMA", "PUBLIC")
        .stderr(Stdio::piped())
        .stdout(Stdio::null())
        .stdin(Stdio::null())
        .spawn()?;
    // Keep driver messages, raw data, SQL and credentials out of the report.
    let mut ids = 0;
    let mut passed = false;
    let success_marker = if tail {
        "PASS migration_tail"
    } else {
        "PASS complete"
    };
    let stream = BufReader::new(child.stderr.take().unwrap());
    let logged = (|| -> Result<()> {
        for line in stream.lines() {
            let line = line?;
            if let Some(event) = report_event(&line) {
                if event.starts_with("query_id=") {
                    ids += 1;
                } else {
                    passed |= event == success_marker;
                    println!("{event}");
                }
                writeln!(journal, "{event}")?;
            }
        }
        Ok(())
    })();
    let status = child.wait()?;
    logged?;
    if !status.success() || !passed || ids == 0 {
        writeln!(journal, "result=FAIL")?;
        return Err("Snowflake refresh acceptance incomplete, see the last journal step".into());
    }
    if tail {
        writeln!(journal, "result=PASS_MIGRATION_TAIL queries={ids}")?;
    } else {
        writeln!(journal, "result=PASS queries={ids}")?;
    }
    Ok(())
}

fn report_event(line: &str) -> Option<&str> {
    if let Some(id) = line.strip_prefix("typeql-refresh-snowflake: query_id=") {
        return (id.len() == 36 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
            .then(|| line.strip_prefix("typeql-refresh-snowflake: ").unwrap());
    }
    if let Some(waiting) = line.strip_prefix("R9 WAITING query_id=") {
        return (waiting.len() == 36
            && waiting.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-'))
        .then(|| &line[3..]);
    }
    let event = line.strip_prefix("R9 ")?;
    let (kind, name) = event.split_once(' ')?;
    (matches!(kind, "START" | "PASS" | "FAIL")
        && !name.is_empty()
        && name.len() <= 80
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
    .then_some(event)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn database_must_be_explicit_and_unqualified() {
        for name in ["", " DB", "DB.S", "DB\"", "db", "DB;"] {
            assert!(test_database(name).is_err());
        }
        assert_eq!(test_database("TYPEQL_TEST_1").unwrap(), "TYPEQL_TEST_1");
    }
    #[test]
    fn log_rejects_raw_diagnostics() {
        let line = "typeql-refresh-snowflake: query_id=12345678-9abc-def0-1234-56789abcdef0";
        assert!(report_event(line).is_some());
        assert_eq!(
            report_event("R9 WAITING query_id=12345678-9abc-def0-1234-56789abcdef0"),
            Some("WAITING query_id=12345678-9abc-def0-1234-56789abcdef0")
        );
        assert_eq!(report_event("R9 WAITING query_id=invalid"), None);
        assert_eq!(report_event("R9 PASS release"), Some("PASS release"));
        for rejected in [
            format!("{line} raw data"),
            "R9 PASS release x".into(),
            "SNOWFLAKE_USER=x".into(),
        ] {
            assert_eq!(report_event(&rejected), None);
        }
    }
}
