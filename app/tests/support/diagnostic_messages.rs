use serde_json::Value;
use std::process::Output;

pub(crate) fn messages(errors: &Value) -> impl Iterator<Item = &str> {
    errors
        .as_array()
        .expect("diagnostic array")
        .iter()
        .map(|error| error["message"].as_str().expect("diagnostic message"))
}

pub(crate) fn has_error(report: &Value, expected: &str) -> bool {
    messages(&report["errors"]).any(|actual| actual == expected)
}

pub(crate) fn assert_cli_model_error(check: Output, sql: Output, expected: &str) {
    assert!(!check.status.success(), "{check:?}");
    let report = serde_json::from_slice(&check.stdout).unwrap();
    assert!(has_error(&report, expected), "{report}");

    assert!(!sql.status.success(), "{sql:?}");
    let stderr = String::from_utf8_lossy(&sql.stderr);
    let printed_report = stderr
        .trim_end()
        .strip_prefix("typeql-lsp: ")
        .expect("SQL command must report a model failure");
    let errors: Value =
        serde_json::from_str(printed_report).unwrap_or_else(|error| panic!("{error}: {stderr}"));
    assert!(messages(&errors).any(|actual| actual == expected), "{stderr}");
}
