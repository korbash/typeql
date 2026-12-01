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
    messages(&report["errors"]).eq([expected])
}

pub(crate) fn assert_errors(report: &Value, expected: &[&str]) {
    assert_eq!(messages(&report["errors"]).collect::<Vec<_>>(), expected);
}

pub(crate) fn assert_cli_model_error(check: Output, sql: Output, expected: &[&str]) {
    assert_cli_model_error_with_check(check, sql, expected, expected);
}

pub(crate) fn assert_cli_model_error_with_check(
    check: Output,
    sql: Output,
    expected_check: &[&str],
    expected: &[&str],
) {
    assert!(!check.status.success(), "{check:?}");
    let report = serde_json::from_slice(&check.stdout).unwrap();
    assert_errors(&report, expected_check);

    assert!(!sql.status.success(), "{sql:?}");
    let stderr = String::from_utf8_lossy(&sql.stderr);
    let printed_report = stderr
        .trim_end()
        .strip_prefix("typeql-lsp: ")
        .expect("SQL command must report a model failure");
    let errors: Value =
        serde_json::from_str(printed_report).unwrap_or_else(|error| panic!("{error}: {stderr}"));
    assert_eq!(messages(&errors).collect::<Vec<_>>(), expected, "{stderr}");
}

#[test]
fn exact_diagnostics_reject_additional_errors() {
    let report = serde_json::json!({"errors": [
        {"message": "expected error"},
        {"message": "unexpected extra error"}
    ]});
    assert!(!has_error(&report, "expected error"));
}
