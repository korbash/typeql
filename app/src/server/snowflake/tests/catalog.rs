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
