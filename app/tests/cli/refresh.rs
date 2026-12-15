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
use typeql_protocol::refresh::{
    fingerprint, InputSchema, ReleaseRequest, SchemaColumn, SchemaField, SchemaRegistry,
    HISTORY_VERSION,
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
User:declare("ingested_at", tq.Time)
local users = User:materialized_as {
    database = "dwh", table = "USERS",
    changes = {input = {database = "raw", table = "USERS"}},
}
users.ID = User.id
users.VERSION = User.version
users.INGESTED_AT = User.ingested_at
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

fn users_schema(plan: &Value) -> InputSchema {
    let (integer, text) = if plan["request"]["dialect"] == "snowflake" {
        ("NUMBER(38,0)", "VARCHAR")
    } else {
        ("INTEGER", "TEXT")
    };
    InputSchema {
        address: serde_json::from_value(plan["definition"]["input"].clone()).unwrap(),
        columns: [
            ("_batch_id", integer),
            ("_seq", integer),
            ("_op", text),
            ("ID", integer),
            ("VERSION", integer),
        ]
        .map(|(name, ty)| {
            (
                name.into(),
                SchemaColumn {
                    ty: ty.into(),
                    nullable: true,
                },
            )
        })
        .into(),
        fields: ["ID", "VERSION"]
            .map(|name| (name.into(), SchemaField::Column(name.into())))
            .into(),
    }
}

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
    for flags in [&[][..], &["--reset"]] {
        let plan = |profile: &[&str]| {
            let args = [&["refresh", "dwh.USERS", "--plan"][..], flags, profile].concat();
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
    let model = fs::read_to_string(dir.join("model.lua")).unwrap()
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
        assert!(!cli(&dir, &args).status.success());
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
fn refresh_requires_a_checked_discovery_and_a_matching_receipt() {
    let sqlite = exercise("sqlite", &[], None);
    let snowflake = exercise("snowflake", &["--dialect", "snowflake"], Some(&sqlite));
    assert_ne!(sqlite, snowflake);
}

fn exercise(dialect: &str, flags: &[&str], other_release: Option<&str>) -> String {
    let dir = project();
    let run = [RUN, flags].concat();
    let preview_args = [run.as_slice(), &["--plan"]].concat();
    let plan_only = success(cli(
        &dir,
        &[&["refresh", "dwh.USERS", "--plan"][..], flags].concat(),
    ));
    assert!(plan_only["plan"]["request"]["discovery"].is_null());
    assert!(plan_only["receipt"].is_null());
    assert!(!dir.join("request.json").exists());

    let scope = json!({"connection":"fixture", "role":"writer", "policy":"all"});
    let save = |path: &str, data: &Value| fs::write(dir.join(path), data.to_string()).unwrap();
    let mut invalid = scope.clone();
    invalid["password"] = json!("sensitive adapter data");
    save("scope.json", &invalid);
    assert!(!cli(&dir, &run).status.success());
    assert!(!dir.join("request.json").exists());

    save("scope.json", &scope);
    save("discovery.json", &json!({"error":"sensitive adapter data"}));
    assert!(!cli(&dir, &run).status.success());
    let captured = read_json(&dir, "discover.json");
    let plan = &captured["discover"];
    assert_eq!(plan["request"]["dialect"], dialect);
    assert_eq!(plan["request"]["scope"], scope);
    assert_eq!(plan["definition"], plan_only["plan"]["definition"]);
    let raw = json!({"address":plan["definition"]["input"],"generation":"source","version":1});
    let schema = users_schema(plan);
    let fingerprint = schema.fingerprint(&schema.address, 1);
    let schemas = SchemaRegistry {
        direct: true,
        previous: None,
        formats: [(1, schema)].into(),
        confirmations: Default::default(),
    };
    let discovery = json!({"discovered":{
        "version":plan["version"],"plan_id":plan["plan_id"],"scope":scope,
        "capabilities":{"transactions":true,"atomic_switch":false,"pinned_reads":true,"consistent_inputs":true},
        "pin":"fixture","now":20,"previous":null,"schemas":schemas,
        "intervals":[{
            "from":null, "to":raw, "ancestors":[], "definition":null, "history":true, "breaking":false, "lag":null,
            "batches":[{
                "batch_id":1,"kind":"snapshot","breaking":false,"rows":0,"published_at":10,
                "fingerprint":"empty","schema_version":1,"format":fingerprint
            }]
        }]
    }});
    for pointer in [
        "/discovered/capabilities/transactions",
        "/discovered/capabilities/pinned_reads",
        // Changing the physical layout invalidates the batch fingerprint.
        "/discovered/schemas/formats/1/columns/ID/nullable",
    ] {
        let mut tampered = discovery.clone();
        *tampered.pointer_mut(pointer).unwrap() = json!(false);
        save("discovery.json", &tampered);
        assert!(!cli(&dir, &run).status.success());
        assert!(!dir.join("execute.json").exists());
    }
    save("discovery.json", &discovery);
    let preview = success(cli(&dir, &preview_args));
    let bound = &preview["plan"];
    assert_ne!(plan["plan_id"], bound["plan_id"]);
    assert_eq!(bound["request"]["discovery"], discovery["discovered"]);
    assert!(preview["receipt"].is_null());
    assert!(!dir.join("execute.json").exists());

    let results: Vec<_> = bound["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|job| json!({"id":job["id"], "rows":0, "duration_us":null}))
        .collect();
    let mut reply = json!({"published":{
        "version":plan["version"],"plan_id":plan["plan_id"],"scope":scope,
        "definition":plan["definition"],"read_equations":bound["read_equations"],"predecessor":null,
        "publication":{"address":plan["definition"]["address"],"generation":"managed","version":1},
        "positions":[raw],"ancestors":[],"breaking":false,"completed_at":21,
        "counters":{"operations":0,"inserted":0,"updated":0,"deleted":0,"written":0,"rows_before":0,"rows_after":0,"duration_ms":0},
        "results":results
    }});
    save("receipt.json", &reply);
    let rejected = cli(&dir, &run);
    assert!(!rejected.status.success());
    assert!(rejected.stdout.is_empty());
    let executed = read_json(&dir, "execute.json");
    assert_eq!(executed["execute"]["request"]["dialect"], dialect);
    assert_eq!(executed["execute"], *bound);
    reply["published"]["plan_id"] = bound["plan_id"].clone();
    save("receipt.json", &reply);
    assert_eq!(success(cli(&dir, &run))["receipt"], reply["published"]);

    // An interrupted Execute and an explicit lookup both validate the sealed
    // v1 result. The same ID and scope cannot recover it under another profile.
    save(
        "recovered.json",
        &json!({"recovered":{"plan":bound,"receipt":reply["published"]}}),
    );
    save("interrupt", &Value::Null);
    assert_eq!(success(cli(&dir, &run))["receipt"], reply["published"]);
    let lookup = read_json(&dir, "recover.json");
    assert_eq!(lookup["recover"]["dialect"], dialect);
    assert_eq!(lookup["recover"]["version"], HISTORY_VERSION);
    let recover = ["--recover", bound["plan_id"].as_str().unwrap()];
    assert_eq!(
        success(cli(&dir, &[run.as_slice(), &recover].concat()))["plan"],
        *bound
    );
    assert_eq!(read_json(&dir, "request.json"), lookup);
    let other = if dialect == "sqlite" {
        "snowflake"
    } else {
        "sqlite"
    };
    assert!(!cli(&dir, &[RUN, &recover, &["--dialect", other]].concat())
        .status
        .success());

    // A v2 lookup must still check the receipt against the original v1 plan.
    let mut wrong_version = reply["published"].clone();
    assert_eq!(wrong_version["version"], 1);
    wrong_version["version"] = json!(HISTORY_VERSION);
    save(
        "recovered.json",
        &json!({"recovered":{"plan":bound,"receipt":wrong_version}}),
    );
    assert!(!cli(&dir, &[run.as_slice(), &recover].concat())
        .status
        .success());

    let release = verify_release(&dir, dialect, flags, &reply["published"], other_release);

    // A changed target between discovery and the bound request invalidates the plan.
    fs::remove_file(dir.join("execute.json")).unwrap();
    let model = fs::read_to_string(dir.join("model.lua")).unwrap();
    fs::write(
        dir.join("next-model"),
        model.replace("users.ID", "users.USER_ID"),
    )
    .unwrap();
    assert!(!cli(&dir, &run).status.success());
    assert!(!dir.join("execute.json").exists());
    release
}

fn verify_release(
    dir: &Path,
    dialect: &str,
    flags: &[&str],
    head: &Value,
    other: Option<&str>,
) -> String {
    let args = [&["refresh", "--verify-release"][..], &RUN[2..], flags].concat();
    assert!(!cli(dir, &args).status.success());
    let captured = read_json(dir, "request.json")["inspect_release"].clone();
    let request: ReleaseRequest = serde_json::from_value(captured.clone()).unwrap();
    assert_eq!(request.dialect, dialect);
    if dialect == "sqlite" {
        assert!(captured.get("dialect").is_none());
    }
    let release = json!({"release":{
        "version": request.version, "request_id":fingerprint(&request),
        "scope": request.scope, "pin":"fixture", "heads":[head],
        "publications":[{
            "publication":head["publication"], "definition":head["definition"],
            "positions":head["positions"], "read_equations":head["read_equations"]
        }]
    }});
    fs::write(dir.join("release.json"), release.to_string()).unwrap();
    let report = success(cli(dir, &args));
    assert_eq!(report["dialect"], dialect);
    let id = report["release_id"].as_str().unwrap();
    let verify = |id: &str| cli(dir, &[args.as_slice(), &["--expect", id]].concat());
    assert_eq!(success(verify(id)), report);
    if let Some(other) = other {
        assert!(!verify(other).status.success());
    }
    id.into()
}

#[test]
fn refresh_help_covers_read_only_requests_and_bounded_delivery() {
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
        "Exit code 3",
    ] {
        assert!(help.contains(phrase), "missing {phrase} in {help}");
    }
    assert!(!dir.join("request.json").exists());
}
