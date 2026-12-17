//! Drive the real CLI with a consumer that captures requests, then replays
//! controlled replies. No database or credentials are required.
use crate::temp_project::TempProject;
use serde_json::{json, Value};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Output},
};

fn project() -> TempProject {
    let dir = TempProject::new("refresh contract");
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    fs::write(dir.join("typeql.json"), json!({"library":sdk}).to_string()).unwrap();
    fs::write(
        dir.join("model.lua"),
        r#"
local dwh = tq.namespace("dwh")
tq.use(dwh)
tq.set_default_namespace(dwh)
dwh.User = tq.dimension()
local User = dwh.User
User:declare("id", tq.Integer, {inverse = true})
User:declare("version", tq.Integer)
local users = User:materialized_as {
    database = "dwh", table = "USERS", refresh={mode="full"},
}
users.ID = User.id
users.VERSION = User.version
dwh.USERS = users
"#,
    )
    .unwrap();
    let adapter = dir.join("adapter");
    fs::write(
        &adapter,
        r#"#!/bin/sh
set -eu
test "$#" = 0
echo "$SNOWFLAKE_PRIVATE_KEY" >&2
cat > request.json
if grep -q '^{"discover":' request.json; then
    cp request.json discover.json
    if test -f next-model; then mv next-model model.lua; fi
    cat discovery.json
elif grep -q '^{"recover":' request.json; then
    cp request.json recover.json
    cat recovered.json
elif grep -q '^{"inspect_release":' request.json; then
    cat release.json
else
    cp request.json execute.json
    if test -f interrupt; then exit 1; fi
    cat receipt.json
fi
"#,
    )
    .unwrap();
    fs::set_permissions(adapter, fs::Permissions::from_mode(0o700)).unwrap();
    dir
}

fn cli(dir: &Path, args: &[&str]) -> Output {
    let output = Command::new(env!("CARGO_BIN_EXE_typeql-lsp"))
        .args(args)
        .current_dir(dir)
        .env("TYPEQL_SELECTED_LAUNCHER", "test")
        .env_remove("TYPEQL_ROOT")
        .env("SNOWFLAKE_PRIVATE_KEY", "sensitive adapter data")
        .output()
        .unwrap();
    for stream in [&output.stdout, &output.stderr] {
        assert!(!String::from_utf8_lossy(stream).contains("sensitive adapter data"));
    }
    output
}

fn success(output: Output) -> Value {
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stderr),
        String::from_utf8_lossy(&output.stdout)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

const RUN: &[&str] = &[
    "refresh",
    "dwh.USERS",
    "--run",
    "./adapter",
    "--scope",
    "scope.json",
];

fn read_json(dir: &Path, file: &str) -> Value {
    serde_json::from_slice(&fs::read(dir.join(file)).unwrap()).unwrap()
}

#[test]
fn invalid_or_repeated_dialect_never_launches_the_adapter() {
    let dir = project();
    fs::write(
        dir.join("scope.json"),
        r#"{"connection":"snowflake","role":"writer","policy":"all"}"#,
    )
    .unwrap();
    for target in ["dwh.USERS", "--verify-release"] {
        for flags in [
            &["--dialect"][..],
            &["--dialect", "unknown"],
            &["--dialect", "sqlite", "--dialect", "snowflake"],
        ] {
            let args = [&["refresh", target][..], &RUN[2..], flags].concat();
            assert!(!cli(&dir, &args).status.success());
            assert!(!dir.join("request.json").exists());
        }
    }
}

#[test]
fn dialect_seals_static_plans_even_without_sql() {
    let dir = project();
    {
        let plan = |profile: &[&str]| {
            let args = [&["refresh", "dwh.USERS", "--plan"][..], profile].concat();
            success(cli(&dir, &args))["plan"].clone()
        };
        let default = plan(&[]);
        assert_eq!(default, plan(&["--dialect", "sqlite"]));
        let other = plan(&["--dialect", "snowflake"]);
        assert_eq!(other["request"]["dialect"], "snowflake");
        assert_eq!(other["jobs"], json!([]));
        assert_ne!(default["plan_id"], other["plan_id"]);
    }
    assert!(!dir.join("request.json").exists());
}

#[test]
fn full_retry_keeps_the_profile_when_discovering_fresh_base_inputs() {
    let dir = project();
    let model = fs::read_to_string(dir.join("model.lua"))
        .unwrap()
        .replace(r#", refresh={mode="full"}"#, "")
        + r#"
local Versions = User.version:image{"v"}
Versions.total = User.id:sum{by=User.version}
dwh.Versions = Versions
local totals = Versions:materialized_as{
    database="dwh", table="TOTALS", refresh={mode="incremental"}}
totals.ID = Versions.v
totals.TOTAL = Versions.total
dwh.TOTALS = totals
local display = Versions:materialized_as{
    database="dwh", table="DISPLAY", refresh={mode="incremental"}}
display.ID = Versions.v
display.TXT = Versions.total:to_string()
dwh.DISPLAY = display
"#;
    fs::write(dir.join("model.lua"), model).unwrap();
    let scope = json!({"connection":"fixture", "role":"writer", "policy":"all"});
    fs::write(dir.join("scope.json"), scope.to_string()).unwrap();
    let discover = |response: Value| {
        fs::write(dir.join("discovery.json"), response.to_string()).unwrap();
        let args = [
            &[
                "refresh",
                "dwh.DISPLAY",
                "--dialect",
                "snowflake",
                "--full",
                "--plan",
            ][..],
            &RUN[2..],
        ]
        .concat();
        let output = cli(&dir, &args);
        assert!(!output.status.success(), "{output:?}");
        read_json(&dir, "discover.json")["discover"].clone()
    };
    let managed = discover(json!({"error":"refresh: capture"}));
    assert_eq!(managed["read_strategy"], "managed");
    // Only the first proposal matches the refusal. The adapter has no
    // valid discovery for the second one, so planning stops before Execute.
    let base = discover(json!({"unavailable":{
        "plan_id":managed["plan_id"],"scope":scope,"reason":"missing_input"
    }}));
    assert_eq!(base["read_strategy"], "base_only");
    assert_ne!(base["plan_id"], managed["plan_id"]);
    assert_eq!(base["request"], managed["request"]);
    assert_eq!(base["request"]["dialect"], "snowflake");
    assert_eq!(base["request"]["full"], true);
    assert!(!dir.join("execute.json").exists());
}

#[test]
fn refresh_help_covers_read_only_requests_and_history_transfer() {
    let dir = project();
    let output = cli(&dir, &["refresh", "--help"]);
    assert!(output.status.success(), "{output:?}");
    let help = String::from_utf8(output.stdout).unwrap();
    for phrase in [
        "--plan",
        "--dialect sqlite|snowflake",
        "--recover PLAN_ID",
        "--verify-release [--expect ID]",
        "read-only",
        "preserve accepted history",
    ] {
        assert!(help.contains(phrase), "missing {phrase} in {help}");
    }
    assert!(!dir.join("request.json").exists());
}
