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
use typeql_protocol::refresh::{InputSchema, SchemaColumn, SchemaField, SchemaRegistry};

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
else
    cp request.json execute.json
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
    InputSchema {
        address: serde_json::from_value(plan["definition"]["input"].clone()).unwrap(),
        columns: [
            ("_batch_id", "INTEGER"),
            ("_seq", "INTEGER"),
            ("_op", "TEXT"),
            ("ID", "INTEGER"),
            ("VERSION", "INTEGER"),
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

#[test]
fn refresh_requires_a_checked_discovery_and_a_matching_receipt() {
    let dir = project();
    let plan_only = success(cli(&dir, &["refresh", "dwh.USERS", "--plan"]));
    assert!(plan_only["plan"]["request"]["discovery"].is_null());
    assert!(plan_only["receipt"].is_null());
    assert!(!dir.join("request.json").exists());

    let scope = json!({"connection":"fixture", "role":"writer", "policy":"all"});
    let save = |path: &str, data: &Value| fs::write(dir.join(path), data.to_string()).unwrap();
    let mut invalid = scope.clone();
    invalid["password"] = json!("sensitive adapter data");
    save("scope.json", &invalid);
    assert!(!cli(&dir, RUN).status.success());
    assert!(!dir.join("request.json").exists());

    save("scope.json", &scope);
    save("discovery.json", &json!({"error":"sensitive adapter data"}));
    assert!(!cli(&dir, RUN).status.success());
    let captured: Value =
        serde_json::from_slice(&fs::read(dir.join("discover.json")).unwrap()).unwrap();
    let plan = &captured["discover"];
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
        assert!(!cli(&dir, RUN).status.success());
        assert!(!dir.join("execute.json").exists());
    }
    save("discovery.json", &discovery);
    let preview = success(cli(&dir, &[RUN, &["--plan"]].concat()));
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
    let rejected = cli(&dir, RUN);
    assert!(!rejected.status.success());
    assert!(rejected.stdout.is_empty());
    let executed: Value =
        serde_json::from_slice(&fs::read(dir.join("execute.json")).unwrap()).unwrap();
    assert_eq!(executed["execute"], *bound);
    reply["published"]["plan_id"] = bound["plan_id"].clone();
    save("receipt.json", &reply);
    assert_eq!(success(cli(&dir, RUN))["receipt"], reply["published"]);

    // A changed target between discovery and the bound request invalidates the plan.
    fs::remove_file(dir.join("execute.json")).unwrap();
    let model = fs::read_to_string(dir.join("model.lua")).unwrap();
    fs::write(
        dir.join("next-model"),
        model.replace("users.ID", "users.USER_ID"),
    )
    .unwrap();
    assert!(!cli(&dir, RUN).status.success());
    assert!(!dir.join("execute.json").exists());
}

#[test]
fn refresh_help_covers_read_only_requests_and_bounded_delivery() {
    let dir = project();
    let output = cli(&dir, &["refresh", "--help"]);
    assert!(output.status.success(), "{output:?}");
    let help = String::from_utf8(output.stdout).unwrap();
    for phrase in [
        "--plan",
        "--recover PLAN_ID",
        "--verify-release [--expect ID]",
        "read-only",
        "Exit code 3",
    ] {
        assert!(help.contains(phrase), "missing {phrase} in {help}");
    }
    assert!(!dir.join("request.json").exists());
}
