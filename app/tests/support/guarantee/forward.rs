use super::*;

const BASE: &str = r#"
local n=tq.namespace("sensor")
n.Event=tq.dimension{key=tq.String}
local E=n.Event:with_namespace(n)
E:declare("label",tq.String)
"#;

// Lowercasing is not injective by inference.
const GUARANTEE: &str = r#"
local n=tq.namespace("sensor")
local E=n.Event:with_namespace(n)
E.code=E.label:lower()
E.code:guarantee{inverse=true}
E.original=E.code:inverse(E.code)
"#;

#[test]
fn guarantee_follows_a_forward_declaration_and_its_replacement_in_either_order() {
    for (provider, consumer) in [("z.lua", "a.lua"), ("a.lua", "z.lua")] {
        let model = Model::new(&[(provider, BASE), (consumer, GUARANTEE)]);
        assert_errors(&model.check(), &[]);
        assert_errors(&model.check(), &[]);
        let nullable = BASE.replace("tq.String)", "tq.String|nil)");
        let invalid = model.save(provider, &nullable);
        assert!(
            messages(&invalid["errors"]).any(|s| s.contains("cannot return null")),
            "{}",
            invalid["errors"]
        );
        assert_errors(&model.save(provider, BASE), &[]);
        let unpromised = GUARANTEE.replace("E.code:guarantee{inverse=true}", "");
        let invalid = model.save(consumer, &unpromised);
        assert!(
            messages(&invalid["errors"]).any(|s| s.contains("not invertible")),
            "{}",
            invalid["errors"]
        );
        assert_errors(&model.save(consumer, GUARANTEE), &[]);
    }
}

#[test]
fn a_forward_guarantee_respects_the_imported_spelling() {
    let imported = GUARANTEE
        .replace("local E=", "tq.use(n,{rename={code='alias'}})\nlocal E=")
        .replace("E.code:guarantee", "n.Event.alias:guarantee");
    let model = Model::new(&[("a.lua", &imported), ("z.lua", BASE)]);
    assert_errors(&model.check(), &[]);
    let hidden = imported.replace("rename={code='alias'}", "hide={'code'}");
    let report = model.save("a.lua", &hidden);
    assert!(
        messages(&report["errors"]).any(|s| s.contains("exact declaration domain")),
        "{}",
        report["errors"]
    );
}

#[test]
fn guarantee_does_not_claim_an_inherited_or_unrelated_forward_declaration() {
    let child = r#"
local n=tq.namespace("sensor")
local E=n.Event:with_namespace(n)
E.code=E.label:lower()
E:filter(E.label:eq("x")):with_namespace(n).code:guarantee{inverse=true}
"#;
    let model = Model::new(&[("a.lua", child), ("z.lua", BASE)]);
    assert_errors(
        &model.check(),
        &["guarantee requires a named metric on its exact declaration domain"],
    );

    let unrelated = child.replace(
        r#"E:filter(E.label:eq("x")):with_namespace(n)"#,
        "E:with_namespace(tq.namespace('other'))",
    );
    let model = Model::new(&[("a.lua", &unrelated), ("z.lua", BASE)]);
    let report = model.check();
    assert!(
        messages(&report["errors"]).any(|s| s.contains("exact declaration domain")),
        "{}",
        report["errors"]
    );
}

const HISTORY: &str = r#"
local n=tq.namespace("sensor")
tq.set_default_namespace(n)
local fields=tq.namespace("fields")
local H=tq.history{id=tq.String,revision=tq.Integer}
n.States=tq.one_of{H(1),H("deleted")}
n.Device=n.States:known()
n.Event=tq.dimension{key=tq.Integer}
local E=n.Event:with_namespace(fields)
E:declare("device",n.Device|nil)
local R=n.Event:with_namespace(n)
R.linked=E.device:is_not()
n.Linked=n.Event:filter(R.linked)
"#;

const DEVICE_CODE: &str = r#"
local n=tq.namespace("sensor")
local E=n.Linked:with_namespace(n)
E.code=E:with_namespace(tq.namespace("fields")).device.id.key[1]
E.code:guarantee{inverse=true}
E.original=E.code:inverse(E.code)
"#;

#[test]
fn a_forward_guarantee_checks_duplicates_only_in_the_declared_subset() {
    let stored = HISTORY.to_owned()
        + r#"
local source=n.Event:materialized_as{database="fixture",table="MEASUREMENTS"}
source.K=E.id.key[1]
source.SERIAL=E.device.id.key[1]
n.Measurements=source
"#;
    let display = r#"
local n=tq.namespace("sensor")
local e=n.Linked:with_namespace(n)
local out=n.Linked:with_namespace(tq.file_namespace("probe"))
out.code=e.code
out.original=e.original.id.key[1]
return out
"#;
    let model = Model::new(&[
        ("a.lua", DEVICE_CODE),
        ("probe.lua", display),
        ("z.lua", &stored),
    ]);
    assert_errors(&model.check(), &[]);
    let output = model.command(&["data-tests"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let checks: Vec<Value> = serde_json::from_slice(&output.stdout).unwrap();
    let check = checks
        .iter()
        .find(|c| c["subject"] == "sensor.code" && c["check"] == "unique")
        .unwrap();
    let sql = check["sql"].as_str().expect("executable unique check");
    let mut measurements = json!([{
        "database":"fixture","name":"MEASUREMENTS",
        "fields":[{"name":"K","kind":"integer"},{"name":"SERIAL","kind":"string"}],
        "rows":[{"K":1,"SERIAL":"007"},{"K":2,"SERIAL":"7"},{"K":3},{"K":4}]
    }]);
    execute(sql, measurements.clone(), json!([]));
    let query = model.command(&["sql", "probe.lua"]);
    assert!(
        query.status.success(),
        "{}",
        String::from_utf8_lossy(&query.stderr)
    );
    execute(
        std::str::from_utf8(&query.stdout).unwrap(),
        measurements.clone(),
        json!([{"code":"007","original":1},{"code":"7","original":2}]),
    );
    measurements[0]["rows"][1]["SERIAL"] = json!("007");
    execute(
        sql,
        measurements,
        json!([{"missing":false,"occurrences":2}]),
    );
}

#[test]
fn a_present_known_reference_has_a_total_key_on_its_declared_subset() {
    for (provider, consumer) in [("z.lua", "a.lua"), ("a.lua", "z.lua")] {
        let model = Model::new(&[(provider, HISTORY), (consumer, DEVICE_CODE)]);
        assert_errors(&model.check(), &[]);
        let required = HISTORY.replace("n.Device|nil", "n.Device");
        let all = DEVICE_CODE.replace("n.Linked", "n.Event");
        assert_errors(&model.save(provider, &required), &[]);
        assert_errors(&model.save(consumer, &all), &[]);
        let missing = model.save(provider, HISTORY);
        assert!(
            messages(&missing["errors"]).any(|s| s.contains("cannot return null")),
            "{}",
            missing["errors"]
        );
        assert_errors(&model.save(consumer, DEVICE_CODE), &[]);
    }
}

#[test]
fn a_present_conditional_known_link_implies_its_key_but_not_its_latest_revision() {
    let catalog = r#"
local n=tq.namespace("sensor")
tq.set_default_namespace(n)
local H=tq.history{id=tq.String,revision=tq.Integer}
n.States=tq.one_of{H(1),H("deleted")}
n.Device=n.States:known()
"#;
    let base = r#"
local n=tq.namespace("sensor")
n.Event=tq.dimension{key=tq.Integer}
local E=n.Event:with_namespace(n)
E:declare("tag",tq.String)
n.Reading=n.Event:filter(E.tag:eq("reading"))
n.Record=tq.dimension{key=tq.Integer}
E:declare("record",n.Record|nil)
"#;
    let links = r#"
local n=tq.namespace("sensor")
tq.use(n)
local E=n.Event:with_namespace(n)
local record=n.Record:with_namespace(tq.namespace("fields"))
record:declare("device",n.Device|nil)
local joined=E.record:with_namespace(tq.namespace("fields"))
E.device=n.Event:case{{E:is(n.Reading),joined.device}}
E.linked=E.device.id.key[1]:is_not()
n.Linked=n.Event:filter(E.linked)
local L=n.Linked:with_namespace(n)
L.code=L.device.id.key[1]
L.code:guarantee{inverse=true}
L.original=L.code:inverse(L.code)
"#;
    for (a, b) in [(catalog, base), (base, catalog)] {
        for (files, path) in [
            ([links, a, b], "a.lua"),
            ([a, links, b], "b.lua"),
            ([a, b, links], "c.lua"),
        ] {
            let [x, y, z] = files;
            let model = Model::new(&[("a.lua", x), ("b.lua", y), ("c.lua", z)]);
            assert_errors(&model.check(), &[]);
            let present = links.replace("device.id.key[1]:is_not()", "device:is_not()");
            assert_errors(&model.save(path, &present), &[]);
            let revision = present.replace("L.device.id.key[1]", "L.device.latest.revision");
            let report = model.save(path, &revision);
            assert!(
                messages(&report["errors"]).any(|s| s.contains("cannot return null")),
                "{}",
                report["errors"]
            );
        }
    }
}
