//! Linked into app/examples/refresh_snowflake and typeql-dev's unit tests.
//! No query strings or SQL identifiers are accepted from the command line.
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::{env, fs, thread, time::Duration};

#[path = "cases.rs"]
mod cases;
#[path = "concurrent.rs"]
mod concurrent;
#[path = "fixtures.rs"]
mod fixtures;
#[path = "producer.rs"]
mod producer;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
type Rows = Vec<Vec<Option<String>>>;

pub struct Backend {
    pub query: fn(&str) -> std::result::Result<Rows, String>,
    pub hash_sql: fn(&str, u64, &str) -> std::result::Result<String, String>,
    pub carrier: fn(&str) -> Option<&'static str>,
}

fn require(condition: bool, message: &'static str) -> Result<()> {
    if !condition {
        eprintln!("R9 FAIL {message}");
        return Err(message.into());
    }
    Ok(())
}

pub fn run(backend: Backend, nonce: &str) -> Result<()> {
    let database = env::var("TYPEQL_REFRESH_TEST_DATABASE")?;
    require(
        !database.is_empty() && database == env::var("SNOWFLAKE_DATABASE")?,
        "database",
    )?;
    let tail = env::var_os("TYPEQL_R9_MIGRATION_TAIL").is_some();
    let active = env::var("SNOWFLAKE_SCHEMA")?;
    if active != "PUBLIC" {
        let current = env::current_dir()?;
        require(
            active.strip_prefix("TQ_R9_").is_some_and(|suffix| {
                suffix.len() == 32 && suffix.bytes().all(|c| c.is_ascii_hexdigit())
            }) && current.file_name() == Some(active.as_ref()),
            "isolated_schema",
        )?;
        let Some(package) = env::args_os().nth(1) else {
            return proxy(&backend);
        };
        let mut suite = Suite {
            backend,
            package: package.into(),
            dir: current,
            schema: active,
            tables: vec![
                "_TQ_RUNS".into(),
                "_TQ_APPROVALS".into(),
                "BATCHES".into(),
                "SCHEMAS".into(),
            ],
        };
        return suite.execute(tail);
    }
    let schema = format!("TQ_R9_{}", nonce.to_ascii_uppercase());
    let package = fs::canonicalize(env::args_os().nth(1).ok_or("missing package")?)?;
    let dir = env::current_dir()?.join(&schema);
    fs::create_dir(&dir)?;
    eprintln!("R9 START {schema}");
    // CREATE has no IF NOT EXISTS or OR REPLACE. Never drop a schema on
    // ambiguous creation, or when another run already owns its name.
    require(
        (backend.query)("SELECT CURRENT_DATABASE()")? == vec![vec![Some(database)]],
        "wrong_database",
    )?;
    let executable = env::current_exe()?;
    (backend.query)(&format!("CREATE TRANSIENT SCHEMA {schema}"))?;
    // Keep the supervisor on PUBLIC and the child on its own schema.
    // Even a crashed driver never delegates cleanup to the adapter.
    let result = Command::new(executable)
        .arg(&package)
        .current_dir(&dir)
        .env("SNOWFLAKE_SCHEMA", &schema)
        .status();
    let stopped = !dir.join("typeql.json").is_file()
        || Command::new(binary(&package, "typeql"))
            .current_dir(&dir)
            .env("TYPEQL_ROOT", &dir)
            .args(["owner", "stop"])
            .output()
            .is_ok_and(|output| output.status.success());
    let traces = fs::read_to_string(dir.join("queries")).unwrap_or_default();
    for line in traces.lines() {
        eprintln!("{line}");
    }
    (backend.query)(&format!("DROP SCHEMA {schema}"))?;
    if stopped {
        fs::remove_dir_all(&dir)?;
    }
    require(stopped, "owner_cleanup")?;
    require(result?.success(), "driver")?;
    require(traces.contains("query_id="), "missing_adapter_trace")?;
    if tail {
        eprintln!("R9 PASS migration_tail");
    } else {
        eprintln!("R9 PASS complete");
    }
    Ok(())
}

struct Suite {
    backend: Backend,
    package: PathBuf,
    dir: PathBuf,
    schema: String,
    tables: Vec<String>,
}

impl Suite {
    fn sql(&self, sql: &str) -> Result<Rows> {
        (self.backend.query)(sql).map_err(|_| "fixture query failed".into())
    }

    fn scalar(&self, sql: &str) -> Result<String> {
        let rows = self.sql(sql)?;
        require(rows.len() == 1 && rows[0].len() == 1, "scalar_shape")?;
        rows[0][0].clone().ok_or("unexpected null".into())
    }

    fn assertion(&self, label: &'static str, sql: &str) -> Result<()> {
        require(
            self.scalar(&format!("SELECT IFF(({sql}),1,0)"))? == "1",
            label,
        )?;
        eprintln!("R9 PASS {label}");
        Ok(())
    }

    fn publish(&self, dml: &str) -> Result<()> {
        self.sql(&transaction(dml))?;
        Ok(())
    }

    fn cli(&self) -> Command {
        let mut command = Command::new(binary(&self.package, "typeql"));
        command.current_dir(&self.dir);
        command
    }

    fn refresh(&self, target: &str, flags: &[&str]) -> Result<Command> {
        let mut command = self.cli();
        command.args(["refresh", target]).args(flags);
        if !flags.contains(&"--dialect") {
            command.args(["--dialect", "snowflake"]);
        }
        let scope = fs::read_to_string(self.dir.join("scope.json"))?;
        command
            .arg("--run")
            .arg(env::current_exe()?)
            .args(["--scope", "scope.json"])
            .env("TYPEQL_R9_SDK", &self.package)
            .env("TYPEQL_REFRESH_SCOPE", scope)
            .env("TYPEQL_REFRESH_DELIVERY", "coordinated")
            .env("TYPEQL_REFRESH_WRITERS", "serialized")
            .env("TYPEQL_REFRESH_BATCHES", format!("{}.BATCHES", self.schema))
            .env("TYPEQL_REFRESH_SOURCE_LAG_SECONDS", "0");
        Ok(command)
    }

    fn apply(&self, target: &str, flags: &[&str]) -> Result<Value> {
        self.invoke(self.refresh(target, flags)?, 0)
    }

    fn state(&self, lock_writes: u64) -> Result<Rows> {
        let terms = self
            .tables
            .iter()
            .map(|name| format!("SELECT '{name}',COUNT(*),HASH_AGG(*) FROM \"{name}\""))
            .collect::<Vec<_>>();
        self.sql(&format!("{} UNION ALL SELECT '_TQ_LOCK',COUNT(*),MAX(REV)-{lock_writes} FROM _TQ_LOCK ORDER BY 1", terms.join(" UNION ALL ")))
    }

    fn unchanged(&self, command: Command, status: i32) -> Result<Value> {
        let before = self.state(0)?;
        let report = self.invoke(command, status)?;
        require(self.state(0)? == before, "publication_changed")?;
        Ok(report)
    }

    fn rejected(&self, mut command: Command, reason: Rejection) -> Result<()> {
        let before = self.state(0)?;
        let output = command.output()?;
        require(
            output.status.code() == Some(1)
                && reason.matches(&output.stdout, &String::from_utf8_lossy(&output.stderr)),
            "unexpected_rejection",
        )?;
        // The check-input test injects two committed writes into a single
        // row. No publication or unrelated lock advance is permitted.
        let writes = if matches!(reason, Rejection::ChangedInput) {
            2
        } else {
            0
        };
        require(self.state(writes)? == before, "rejected_write")?;
        eprintln!("R9 PASS {reason:?}");
        Ok(())
    }

    fn invoke(&self, mut command: Command, status: i32) -> Result<Value> {
        let output = command.output()?;
        if output.status.code() != Some(status) {
            let report: Value = serde_json::from_slice(&output.stdout).unwrap_or_default();
            for action in ["unavailable", "migration_required", "full_required", "stop"] {
                if report["plan"]["action"] == action {
                    eprintln!("R9 FAIL {action}");
                }
            }
        }
        require(
            output.status.code() == Some(status),
            "unexpected_cli_status",
        )?;
        Ok(serde_json::from_slice(&output.stdout)?)
    }

    fn recover(&self, target: &str, original: &Value) -> Result<()> {
        let id = original["plan"]["plan_id"]
            .as_str()
            .ok_or("missing plan ID")?;
        let expected = if original["plan"]["request"]["discovery"]["available_through"].is_number()
        {
            3
        } else {
            0
        };
        let saved = self.unchanged(self.refresh(target, &["--recover", id])?, expected)?;
        require(
            saved["receipt"] == original["receipt"] && saved["plan"] == original["plan"],
            "archive",
        )
    }
}

#[derive(Debug)]
enum Rejection {
    Registry,
    ChangedManifest,
    Lag,
    Stop,
    ChangedInput,
    BeforeCommit,
    RevisionConflict,
    Dialect,
    Scope,
    TamperedValue,
    MissingAncestor,
}

fn attempted(stderr: &str) -> Option<&str> {
    stderr
        .lines()
        .find_map(|s| s.strip_prefix("refresh plan_id="))
        .filter(|s| s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()))
}

impl Rejection {
    fn matches(&self, stdout: &[u8], stderr: &str) -> bool {
        let report = serde_json::from_slice::<Value>(stdout).unwrap_or_default();
        let plan = &report["plan"];
        let writing = attempted(stderr).is_some();
        let unpublished = report["receipt"].is_null() && !writing;
        match self {
            Self::Lag => {
                unpublished
                    && plan["action"] == "unavailable"
                    && plan["diagnostics"].as_array().is_some_and(|ds| {
                        ds.iter()
                            .any(|d| d.as_str().is_some_and(|s| s.contains("exceeds max_lag")))
                    })
            }
            Self::Stop => unpublished && plan["schema_changes"][0]["decision"] == "stop",
            Self::Registry => {
                !writing
                    && (stderr.contains("registry: ")
                        || stderr.contains("refresh: invalid Snowflake refresh metadata"))
            }
            Self::ChangedManifest => {
                unpublished
                    && stderr.lines().any(|line| {
                        line.ends_with("registry: replay fingerprint mismatch at batch 11")
                    })
            }
            Self::ChangedInput => {
                writing
                    && (stderr.contains("stale: Snowflake")
                        || stderr.contains("changed Snowflake contents"))
            }
            Self::BeforeCommit => {
                writing && stderr.contains("Recovery failed") && stderr.contains("no committed run")
            }
            Self::RevisionConflict => writing && stderr.contains("check: "),
            Self::Dialect => {
                stderr.contains("Snowflake dialect required")
                    || stderr.contains("wrong release dialect")
            }
            Self::Scope => stderr.contains("Snowflake access scope mismatch"),
            Self::TamperedValue => stderr.contains("changed Snowflake contents"),
            Self::MissingAncestor => [
                "missing archived input publication",
                "broken publication chain",
                "missing writing run",
                "missing publication",
            ]
            .iter()
            .any(|s| stderr.contains(s)),
        }
    }
}

// Inspect the whole request, including check-only reads, ancestors and
// release targets. Dots can change the physical path even if quoted.
fn local_addresses(value: &Value, schema: &str) -> bool {
    match value {
        Value::Array(values) => values.iter().all(|v| local_addresses(v, schema)),
        Value::Object(object)
            if object.contains_key("database") || object.contains_key("table") =>
        {
            value["database"] == schema
                && value["table"].as_str().is_some_and(|name| {
                    !name.is_empty() && name.bytes().all(|c| c == b'_' || c.is_ascii_alphanumeric())
                })
        }
        Value::Object(object) => object.values().all(|v| local_addresses(v, schema)),
        _ => true,
    }
}

fn binary(package: &Path, name: &str) -> PathBuf {
    package
        .join("bin")
        .join(format!("{name}{}", env::consts::EXE_SUFFIX))
}

fn transaction(dml: &str) -> String {
    format!(
        "EXECUTE IMMEDIATE $$ BEGIN BEGIN TRANSACTION;
           UPDATE _TQ_LOCK SET REV=REV+1; {dml}; COMMIT; RETURN 'ok';
           EXCEPTION WHEN OTHER THEN ROLLBACK; RAISE; END; $$"
    )
}

// The CLI intentionally suppresses adapter stderr. Forward only query IDs
// via a private side channel, and preserve the original wire bytes.
fn proxy(backend: &Backend) -> Result<()> {
    let mut bytes = Vec::new();
    std::io::stdin().read_to_end(&mut bytes)?;
    let request: Value = serde_json::from_slice(&bytes)?;
    require(
        local_addresses(&request, &env::var("SNOWFLAKE_SCHEMA")?),
        "foreign_address",
    )?;
    let execute = request.get("execute").is_some();
    let root = PathBuf::from(env::var_os("TYPEQL_R9_SDK").ok_or("missing test SDK")?);
    let mode = env::var("TYPEQL_R9_MODE").unwrap_or_default();
    if execute && mode == "during_execute" {
        fs::write("executing", b"yes")?;
    }
    if execute && mode == "race" {
        let mine = if request["execute"]["request"]["full"] == true {
            "full"
        } else {
            "delta"
        };
        // Both CLI processes must bind before either sends Execute.
        fs::write(format!("{mine}.tmp"), &bytes)?;
        fs::rename(format!("{mine}.tmp"), mine)?;
        for _ in 0..1200 {
            if Path::new("full").exists() && Path::new("delta").exists() {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        require(
            Path::new("full").exists() && Path::new("delta").exists(),
            "writer_barrier",
        )?;
    }
    if execute && mode == "changed_check" {
        change_check(backend, "u7", "changed")?;
    }
    let mut child = Command::new(binary(&root, "typeql-refresh-snowflake"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let sent = child.stdin.take().unwrap().write_all(&bytes);
    let Output {
        status,
        stdout,
        stderr,
    } = child.wait_with_output()?;
    sent?;
    let mut trace = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open("queries")?;
    for line in String::from_utf8_lossy(&stderr).lines() {
        if line.starts_with("typeql-refresh-snowflake: query_id=") {
            trace.write_all(format!("{line}\n").as_bytes())?;
        }
    }
    if execute && mode == "changed_check" {
        change_check(backend, "changed", "u7")?;
        fs::write("mutated", b"yes")?;
    }
    if execute
        && mode == "lost"
        && status.success()
        && serde_json::from_slice::<Value>(&stdout)?["published"].is_object()
    {
        fs::write("lost", b"yes")?;
        return Ok(());
    }
    std::io::stdout().write_all(&stdout)?;
    require(status.success(), "adapter_exit")
}

fn change_check(backend: &Backend, before: &str, after: &str) -> Result<()> {
    let rows = (backend.query)(&format!(
        "EXECUTE IMMEDIATE $$ DECLARE affected NUMBER; BEGIN
        BEGIN TRANSACTION; UPDATE _TQ_LOCK SET REV=REV+1;
        UPDATE USER_HISTORY SET NAME='{after}' WHERE \"id\"=7 AND VERSION=1 AND NAME='{before}';
        affected:=SQLROWCOUNT; COMMIT; RETURN affected;
        EXCEPTION WHEN OTHER THEN ROLLBACK; RAISE; END; $$"
    ))?;
    require(rows == vec![vec![Some("1".into())]], "check_count")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn isolation_includes_nested_addresses() {
        let nested =
            |db: &str, t: &str| json!({"execute":{"check_reads":[[{"database":db,"table":t},[]]]}});
        assert!(local_addresses(&nested("S", "VAL_1"), "S"));
        assert!(!local_addresses(&nested("OTHER", "VAL_1"), "S"));
        assert!(!local_addresses(&nested("S", "X.VAL_1"), "S"));
    }
    #[test]
    fn rejected_launch_does_not_prove_a_rejected_publication() {
        assert!(Rejection::ChangedManifest
            .matches(b"", "registry: replay fingerprint mismatch at batch 11"));
        assert!(!Rejection::ChangedManifest.matches(b"", "registry: content hash mismatch"));
        assert!(!Rejection::Lag.matches(b"", "no SDK"));
        assert!(!Rejection::ChangedInput.matches(b"", "stale: Snowflake input"));
        let attempted = format!("refresh plan_id={}\nstale: Snowflake input", "a".repeat(64));
        assert!(Rejection::ChangedInput.matches(b"", &attempted));
        assert!(!Rejection::Scope.matches(b"", &attempted));
    }
}
