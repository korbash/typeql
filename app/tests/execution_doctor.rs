use serde_json::{json, Value};
use std::{fs, path::Path, process::Command};

const VARIABLES: [&str; 5] = [
    "SNOWFLAKE_STATEMENT_TIMEOUT_SECONDS",
    "SNOWFLAKE_WAIT_TIMEOUT_SECONDS",
    "SNOWFLAKE_REQUEST_TIMEOUT_SECONDS",
    "SNOWFLAKE_ATTEMPTS",
    "SNOWFLAKE_MAX_ROWS",
];

fn doctor(root: &Path, process: &[(&str, &str)]) -> (i32, Value) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_typeql-lsp"));
    command
        .arg("doctor")
        .current_dir(root)
        .env("TYPEQL_SELECTED_LAUNCHER", "test")
        .env_remove("TYPEQL_ROOT");
    for name in VARIABLES {
        command.env_remove(name);
    }
    command.envs(process.iter().copied());
    let output = command.output().unwrap();
    let report = serde_json::from_slice::<Value>(&output.stdout).unwrap_or_else(|_| {
        panic!(
            "doctor printed no JSON: {}",
            String::from_utf8_lossy(&output.stderr)
        )
    });
    (output.status.code().unwrap(), report["execution"].clone())
}

#[test]
fn doctor_prints_each_effective_execution_limit_with_its_source() {
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let root =
        std::env::temp_dir().join(format!("typeql-execution-doctor-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&root).unwrap();
    fs::write(
        root.join("typeql.json"),
        json!({"library": sdk, "execution": {"statement_timeout_seconds": 300, "wait_timeout_seconds": 400}})
            .to_string(),
    )
    .unwrap();
    fs::write(root.join(".env.local"), "SNOWFLAKE_MAX_ROWS=500\n").unwrap();
    // PORT is not an execution limit and does not hide them.
    let (code, execution) = doctor(&root, &[("SNOWFLAKE_ATTEMPTS", "5"), ("PORT", "bad")]);
    assert_eq!(code, 0);
    assert_eq!(
        execution,
        json!({
            "statement_timeout_seconds": {"value": 300, "source": "typeql.json"},
            "wait_timeout_seconds": {"value": 400, "source": "typeql.json"},
            "request_timeout_seconds": {"value": 10, "source": "default"},
            "attempts": {"value": 5, "source": "environment"},
            "max_rows": {"value": 500, "source": ".env.local"}
        })
    );
    let (code, execution) = doctor(&root, &[("SNOWFLAKE_WAIT_TIMEOUT_SECONDS", "200")]);
    assert_eq!(code, 1);
    assert_eq!(
        execution,
        json!({"error": "Несогласованные настройки выполнения: wait_timeout_seconds = 200 (environment) должен быть не меньше statement_timeout_seconds + request_timeout_seconds + 5 = 315 (statement_timeout_seconds = 300 (typeql.json), request_timeout_seconds = 10 (default))"})
    );
    let (code, execution) = doctor(&root, &[("SNOWFLAKE_ATTEMPTS", "0")]);
    assert_eq!(code, 1);
    assert_eq!(
        execution,
        json!({"error": "Некорректная настройка SNOWFLAKE_ATTEMPTS (environment): ожидается целое число от 1 до 10"})
    );
    fs::remove_dir_all(root).unwrap();
}
