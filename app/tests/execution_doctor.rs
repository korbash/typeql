use crate::temp_project::TempProject;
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
    let root = TempProject::new("typeql-execution-doctor");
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
}

#[test]
fn configuration_errors_name_key_and_source_and_affect_only_execution() {
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    // Each `check` starts a workspace owner; the guard stops it.
    let root = TempProject::new("typeql-execution-shape");
    fs::write(
        root.join("model.lua"),
        "local tq=require('typeql');tq.namespace('shape');return true",
    )
    .unwrap();
    let library = serde_json::to_string(sdk).unwrap();
    let descriptor = |execution: &str| {
        fs::write(
            root.join("typeql.json"),
            format!(r#"{{"library":{library},"entrypoint":"model","execution":{execution}}}"#),
        )
        .unwrap();
    };
    let check = || {
        Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
            .arg("check")
            .current_dir(&root)
            .env("TYPEQL_SELECTED_LAUNCHER", "test")
            .env("TYPEQL_STORE_FILE", ":memory:")
            .env("TYPEQL_EXPLORER_AUTOSTART", "0")
            .env("TYPEQL_EDITOR_BRIDGE", "0")
            .env_remove("TYPEQL_ROOT")
            .output()
            .unwrap()
    };
    let rows = "Некорректная настройка execution.max_rows (typeql.json): ожидается целое число от 1 до 100000";
    for (execution, expected) in [
        (r#"{"max_rows":"10"}"#, rows),
        (r#"{"max_rows":null}"#, rows),
        (r#"{"max_rows":2000.0}"#, rows),
        (r#"{"max_rows":1e3}"#, rows),
        (r#"{"max_rows":18446744073709551616}"#, rows),
        (r#"{"max_rows":1e400}"#, rows),
        // A typeql.json error is reported even when the environment overrides the key.
        (r#"{"attempts":0}"#, "Некорректная настройка execution.attempts (typeql.json): ожидается целое число от 1 до 10"),
        (
            r#"{"retries":3}"#,
            "Неизвестная настройка execution.retries (typeql.json): допустимы statement_timeout_seconds, wait_timeout_seconds, request_timeout_seconds, attempts, max_rows",
        ),
        (r#"[120]"#, "Некорректная настройка execution (typeql.json): ожидается объект"),
        ("null", "Некорректная настройка execution (typeql.json): ожидается объект"),
        (
            r#"{"max_rows":10,"max_rows":20}"#,
            "Повторная настройка execution.max_rows (typeql.json)",
        ),
    ] {
        descriptor(execution);
        assert_eq!(
            doctor(&root, &[("SNOWFLAKE_ATTEMPTS", "2")]),
            (1, json!({"error": expected})),
            "{execution}"
        );
        let checked = check();
        assert_eq!(
            checked.status.code(),
            Some(0),
            "{execution}: {}",
            String::from_utf8_lossy(&checked.stderr)
        );
    }
    descriptor("{}");
    let invalid_rows = "Некорректная настройка SNOWFLAKE_MAX_ROWS (.env.local): ожидается целое число от 1 до 100000";
    for (content, expected) in [
        (&b"SNOWFLAKE_MAX_ROWS=+50\n"[..], invalid_rows),
        (b"SNOWFLAKE_MAX_ROWS=\n", invalid_rows),
        (b"SNOWFLAKE_MAX_ROWS=00050\n", invalid_rows),
        (
            b"SNOWFLAKE_MAX_ROWS=\"12\n",
            "Не удалось прочитать .env.local: незакрытая кавычка \" в значении SNOWFLAKE_MAX_ROWS (строка 1)",
        ),
        (
            b"SNOWFLAKE_USER=caf\xe9\n",
            "Не удалось прочитать .env.local: файл не в кодировке UTF-8",
        ),
    ] {
        fs::write(root.join(".env.local"), content).unwrap();
        assert_eq!(
            doctor(&root, &[]),
            (1, json!({"error": expected})),
            "{}",
            String::from_utf8_lossy(content)
        );
    }
    fs::write(root.join(".env.local"), "SNOWFLAKE_MAX_ROWS=50\n").unwrap();
    assert_eq!(
        doctor(&root, &[]).1["max_rows"],
        json!({"value": 50, "source": ".env.local"})
    );
    fs::remove_file(root.join(".env.local")).unwrap();
    fs::create_dir(root.join(".env.local")).unwrap();
    assert_eq!(
        doctor(&root, &[]),
        (
            1,
            json!({"error": "Не удалось прочитать .env.local: это каталог, а не файл"})
        )
    );
}
