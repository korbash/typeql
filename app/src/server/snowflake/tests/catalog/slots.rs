//! A new release slot reads the accepted deliveries again. Nothing in it
//! compares them with the open slot, so the transition itself must refuse a
//! definition that could give an accepted (key, revision) another meaning.
use super::{super::super::Server, *};
use crate::server::{
    deploy::{
        snowflake::{tests::opened, Spec, View},
        Proposal,
    },
    Build,
};
use serde_json::json;
use std::collections::BTreeMap;

const HISTORY: &str = r#"
local shop = tq.namespace("shop")
tq.set_default_namespace(shop)
tq.use(shop)
local S = tq.history{id = tq.Integer, revision = tq.Integer}
local V1, V2, Bad = S(1), S(2), S("error")
V1:declare("buyer", tq.Integer)
V1:declare("amount", tq.Number)
V2:declare("buyer", tq.Integer)
V2:declare("amount", tq.Number)
Bad:declare("buyer", tq.Integer)
Bad:declare("amount", tq.Number | nil)
--NEW
shop.Deals = tq.one_of{V1, V2, Bad, S("deleted")}
local H = shop.Deals
local log = STORED
log:with_inverse{V1, V2, Bad}
warehouse = tq.namespace("warehouse")
warehouse.Deals = log
"#;

const VIEW: &str = r#"H:changes{input = {database = "EXAMPLE.LANDING", table = "DEALS"},
    json = {params = {keys = {amount = "sum"}}}}
log.id = H.key.id.key[1]"#;

const TABLE: &str = r#"H:materialized_as{database = "EXAMPLE.STORE", table = "DEALS",
    changes = {input = {database = "EXAMPLE.LANDING", table = "DEALS"}}}
log.id = H.key.id.key[1]
log.revision = H.revision
log.VERSION = H.version
log.GENERATION = H.batch.generation
log.BATCH_ID = H.batch.batch_id
log.BUYER = H.buyer
log.AMOUNT = H.amount"#;

/// The static contract of one saved model in the given slot.
fn compile(f: &mut Fixture, source: &str, slot: &str) -> (Build, Spec) {
    let root = std::env::temp_dir().join(format!("typeql-slot-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    let sdk = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    fs::write(root.join("typeql.json"), json!({"library":sdk}).to_string()).unwrap();
    fs::write(root.join("deals.lua"), source).unwrap();
    let model = ModelBuilder::owned(Workspace::load(&root).unwrap()).unwrap();
    let mut build = f.build.clone();
    build.build_id = crate::release::request(&f.config, &model, None).unwrap().build;
    build.commit = format!("{}{}", slot.repeat(8), "0".repeat(32));
    let layout = f.config.snowflake.as_ref().unwrap()[0].clone();
    let server = Server::with(&f.config, layout, Live { config: f.config.clone() });
    let spec = server.planned_spec(&model, &build, &slot.repeat(32)).unwrap();
    drop((server, model));
    fs::remove_dir_all(&root).unwrap();
    (build, spec)
}

/// Move from `old` to `new` through the check that every deployment repeats
/// from planning to the final switch.
fn transition(old: &str, new: &str) -> Result<(), String> {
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
    let (base, before) = compile(&mut f, old, "a");
    let (merge, after) = compile(&mut f, new, "b");
    let active = opened(&base, &before, &"a".repeat(32), 1);
    let view = View {
        revision: 1,
        layout: before.layout.clone(),
        queue: Default::default(),
        inputs: BTreeMap::from([("EXAMPLE.LANDING.DEALS".into(), 1)]),
        active,
    };
    let kept = view.clone();
    let proposal = Proposal { number: 2, base, head: "head".into(), merge };
    let result = after.assign(&view, &proposal, &"b".repeat(32)).map(|_| ());
    assert_eq!(view, kept);
    result
}

#[test]
fn a_new_slot_cannot_read_accepted_deliveries_in_another_way() {
    for stored in [VIEW, TABLE] {
        let model = HISTORY.replace("STORED", stored);
        transition(&model, &model).unwrap();
        let third = "local V3 = S(3)\nV3:declare(\"buyer\", tq.Integer)\nV3:declare(\"amount\", tq.Number)";
        let mut changes = vec![
            (
                "a format before the error branch",
                model
                    .replace("--NEW", third)
                    .replace("{V1, V2, Bad", "{V1, V2, V3, Bad"),
            ),
            (
                "another order of overlapping formats",
                model.replace("log:with_inverse{V1, V2, Bad}", "log:with_inverse{Bad, V1, V2}"),
            ),
            (
                "another requirement of an old format",
                model.replace("V1:declare(\"amount\", tq.Number)", "V1:declare(\"amount\", tq.Number | nil)"),
            ),
        ];
        if stored == VIEW {
            changes.push(("another document key", model.replace("\"sum\"", "\"total\"")));
        }
        for (name, changed) in changes {
            assert_ne!(changed, model, "{name}");
            let error = transition(&model, &changed).expect_err(name);
            for witness in ["Deals", "supplier pause", "accepted"] {
                assert!(error.contains(witness), "{name}: no {witness} in {error}");
            }
        }
    }
}
