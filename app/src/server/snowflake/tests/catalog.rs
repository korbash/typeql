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
    log.id=event.id
    log.revision=event.revision
    log.FORMAT_ID=event.version
    log.SERIES=event.batch:with_namespace(channels).generation
    log.SEQUENCE_ID=event.batch:with_namespace(channels).id
    bind(log,event)
    store[name.."_Log"]=log
    outputs[name.."_Now"]=all:current()
    local latest=stations[name.."_Now"]
    local view=latest:materialized_as{database="EXAMPLE.STORE",table=name,refresh={mode="incremental"}}
    local measurement=latest:with_namespace(channels)
    view.GAUGE_ID=measurement.id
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
    assert_eq!(value["views"].as_array().unwrap().len(), 6);
    assert_eq!(value["input_registries"].as_array().unwrap().len(), 2);
    assert_eq!(value["control"].as_array().unwrap().len(), 8);
    assert_eq!(value["slots"].as_array().unwrap().len(), 2);
    assert_eq!(value["owner"].as_array().unwrap().len(), 2);
    assert!(!value.to_string().contains("_TQ_GUARDS"));
    for view in value["views"].as_array().unwrap() {
        let sql = view["ddl"].as_str().unwrap();
        assert_eq!(sql.matches("UNION ALL").count(), 1);
        assert_eq!(sql.matches("TQ_SERVER_ACTIVE").count(), 2);
        assert!(sql.starts_with(r#"CREATE VIEW "EXAMPLE"."STORE"."#));
        assert!(!sql.contains("SELECT *"));
    }
    f.write_owner(value["owner"].clone());
    for slot in value["slots"].as_array().unwrap() {
        let id = slot["slot"].as_str().unwrap();
        let tables = slot["tables"].as_array().unwrap();
        assert_eq!(tables.len(), 11);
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
    assert_eq!(large["slots"][0]["tables"].as_array().unwrap().len(), 1281);
    assert_eq!(large["views"].as_array().unwrap().len(), 768);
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
stations.Selected=tq.dimension()
local selected=stations.Selected
selected:declare("id",tq.Integer,{inverse=true})
selected:declare("reading",tq.product{station=tq.String})
local alias=selected:materialized_as{database="EXAMPLE.STORE",table="Gauge_1",key={"GAUGE_ID"}}
alias.GAUGE_ID=selected.id
alias.signal_1=selected.reading
alias:with_inverse(function(r) return r:filter(r.GAUGE_ID:eq(7)) end)
store.Selected=alias
"#;
    fs::write(root.join("gauges.lua"), source).unwrap();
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
    assert_eq!(value["logical_views"].as_array().unwrap().len(), 2);
    assert_eq!(value["targets"], json!([]));
    assert_eq!(value["ordinary"], json!([]));
    let mut incomplete = value["owner"].clone();
    incomplete[0]["bindings"][1]["view"]["check"] = Value::Null;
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
    let history = &a.definitions[&reuse[0]];
    assert!(history.history.is_some());
    let checks =
        super::super::authority::downstream_checks(&f.config, first.slot(), &history.address)
            .unwrap();
    assert_eq!(checks.len(), 1);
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
        assert_eq!(slot["tables"].as_array().unwrap().len(), 1);
        let views = slot["views"].as_array().unwrap();
        assert_eq!(views.len(), 4);
        for view in views {
            let sql = view["ddl"].as_str().unwrap();
            let parsed =
                sqlparser::parser::Parser::parse_sql(&sqlparser::dialect::SnowflakeDialect {}, sql)
                    .unwrap_or_else(|e| panic!("{e}: {sql}"));
            assert_eq!(parsed.len(), 1);
        }
        let guard = views[3]["ddl"].as_str().unwrap();
        assert!(
            guard.contains("TRY_PARSE_JSON")
                && guard.contains("GAUGE_ID")
                && guard.contains(&format!("TQ_{id}__Gauge_1\""))
                && !guard.contains("SYSTEM$TYPEOF"),
            "{guard}"
        );
        assert!(views[0]["ddl"].as_str().unwrap().contains("positions[0]"));
        let history = views[1]["ddl"].as_str().unwrap();
        assert!(
            history.contains("UNION ALL") && history.contains("RAW_0") && history.contains("RAW_1")
        );
        assert!(history.contains("_TQ_BATCH_LOG") && history.contains("doc:formats"));
        let formula = views[2]["ddl"].as_str().unwrap();
        assert!(
            formula.contains(&format!("TQ_{id}__Gauge_1_Log")) && !formula.contains("\"STORE\""),
            "{formula}"
        );
        assert!(
            formula.contains("MAX(") && formula.contains("GAUGE_ID"),
            "{formula}"
        );
    }
    drop(model);
    drop(project);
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
