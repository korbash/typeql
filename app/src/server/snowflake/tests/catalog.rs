//! Compare the original owner packet, the CLI and the production server
//! bridge on one saved revision. No connection or runner is needed.
use super::{
    super::{Bridge, Live},
    Fixture,
};
use crate::{
    model_builder::ModelBuilder,
    saved::{self, SavedRequest},
    workspace::Workspace,
    workspace_owner,
};
use serde_json::Value;
use std::{fs, path::Path, process::Command};

mod explorer;

const MODEL: &str = r#"
local stations = tq.namespace("stations")
local store = tq.namespace("warehouse")
tq.set_default_namespace(stations)
tq.use(stations)
local function bind(table_, measurement)
    for k=1,40 do
        local key="signal_"..k
        table_[key] = measurement[key]
    end
end
for sensor=1,FAMILIES do
    local branch = tq.history{id=tq.Integer, revision=tq.Integer}
    local reading = branch(1)
    local channels = tq.namespace("channels_"..sensor)
    local fields = reading:with_namespace(channels)
    for k=1,40 do fields:declare("signal_"..k, tq.Integer | nil) end
    local name="Gauge_"..sensor
    local outputs=stations:with_fields_in(channels)
    outputs[name]=tq.one_of{reading,branch("deleted")}
    local all = stations[name]
    local event = all:with_namespace(channels)
    local source={database="EXAMPLE.LANDING",table=name}
    local log=all:materialized_as{database="EXAMPLE.STORE",table=name.."_Log",changes={input=source}}
    log.id=event.key.id.key[1]
    log.revision=event.revision
    log.FORMAT_ID=event.version
    log.SERIES=event.batch:with_namespace(channels).generation
    log.SEQUENCE_ID=event.batch:with_namespace(channels).batch_id
    bind(log,event)
    store[name.."_Log"]=log
    outputs[name.."_Now"]=all:current()
    local latest=stations[name.."_Now"]
    local view=latest:materialized_as{database="EXAMPLE.STORE",table=name,refresh={mode="incremental"}}
    local measurement=latest:with_namespace(channels)
    view.GAUGE_ID=measurement.id.key[1]
    bind(view,measurement)
    store[name]=view
end
"#;

struct Project(Workspace);

// Use the real saved compiler bridge, without an adapter, a running server
// or a pre-existing owner file. Then feed the exact output back to admission.
fn check_owner_plan(model: &std::sync::Arc<ModelBuilder>) {
    use super::super::{authority, Server};
    use serde_json::json;
    let mut f = Fixture::new();
    let slot = |id: &str| {
        serde_json::from_value(json!({
            "input":{"database":"EXAMPLE","schema":"LANDING"},
            "models":{"database":"EXAMPLE","schema":"STORE"},
            "tech":{"database":"PHYSICAL","schema":"TECH"},
            "slot":id.repeat(32)
        }))
        .unwrap()
    };
    f.config.snowflake = Some(vec![slot("a"), slot("b")]);
    let first = f.config.snowflake.as_ref().unwrap()[0].clone();
    let server = Server::with(
        &f.config,
        first.clone(),
        Live {
            config: f.config.clone(),
        },
    );
    f.build.build_id = crate::release::request(&f.config, model, None)
        .unwrap()
        .build;
    let value = server.owner_plan(model, &f.build, None).unwrap();
    assert_eq!(value["targets"].as_array().unwrap().len(), 4);
    assert_eq!(value["version"], 2);
    assert!(value.get("views").is_none());
    assert_eq!(value["input_registries"].as_array().unwrap().len(), 2);
    assert_eq!(value["control"].as_array().unwrap().len(), 8);
    assert_eq!(value["slots"].as_array().unwrap().len(), 2);
    assert_eq!(value["owner"].as_array().unwrap().len(), 2);
    assert!(!value.to_string().contains("_TQ_GUARDS"));
    for slot in value["slots"].as_array().unwrap() {
        let views = slot["views"].as_array().unwrap();
        assert_eq!(views.len(), 4);
        for view in views {
            let sql = view["ddl"].as_str().unwrap();
            assert!(sql.starts_with(r#"CREATE OR REPLACE VIEW "EXAMPLE"."STORE"."#));
            assert!(sql.contains(" COPY GRANTS AS SELECT "));
            assert_eq!(sql.matches(" FROM ").count(), 1);
            assert!(sql.contains(&format!("TQ_{}__", slot["slot"].as_str().unwrap())));
            for bad in ["SELECT *", "UNION", "WHERE", "JOIN", "TQ_SERVER_ACTIVE"] {
                assert!(!sql.contains(bad), "{sql}");
            }
        }
    }
    f.write_owner(value["owner"].clone());
    for slot in value["slots"].as_array().unwrap() {
        let id = slot["slot"].as_str().unwrap();
        let tables = slot["tables"].as_array().unwrap();
        assert_eq!(tables.len(), 12);
        assert_eq!(tables.iter().filter(|t| t["kind"] == "changes").count(), 4);
        assert_eq!(
            tables
                .iter()
                .filter(|t| t["kind"] == "history_registry")
                .count(),
            2
        );
        assert_eq!(tables.iter().filter(|t| t["kind"] == "archive").count(), 1);
        for t in tables {
            assert!(t["ddl"]
                .as_str()
                .unwrap()
                .starts_with(&format!(r#"CREATE TABLE "PHYSICAL"."TECH"."TQ_{id}__"#)));
            if t["kind"] == "target" {
                assert_eq!(
                    t["columns"]["UPDATED_AT"],
                    json!({"ty":"TIMESTAMP_TZ","nullable":false})
                );
                assert_eq!(t["columns"]["signal_1"]["nullable"], true);
            }
        }
        let spec = server.spec(model, &f.build, id).unwrap();
        authority::authorize(&f.config, &spec.layout, &spec.manifest, &spec.definitions).unwrap();
    }
    // Stress just the DDL renderer independently of model compilation.
    // Preserve both physical layouts while giving each family its own
    // target names and input. This also covers large JSON output.
    let spec = server
        .planned_spec(model, &f.build, first.slot().unwrap())
        .unwrap();
    let mut many = Vec::new();
    for n in 0..128 {
        for d in spec.definitions.values() {
            let mut item = d.clone();
            item.target.push_str(&format!("_{n}"));
            item.address.table.push_str(&format!("_{n}"));
            if let Some(input) = &mut item.input {
                input.table.push_str(&format!("_{n}"));
            }
            many.push(item);
        }
    }
    let large = super::super::provision::render(
        &f.build,
        &spec.request.ordinary,
        many.iter(),
        std::slice::from_ref(&first),
        false,
        &Default::default(),
    )
    .unwrap();
    assert_eq!(large["targets"].as_array().unwrap().len(), 512);
    assert_eq!(large["slots"][0]["tables"].as_array().unwrap().len(), 1282);
    assert_eq!(large["slots"][0]["views"].as_array().unwrap().len(), 512);
    let bytes = serde_json::to_vec(&large).unwrap();
    let owner: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(owner["owner"][0]["bindings"].as_array().unwrap().len(), 512);
    assert_eq!(
        owner["owner"][0]["bindings"][511]["writer"]["table"],
        many[511].address.table
    );
    let mut wrong = f.build.clone();
    wrong.build_id = "other".into();
    assert!(server.owner_plan(model, &wrong, None).is_err());
}

#[test]
fn view_catalog_separates_results_and_keeps_each_cut_private() {
    check_projections(false)
}
#[test]
fn logical_history_and_current_need_only_the_requested_result() {
    check_projections(true)
}
fn check_projections(logical: bool) {
    use super::super::Server;
    use serde_json::json;
    let root = std::env::temp_dir().join(format!("typeql-view-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    fs::write(root.join("typeql.json"), json!({"library":sdk}).to_string()).unwrap();
    let source = MODEL
        .replace("FAMILIES", "1")
        .replace("1,40", "1,1")
        .replace("tq.Integer | nil", "tq.String | nil")
        .replace(",changes=", ",view=true,changes=")
        .replace("refresh={mode=\"incremental\"}", "view=true")
        + r#"
stations.Selected=tq.dimension{key=tq.Integer}
local selected=stations.Selected
selected:declare("reading",tq.product{station=tq.String})
local alias=selected:materialized_as{database="EXAMPLE.STORE",table="Gauge_1",key={"GAUGE_ID"}}
alias.GAUGE_ID=selected.id.key[1]
alias.signal_1=selected.reading
alias:with_inverse(function(r) return r:filter(r.GAUGE_ID:eq(7)) end)
store.Selected=alias
"#;
    let source = if logical {
        MODEL.replace("FAMILIES","1").replace("1,40","1,2").replace("tq.Integer | nil","tq.String | nil")
            .replace(r#"all:materialized_as{database="EXAMPLE.STORE",table=name.."_Log",changes={input=source}}"#, "all:changes{input=source}")
            .replace(r#"refresh={mode="incremental"}"#,r#"refresh={mode="full"}"#)
            .replace("    bind(view,measurement)", "    view.VALUE=measurement.signal_1")
    } else {
        source
    };
    fs::write(root.join("gauges.lua"), source).unwrap();
    let report = root.join("active.lua");
    if logical {
        fs::write(
            &report,
            r#"
local n=tq.namespace("stations")
local channels=tq.namespace("channels_1")
tq.use(channels)
local C=n.Gauge_1_Now
local out=tq.file_namespace()
out.Active=C:filter(C.signal_2:eq("A"))
local active=out.Active:with_namespace(out)
active.device=out.Active.id.key[1]
return active
"#,
        )
        .unwrap();
        // signal_1 is covered by the ordinary materialization in the same
        // release. Only the signal_2 report needs the history route.
        fs::write(
            root.join("ordinary.lua"),
            fs::read_to_string(&report).unwrap().replace("signal_2", "signal_1"),
        )
        .unwrap();
    }
    let project = Project(Workspace::load(&root).unwrap());
    let model = ModelBuilder::shared(Workspace::load(&root).unwrap()).unwrap();
    let mut f = Fixture::new();
    let slot = |id: &str| {
        serde_json::from_value(json!({
            "input":{"database":"EXAMPLE","schema":"LANDING"},
            "models":{"database":"EXAMPLE","schema":"STORE"},
            "tech":{"database":"PHYSICAL","schema":"TECH"},
            "slot":id.repeat(32)
        }))
        .unwrap()
    };
    f.config.snowflake = Some(vec![slot("a"), slot("b")]);
    let first = f.config.snowflake.as_ref().unwrap()[0].clone();
    let server = Server::with(
        &f.config,
        first.clone(),
        Live {
            config: f.config.clone(),
        },
    );
    f.build.build_id = crate::release::request(&f.config, &model, None)
        .unwrap()
        .build;
    let required = json!({"type":"NUMBER(38,0)","nullable":false});
    let mut formats = vec![];
    for version in [0, 1] {
        let mut layout = json!({"id":required,"revision":required,"_batch_id":required});
        let mut columns = json!({"id":"id"});
        if version == 1 {
            layout["V"] = json!({"type":"VARCHAR","nullable":true});
            columns["signal_1"] = json!("V");
            if logical {
                layout["TAG"] = layout["V"].clone();
                columns["signal_2"] = json!("TAG");
            }
        }
        formats.push(json!({"source":"EXAMPLE.LANDING.Gauge_1","schema_version":version+1,"version":version,"input_table":format!("RAW_{version}"),"layout":layout,"columns":columns}));
    }
    let render = |schemas: &[Value]| {
        server.owner_plan(
            &model,
            &f.build,
            Some(&serde_json::to_vec(schemas).unwrap()),
        )
    };
    assert!(render(&formats[..1]).is_err());
    let mut invalid = formats.clone();
    invalid[1]["input_table"] = invalid[0]["input_table"].clone();
    assert!(render(&invalid).is_err());
    invalid[1]["input_table"] = json!("RAW_1");
    invalid[1]["layout"]["V"]["type"] = json!("NUMBER(38,0)");
    assert!(render(&invalid).is_err());
    let value = render(&formats).unwrap();
    // Allow offline operator tooling to consume this synthetic two-slot
    // example with --nocapture, without a pinned SDK or a warehouse.
    if std::env::var_os("TYPEQL_PRINT_VIEW_PLAN").is_some() {
        println!("SYNTHETIC_VIEW_PLAN={value}");
    }
    let expected = if logical { 1 } else { 2 };
    assert_eq!(value["logical_views"].as_array().unwrap().len(), expected);
    assert_eq!(
        value["targets"].as_array().unwrap().len(),
        usize::from(logical)
    );
    assert_eq!(value["ordinary"], json!([]));
    let mut incomplete = value["owner"].clone();
    if logical {
        incomplete[0]["bindings"][1]["view"]["definition"] = json!("wrong");
    } else {
        incomplete[0]["bindings"][1]["view"]["check"] = Value::Null;
    }
    f.write_owner(incomplete);
    assert!(server
        .spec(&model, &f.build, first.slot().unwrap())
        .is_err());
    f.write_owner(value["owner"].clone());
    let a = server
        .spec(&model, &f.build, first.slot().unwrap())
        .unwrap();
    let b = server.spec(&model, &f.build, &"b".repeat(32)).unwrap();
    let reuse =
        super::super::authority::reusable_histories(&f.config, &a.manifest, &b.manifest).unwrap();
    assert_eq!(reuse.len(), 1);
    if logical {
        // A forged dependency list must not authorize sharing a stale result.
        let mut bad = value["owner"].clone();
        let physical = bad[1]["bindings"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|m| m.get("result").is_some())
            .unwrap();
        assert!(!physical["result"]["reads"].as_array().unwrap().is_empty());
        physical["result"]["reads"] = json!([]);
        f.write_owner(bad);
        assert!(server.spec(&model, &f.build, &"b".repeat(32)).is_err());
        f.write_owner(value["owner"].clone());
        let mut retained = value.clone();
        super::super::routing::retain(&f.config, &mut retained, first.slot().unwrap()).unwrap();
        let other = &retained["slots"][1];
        assert_eq!(other["retained"].as_array().unwrap().len(), 1, "{other}");
        assert!(other["tables"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["kind"] != "target" && v["kind"] != "changes"));
        assert_eq!(other["views"], retained["slots"][0]["views"]);
        f.write_owner(retained["owner"].clone());
        let kept = server.spec(&model, &f.build, &"b".repeat(32)).unwrap();
        let names =
            super::super::authority::reusable_histories(&f.config, &a.manifest, &kept.manifest)
                .unwrap();
        assert_eq!(names.len(), 2);
        f.write_owner(value["owner"].clone());
    }
    let history = &a.definitions[&reuse[0]];
    assert!(history.history.is_some());
    let checks =
        super::super::authority::downstream_checks(&f.config, first.slot(), &history.address)
            .unwrap();
    assert_eq!(checks.len(), expected - 1);
    let mut mismatch = b.manifest.clone();
    mismatch
        .bindings
        .iter_mut()
        .find(|r| r.name == reuse[0])
        .unwrap()
        .definition = "modified".into();
    assert!(
        super::super::authority::reusable_histories(&f.config, &a.manifest, &mismatch)
            .unwrap()
            .is_empty()
    );
    for slot in value["slots"].as_array().unwrap() {
        let id = slot["slot"].as_str().unwrap();
        let tables = slot["tables"].as_array().unwrap();
        if logical {
            assert_eq!(slot["views"].as_array().unwrap().len(), 1);
            assert_eq!(tables.iter().filter(|t| t["kind"] == "target").count(), 1);
        } else {
            assert_eq!(tables.len(), 2);
            assert_eq!(slot["views"], json!([]));
        }
        let routes = crate::connectors::snowflake::inline::Routes::from_bytes(
            &serde_json::to_vec(&value["owner"]).unwrap(),
            id,
        )
        .unwrap();
        let guards = routes.guards().unwrap();
        assert_eq!(guards.len(), expected - 1);
        for guard in &guards {
            assert!(
                guard.contains("MAX(")
                    && guard.contains("RAW_0")
                    && guard.contains("RAW_1")
                    && guard.contains(&format!("TQ_{id}___TQ_PARTS"))
                    && !guard.contains("SYSTEM$TYPEOF"),
                "{guard}"
            );
            let sql = format!("SELECT * FROM {guard} validated");
            sqlparser::parser::Parser::parse_sql(&sqlparser::dialect::SnowflakeDialect {}, &sql)
                .unwrap_or_else(|e| panic!("{e}: {sql}"));
        }
        if logical {
            use typeql_core::read_model::{DisplayRequest, DisplayTarget};
            let manifest = if id == a.manifest.release {
                &a.manifest
            } else {
                &b.manifest
            };
            let display = DisplayRequest {
                selector: DisplayTarget::File {
                    path: crate::platform::normalized(&report),
                },
                scope: None,
                max_lag: None,
            };
            let saved::SavedReply::Compiled {
                projection,
                reads,
                local: None,
            } = model
                .execute_saved(
                    SavedRequest::CompileRelease {
                        request: Box::new(display),
                        manifest: Box::new(manifest.clone()),
                        predecessors: vec![],
                        database: "PHYSICAL".into(),
                    },
                    || false,
                )
                .unwrap()
            else {
                panic!("missing release read plan")
            };
            let template = projection["sql"].as_str().unwrap();
            assert!(!reads.is_empty());
            let sql = routes
                .display(template, &reads, &manifest.bindings, true)
                .unwrap();
            let mut wide = reads.clone();
            for read in &mut wide {
                read.columns = None;
            }
            let unpruned = routes
                .display(template, &wide, &manifest.bindings, true)
                .unwrap();
            assert!(unpruned.contains(r#"r."V""#));
            let mut unrelated = manifest.bindings.clone();
            unrelated
                .iter_mut()
                .find(|b| b.address == history.address)
                .unwrap()
                .definition = "wrong".into();
            assert!(routes.display(template, &reads, &unrelated, true).is_err());
            let mut unrelated = manifest.bindings.clone();
            unrelated
                .iter_mut()
                .find(|b| b.address != history.address)
                .unwrap()
                .definition = "unused".into();
            assert_eq!(
                routes.display(template, &reads, &unrelated, true).unwrap(),
                sql
            );
            let mut stale = reads.clone();
            stale[0].start += 1;
            assert!(routes
                .display(template, &stale, &manifest.bindings, true)
                .is_err());
            assert!(
                sql.contains("MAX(")
                    && sql.contains("RAW_0")
                    && sql.contains("RAW_1")
                    && sql.contains(&format!("TQ_{id}___TQ_PARTS"))
                    && sql.contains(r#"r."TAG""#)
                    && !sql.contains(r#"r."V""#)
                    && !sql.contains("__typeql_input")
                    && !sql.contains("TQ_SERVER_ACTIVE"),
                "{sql}"
            );
            sqlparser::parser::Parser::parse_sql(&sqlparser::dialect::SnowflakeDialect {}, &sql)
                .unwrap_or_else(|e| panic!("{e}: {sql}"));
            // Exercise the real CLI too. Only the detached local compiler
            // receives the slot argument, the WebQuery path uses its pin.
            let cli = |slot: Option<&str>| {
                let mut cmd = Command::new(crate::platform::worker_binary().unwrap());
                cmd.current_dir(&root)
                    .env("TYPEQL_SELECTED_LAUNCHER", "test")
                    .env("TYPEQL_EXPLORER_AUTOSTART", "0")
                    .env_remove("TYPEQL_STORE_FILE")
                    .env_remove("TYPEQL_ROOT")
                    .env_remove("TYPEQL_SNOWFLAKE_SLOT")
                    .env(
                        "TYPEQL_SNOWFLAKE_OWNER",
                        f.config.snowflake_owner.as_ref().unwrap(),
                    )
                    .args(["sql", "active.lua", "--json"]);
                if let Some(slot) = slot {
                    cmd.env("TYPEQL_SNOWFLAKE_SLOT", slot);
                }
                cmd.output().unwrap()
            };
            let output = cli(Some(id));
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            let cli_projection: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(
                cli_projection["result_columns"],
                projection["result_columns"]
            );
            assert!(cli_projection.get("reads").is_none());
            let local = cli_projection["sql"].as_str().unwrap();
            assert!(
                local.contains(&format!("TQ_{id}___TQ_PARTS"))
                    && local.contains("RAW_0")
                    && local.contains("RAW_1")
                    && !local.contains("__typeql_input")
                    && !local.contains(r#"r."V""#),
                "{local}"
            );
            if id == a.manifest.release {
                let no_slot = cli(None);
                assert!(
                    !no_slot.status.success()
                        && String::from_utf8_lossy(&no_slot.stderr)
                            .contains("TYPEQL_SNOWFLAKE_SLOT"),
                    "{no_slot:?}"
                );
            }
            replay_inline_prefix(&routes, &history.address, id, [local, &sql, &unpruned]);
            explorer::check(
                &root,
                f.config.snowflake_owner.as_deref().unwrap(),
                manifest,
                &sql,
            );
            let query = format!(
                r#"SELECT "s"."id" FROM "{}"."{}" AS "s""#,
                history.address.database, history.address.table
            );
            let sql = routes.expand(&query).unwrap();
            assert!(
                sql.contains("RAW_0")
                    && sql.contains("RAW_1")
                    && sql.contains("_TQ_PARTS")
                    && !sql.contains("signal_1")
                    && !sql.contains("TAG"),
                "{sql}"
            );
        } else {
            assert!(guards.iter().any(|g| g.contains("TRY_PARSE_JSON")));
            let sql = routes
                .expand(r#"SELECT "s"."GAUGE_ID" FROM "EXAMPLE"."STORE"."Gauge_1" AS "s""#)
                .unwrap();
            assert!(
                sql.contains("MAX(")
                    && sql.contains("RAW_0")
                    && sql.contains("RAW_1")
                    && !sql.contains("signal_1")
                    && !sql.contains(r#"r."V""#)
                    && !sql.contains("TQ_SERVER_ACTIVE"),
                "{sql}"
            );
        }
    }
    if logical {
        // Save after compilation but before consuming the slot proof.
        // The reply must still bind the first SQL to its own equations.
        let compile = || {
            use typeql_core::read_model::{DisplayRequest, DisplayTarget};
            let reply = model
                .execute_saved(
                    SavedRequest::CompileSql {
                        request: Box::new(DisplayRequest {
                            selector: DisplayTarget::File {
                                path: crate::platform::normalized(&report),
                            },
                            scope: None,
                            max_lag: None,
                        }),
                        budget_ms: None,
                        bind_slot: true,
                        statistics: None,
                    },
                    || false,
                )
                .unwrap();
            let saved::SavedReply::Compiled {
                projection,
                reads,
                local: Some((build, bindings)),
            } = reply
            else {
                panic!("missing local read plan")
            };
            assert_eq!(bindings.len(), 1);
            assert_eq!(bindings[0].address, history.address);
            (
                projection["sql"].as_str().unwrap().to_owned(),
                reads,
                build,
                bindings,
            )
        };
        let (sql, reads, build, bindings) = compile();
        let file = root.join("gauges.lua");
        let changed = fs::read_to_string(&file)
            .unwrap()
            .replace("log.FORMAT_ID=", "log.FORMAT_CODE=");
        fs::write(file, changed).unwrap();
        let (next_sql, _, next_build, next_bindings) = compile();
        assert_ne!(build, next_build);
        assert_ne!(sql, next_sql);
        let routes = crate::connectors::snowflake::inline::Routes::from_bytes(
            &serde_json::to_vec(&value["owner"]).unwrap(),
            &a.manifest.release,
        )
        .unwrap();
        assert!(routes.display(&sql, &reads, &bindings, false).is_ok());
        assert!(routes.display(&sql, &reads, &next_bindings, false).is_err());
    }
    drop(model);
    drop(project);
}

// Run the actual inline branch SQL in memory. Only the database qualifiers
// differ here. The old slot stops at batch 1, the new one includes a switch
// of tag and a tombstone. A future header and rows lacking a header must
// never join an accepted slot's exact part set.
fn replay_inline_prefix(
    routes: &crate::connectors::snowflake::inline::Routes,
    history: &typeql_protocol::refresh::Address,
    id: &str,
    displays: [&str; 3],
) {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    let parts = format!("TQ_{id}___TQ_PARTS");
    db.execute_batch(&format!(r#"
        ATTACH ':memory:' AS TECH;
        ATTACH ':memory:' AS LANDING;
        CREATE TABLE LANDING.RAW_1(id,revision,_batch_id,V,TAG);
        CREATE TABLE LANDING.RAW_0(id,revision,_batch_id);
        CREATE TABLE LANDING.BATCHES(SOURCE,BATCH_ID,PUBLISHED_AT);
        CREATE TABLE TECH."{parts}"(SOURCE,BATCH_ID,SCHEMA_VERSION);
        INSERT INTO LANDING.RAW_1 VALUES (7,1,1,'v1','A'),(7,2,2,'v2','B'),(7,4,4,'v4','ERROR'),(7,5,5,'v5','A');
        INSERT INTO LANDING.RAW_0 VALUES (7,3,3);
        INSERT INTO LANDING.BATCHES(SOURCE,BATCH_ID) SELECT 'EXAMPLE.LANDING.Gauge_1',column1 FROM (VALUES(1),(2),(3),(4));
        INSERT INTO TECH."{parts}" VALUES ('EXAMPLE.LANDING.Gauge_1',1,2),('EXAMPLE.LANDING.Gauge_1',5,2);
    "#)).unwrap();
    let sql = format!(
        r#"SELECT "id","revision","signal_2","FORMAT_ID" FROM "{}"."{}""#,
        history.database, history.table
    );
    let query = routes
        .expand(&sql)
        .unwrap()
        .replace(r#""EXAMPLE"."#, "")
        .replace(r#""PHYSICAL"."#, "");
    let check_displays = |expected: &[i64]| {
        for sql in displays {
            let query = sql
                .trim()
                .trim_end_matches(';')
                .replace(r#""EXAMPLE"."#, "")
                .replace(r#""PHYSICAL"."#, "");
            let mut statement = db
                .prepare(&query)
                .unwrap_or_else(|e| panic!("{e}: {query}"));
            let index = statement.column_index("device").unwrap();
            let values = statement
                .query_map([], |r| r.get::<_, i64>(index))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            assert_eq!(values, expected, "{query}");
        }
    };
    check_displays(&[7]);
    let selected = |tag: &str| {
        db.query_row(&format!(r#"SELECT COUNT(*) FROM (SELECT *,MAX(revision) OVER (PARTITION BY id) winner FROM ({query})) WHERE revision=winner AND "FORMAT_ID" IS NOT NULL AND "signal_2"=?1"#),[tag],|r|r.get::<_,i64>(0)).unwrap()
    };
    if id.starts_with('b') {
        db.execute_batch(&format!(
            r#"INSERT INTO TECH."{parts}" VALUES ('EXAMPLE.LANDING.Gauge_1',2,2)"#
        ))
        .unwrap();
        check_displays(&[]);
        assert_eq!((selected("A"), selected("B")), (0, 1));
        db.execute_batch(&format!(
            r#"INSERT INTO TECH."{parts}" VALUES ('EXAMPLE.LANDING.Gauge_1',3,1)"#
        ))
        .unwrap();
        check_displays(&[]);
        assert_eq!((selected("A"), selected("B")), (0, 0));
        // An application error is another model-defined state. It cannot
        // make an older tag visible when the filter follows current().
        db.execute_batch(&format!(
            r#"
            INSERT INTO TECH."{parts}" VALUES ('EXAMPLE.LANDING.Gauge_1',4,2);
        "#
        ))
        .unwrap();
        check_displays(&[]);
        assert_eq!((selected("A"), selected("B"), selected("ERROR")), (0, 0, 1));
    } else {
        assert_eq!((selected("A"), selected("B")), (1, 0));
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        if let Err(message) = workspace_owner::stop(&self.0) {
            eprintln!("owner cleanup failed: {message}");
            return;
        }
        fs::remove_dir_all(&self.0.root).unwrap();
    }
}

#[test]
fn cli_and_server_preserve_the_entire_owner_catalog() {
    // Set TYPEQL_CATALOG_FAMILIES=180 for the full, multi-frame stress case.
    let count = std::env::var("TYPEQL_CATALOG_FAMILIES").map_or(2, |v| v.parse::<usize>().unwrap());
    let root = std::env::temp_dir().join(format!("typeql-gauges-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let live = Live {
        config: Fixture::new().config.clone(),
    };
    let scope = &live.config.scope;
    fs::write(
        root.join("typeql.json"),
        serde_json::json!({"library":sdk}).to_string(),
    )
    .unwrap();
    fs::write(root.join("scope.json"), serde_json::to_vec(scope).unwrap()).unwrap();
    fs::write(
        root.join("gauges.lua"),
        MODEL.replace("FAMILIES", &count.to_string()),
    )
    .unwrap();
    let project = Project(Workspace::load(&root).unwrap());
    let slice = "sample-17";
    let query = SavedRequest::StatisticsManifest {
        scope: scope.clone(),
        slice: Some(slice.into()),
        registries: vec![],
    };
    let owner = workspace_owner::Client::connect(&project.0).unwrap();
    let mut reply = owner
        .call(query.workspace_method(), saved::wire(&query).unwrap())
        .unwrap();
    let original = &reply["value"];
    let compare = |packet: Value| {
        for (key, n) in [("checks", 318 * count), ("jobs", 137 * count)] {
            let expected = original[key].as_array().unwrap();
            let received = packet[key].as_array().unwrap();
            assert_eq!(expected.len(), n);
            assert_eq!(received.len(), n);
            assert!(
                expected
                    .iter()
                    .zip(received)
                    .all(|(a, b)| a["id"] == b["id"]),
                "{key} IDs changed"
            );
        }
        assert!(original == &packet, "catalog contents changed");
    };
    let model = ModelBuilder::shared(Workspace::load(&root).unwrap()).unwrap();
    if count == 2 {
        check_owner_plan(&model);
    }
    let server = live.statistics(&model, slice, vec![]).unwrap();
    compare(saved::wire(server).unwrap());
    let output = Command::new(crate::platform::worker_binary().unwrap())
        .current_dir(&root)
        .env("TYPEQL_SELECTED_LAUNCHER", "test")
        .env("TYPEQL_EXPLORER_AUTOSTART", "0")
        .env_remove("TYPEQL_STORE_FILE")
        .env_remove("TYPEQL_ROOT")
        .args([
            "data-tests",
            "--batch",
            "--scope",
            "scope.json",
            "--slice",
            slice,
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    eprintln!(
        "families={count} checks={} jobs={} bytes={}",
        318 * count,
        137 * count,
        output.stdout.len()
    );
    compare(serde_json::from_slice(&output.stdout).unwrap());
    if count == 2 {
        // A bad tail or stale envelope must never reach an adapter.
        let reject = |packet: Value, why: &str| {
            let error = query.decode_reply(packet).err().expect("invalid catalog");
            assert!(error.message.contains(why), "{error}");
        };
        let mut stale = reply.clone();
        stale["value"]["slice"] = "earlier".into();
        reject(stale, "Slice");
        let mut changed = reply.clone();
        changed["value"]["jobs"][273]["sql"] = "changed".into();
        reject(changed, "fingerprint");
        reply["value"]["checks"][635]["id"] = reply["value"]["checks"][0]["id"].clone();
        reject(reply, "duplicate check ID");
    }
}

#[test]
fn cli_and_server_propose_the_same_saved_refresh() {
    use typeql_protocol::refresh::RefreshRequest;

    let root = std::env::temp_dir().join(format!("typeql-proposal-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    fs::write(
        root.join("typeql.json"),
        serde_json::json!({"library":sdk}).to_string(),
    )
    .unwrap();
    fs::write(
        root.join("gauges.lua"),
        MODEL.replace("FAMILIES", "1").replace("1,40", "1,1"),
    )
    .unwrap();
    let project = Project(Workspace::load(&root).unwrap());
    let model = ModelBuilder::shared(Workspace::load(&root).unwrap()).unwrap();
    let live = Live {
        config: Fixture::new().config.clone(),
    };
    let request = RefreshRequest {
        target: "warehouse.Gauge_1".into(),
        dialect: "snowflake".into(),
        scope: Some(live.config.scope.clone()),
        discovery: None,
        full: false,
        reset: false,
    };
    let proposal = live.proposal(&model, &request.target).unwrap();
    let mut elapsed = std::time::Duration::ZERO;
    let cli = crate::cli::refresh::prepare_plan(&model, request, None, &mut elapsed).unwrap();
    assert_eq!(cli, proposal);
    drop(model);
    drop(project);
}

#[test]
fn managed_retry_discards_old_pins_and_does_not_retry_adapter_errors() {
    use typeql_protocol::refresh::{InputIssue, ReadStrategy, RefreshPlan};
    let template = Fixture::new().plan();
    let mut attempts = Vec::new();
    let result = crate::refresh::prepare(
        template.request.clone(),
        Some(|plan: &RefreshPlan| {
            let mut observed = template.request.discovery.clone().unwrap();
            observed.pin = plan.plan_id.clone();
            Ok(Some(observed))
        }),
        |request, base_only| {
            attempts.push((base_only, request.discovery.as_ref().map(|d| d.pin.clone())));
            assert!(attempts.len() <= 4);
            let mut plan = template.clone();
            plan.request = request.clone();
            plan.read_strategy = if base_only {
                ReadStrategy::BaseOnly
            } else {
                ReadStrategy::Managed
            };
            plan.plan_id = if base_only { "new" } else { "old" }.into();
            if !base_only && request.discovery.is_some() {
                plan.input_issue = Some(InputIssue::InconsistentLineage);
            }
            Ok(plan)
        },
    )
    .unwrap();
    assert_eq!(result.read_strategy, ReadStrategy::BaseOnly);
    assert_eq!(
        attempts,
        [
            (false, None),
            (false, Some("old".into())),
            (true, None),
            (true, Some("new".into())),
        ]
    );

    let mut candidate = template;
    candidate.read_strategy = ReadStrategy::Managed;
    let mut proposals = Vec::new();
    let refusal = crate::refresh::prepare(
        candidate.request.clone(),
        Some(|_: &RefreshPlan| Ok(None)),
        |request, base_only| {
            assert!(request.discovery.is_none());
            proposals.push(base_only);
            assert!(proposals.len() <= 2);
            Ok(candidate.clone())
        },
    )
    .unwrap_err();
    assert_eq!(refusal, "unexpected refresh discovery refusal");
    assert_eq!(proposals, [false, true]);
    let error = crate::refresh::prepare(
        candidate.request.clone(),
        Some(|_: &RefreshPlan| Err("adapter failed".into())),
        |_, base_only| {
            assert!(!base_only);
            Ok(candidate.clone())
        },
    )
    .unwrap_err();
    assert_eq!(error, "adapter failed");
}
