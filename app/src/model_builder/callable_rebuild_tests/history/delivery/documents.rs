//! JSON is a physical column choice. Exercise the generated statements
//! against rows, including values outside the declared projection.
use super::{accepted, request, Project};
use rusqlite::{params, Connection};
use typeql_protocol::refresh::{
    fingerprint, Capabilities, Discovery, Interval, JobRole, Position, SchemaProfile,
};

#[test]
fn document_formats_are_declared_only_for_product_columns_on_readers() {
    for (options, expected) in [
        (r#"json={BODY="binary"}"#, "expects 'text' or 'variant'"),
        (r#"json={NONE="text"}"#, "missing product column"),
        (r#"json={K="text"}"#, "expected a fixed product layout"),
        (r#"refresh={mode="full"},json={BODY="text"}"#, "writers determine the format"),
    ] {
        let mut p = Project::new();
        let source = r#"
local n=tq.namespace("instrument")
tq.use(n)
tq.set_default_namespace(n)
n.Message=tq.dimension{key=tq.Integer}
local M=n.Message
M:declare("data",tq.product{seq=tq.Integer})
local t=M:materialized_as{database="raw",table="NOTES",OPTIONS}
t.K=M.id.key[1]
t.BODY=M.data
n.NOTES=t
"#
        .replace("OPTIONS", options);
        p.write("notes.lua", Some(&source));
        super::super::rejected(&mut p, "notes.lua", expected);
    }
}

#[test]
fn branch_checks_every_document_before_append() {
    let source = r#"
local n=tq.namespace("sensor")
local dwh=tq.namespace("dwh")
tq.use(n)
tq.set_default_namespace(n)
local states=tq.history{id=tq.Integer, revision=tq.Integer}
local v=states(1)
v:declare("device",tq.product{external_id=tq.Integer, label=tq.String|nil, meta=tq.product{ok=tq.Bool}|nil})
n.Events=tq.one_of{v,states("deleted")}
local e=n.Events
local t=e:materialized_as{database="dwh",table="USER_HISTORY",changes={input={database="raw",table="USERS"}},
    json={NAME={keys={external_id="id"}}}}
t.id=e.key.id.key[1]
t.revision=e.revision
t.V=e.version
t.G=e.batch.generation
t.B=e.batch.batch_id
t.NAME=e.device
dwh.USER_HISTORY=t
"#;
    let mut p = Project::new();
    p.write("events.lua", Some(source));
    for dialect in [SchemaProfile::Sqlite, SchemaProfile::Snowflake] {
        let preview = accepted(&mut p).refresh_plan(&request(dialect)).unwrap();
        let generation = fingerprint(preview.definition.input.as_ref().unwrap());
        let mut registry = super::registry(dialect);
        registry
            .formats
            .get_mut(&11)
            .unwrap()
            .layout
            .get_mut("NAME")
            .unwrap()
            .ty = if dialect == SchemaProfile::Sqlite {
            "JSON"
        } else {
            "VARIANT"
        }
        .into();
        let jobs = p
            .model()
            .history_delivery_jobs(&preview, &generation, &registry)
            .unwrap();
        let check = &jobs
            .iter()
            .find(|job| job.id.ends_with("_values"))
            .unwrap()
            .sql;
        if dialect == SchemaProfile::Snowflake {
            assert!(
                check.contains("GET_PATH(") && check.contains("'meta.ok'")
                    && !check.contains("SYSTEM$TYPEOF") && !check.contains("TRY_PARSE_JSON"),
                "{check}"
            );
            continue;
        }
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch("CREATE TEMP TABLE _tq_delivery_50000(_batch_id,id,revision,V,G,B,NAME)")
            .unwrap();
        for (raw, accepted) in [
            (Some(r#"{"id":7,"extra":[0],"meta":{"ok":false}}"#), true),
            (Some(r#"{"id":0,"label":null,"meta":null}"#), true),
            (Some(r#"{"id":7,"meta":{}}"#), false),
            (Some(r#"{"id":7,"meta":{"ok":0}}"#), false),
            (Some(r#"{"id":7,"label":0}"#), false),
            (Some(r#"{"id":null}"#), false),
            (Some(r#"{"id":"7"}"#), false),
            (Some(r#"{"id":2.5}"#), false),
            (Some(r#"{"id":9223372036854775808}"#), false),
            (Some("{}"), false),
            (Some("null"), false),
            (Some("{"), false),
            (None, false),
        ] {
            db.execute("DELETE FROM _tq_delivery_50000", []).unwrap();
            db.execute(
                "INSERT INTO _tq_delivery_50000 VALUES(50000,1,1,1,?,50000,?)",
                params![generation, raw],
            )
            .unwrap();
            let ok: bool = db
                .query_row(&format!("SELECT NOT EXISTS({check})"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(ok, accepted, "{raw:?}\n{check}");
        }
    }
}

fn full_plan(p: &mut Project, dialect: SchemaProfile) -> typeql_protocol::refresh::RefreshPlan {
    let mut req = request(dialect);
    req.target = "dwh.RESULT".into();
    let model = accepted(p);
    let plan = model.refresh_plan(&req).unwrap();
    assert_eq!(plan.reads.len(), 1, "{:?}", plan.diagnostics);
    req.discovery = Some(Discovery {
        version: plan.version,
        plan_id: plan.plan_id,
        history: None,
        scope: req.scope.clone().unwrap(),
        capabilities: Capabilities {
            transactions: true,
            atomic_switch: false,
            pinned_reads: true,
            consistent_inputs: true,
        },
        pin: "snapshot".into(),
        now: 20,
        previous: None,
        intervals: vec![Interval {
            publications: vec![],
            volume: None,
            from: None,
            to: Position {
                address: plan.reads[0].clone(),
                generation: "one".into(),
                version: 1,
            },
            ancestors: vec![],
            definition: None,
            history: false,
            breaking: false,
            lag: None,
            batches: vec![],
        }],
    });
    model.refresh_plan(&req).unwrap()
}

#[test]
fn keep_the_text_slot_and_check_a_product_only_inside_each_readers_scope() {
    use typeql_protocol::refresh::Stage;
    let mut p = Project::new();
    p.write("envelopes.lua", Some(r#"
local n=tq.namespace("parcel")
local db=tq.namespace("dwh")
tq.use(n)
tq.set_default_namespace(n)
n.Input=tq.dimension{key=tq.Integer}
local A=n.Input
A:declare("body",tq.String|nil)
A:declare("tag",tq.String)
A:declare("reason",tq.String|nil)
local src=A:materialized_as{database="raw",table="PARCELS"}
local out=A:materialized_as{database="dwh",table="RESULT",refresh={mode="full"}}
for _,t in ipairs{src,out} do
  t.K=A.id.key[1]
  t.BODY=A.body
  t.TAG=A.tag
  t.REASON=A.reason
end
db.Parcels=src
db.RESULT=out
n.Arrival=tq.dimension{key=tq.Integer}
local B=n.Arrival
B:declare("data",tq.product{station=tq.String, unit=tq.product{n=tq.Integer}, rate=tq.String(tq.Number)|nil})
B:declare("tag",tq.String)
B:declare("reason",tq.String|nil)
local t=B:materialized_as{database="dwh",table="RESULT",key={"K"}}
t.K=B.id.key[1]
t.BODY=B.data
t.TAG=B.tag
t.REASON=B.reason
t:with_inverse(function(r) return r:filter(r.TAG:eq("arrive"):and_(r.REASON:is())) end)
db.Arrivals=t
B:require_storage()
"#));
    for dialect in [SchemaProfile::Sqlite, SchemaProfile::Snowflake] {
        let plan = full_plan(&mut p, dialect);
        let slot = plan
            .definition
            .slots
            .iter()
            .find(|s| s.name == "BODY")
            .unwrap();
        assert_eq!(slot.ty, "text");
        let sql = &plan
            .jobs
            .iter()
            .find(|j| j.id == "read_contracts")
            .unwrap()
            .sql;
        assert!(sql.contains("REASON") && sql.contains("TAG"));
        if dialect == SchemaProfile::Snowflake {
            assert!(
                sql.contains("TRY_PARSE_JSON") && sql.contains("'unit.n'")
                    && !sql.contains("SYSTEM$TYPEOF"),
                "{sql}"
            );
            continue;
        }
        let db = Connection::open_in_memory().unwrap();
        let delta = dialect.stage(Stage::Changed(&plan.definition.address));
        db.execute_batch(&format!(
            "CREATE TABLE {delta}(K INTEGER,BODY TEXT,TAG TEXT,REASON TEXT)"
        ))
        .unwrap();
        for (text, tag, reason, invalid) in [
            (Some("{"), "ignore", None, false),
            (Some("{"), "arrive", Some("error"), false),
            (Some("{"), "arrive", None, true),
            (None, "arrive", None, true),
            (
                Some(r#"{"station":"x","unit":{"n":1},"rate":"0.25","other":42}"#),
                "arrive",
                None,
                false,
            ),
            (
                Some(r#"{"station":"x","unit":{"n":"1"}}"#),
                "arrive",
                None,
                true,
            ),
            (
                Some(r#"{"station":"x","unit":{"n":1.00000000000000001}}"#),
                "arrive",
                None,
                true,
            ),
            (
                Some(r#"{"station":"x","unit":{"n":1e-500}}"#),
                "arrive",
                None,
                true,
            ),
            (
                Some(r#"{"station":"x","unit":{"n":1e-500}}"#),
                "ignore",
                None,
                false,
            ),
            (
                Some(r#"{"station":"x","unit":{"n":1},"rate":7}"#),
                "arrive",
                None,
                true,
            ),
        ] {
            db.execute(&format!("DELETE FROM {delta}"), []).unwrap();
            db.execute(
                &format!("INSERT INTO {delta} VALUES(1,?,?,?)"),
                params![text, tag, reason],
            )
            .unwrap();
            let bad: bool = db
                .query_row(&format!("SELECT EXISTS({sql})"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(bad, invalid, "{text:?} {tag} {reason:?}");
        }
    }
}

#[test]
fn project_one_document_per_fact_without_display_or_exploding_arrays() {
    let mut p = Project::new();
    p.write(
        "devices.lua",
        Some(
            r#"
local n=tq.namespace("sensor")
local dwh=tq.namespace("dwh")
tq.use(n)
tq.set_default_namespace(n)
n.Event=tq.dimension{key=tq.Integer}
local e=n.Event
e:declare("device",tq.product{external_id=tq.Integer,label=tq.String|nil}|nil)
local t=e:materialized_as{database="raw",table="EVENTS",json={DOC={storage="variant",keys={external_id="id"}}}}
t.K=e.id.key[1]
t.DOC=e.device
dwh.RAW=t
local u=e:materialized_as{database="dwh",table="RESULT",refresh={mode="full"},
    json={DATA={keys={["device.external_id"]="id",["key.external_id"]="id"}}}}
u.K=e.id.key[1]
u.DATA=tq.tuple{device=e.device, key=tq.tuple{external_id=e.id.key[1]}, pair=tq.tuple(e.id.key[1],false)}
dwh.RESULT=u
"#,
        ),
    );
    for dialect in [SchemaProfile::Sqlite, SchemaProfile::Snowflake] {
        let plan = full_plan(&mut p, dialect);
        let sql = &plan
            .jobs
            .iter()
            .find(|j| matches!(j.role, JobRole::Patch { batch: None }))
            .unwrap_or_else(|| panic!("{:?}", plan.diagnostics))
            .sql;
        assert!(!sql.contains("FLATTEN(") && !sql.contains("json_each("));
        if dialect == SchemaProfile::Snowflake {
            assert!(
                sql.contains("OBJECT_CONSTRUCT_KEEP_NULL(") && sql.contains("ARRAY_CONSTRUCT(")
                    && !sql.contains("SYSTEM$TYPEOF") && !sql.contains("TRY_PARSE_JSON"),
                "{sql}"
            );
            continue;
        }
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            r#"ATTACH ':memory:' AS raw;
            CREATE TABLE raw.EVENTS(K INTEGER,DOC TEXT);
            INSERT INTO raw.EVENTS VALUES (1,'{"unknown":4,"id":9007199254740993}'),(2,NULL);
            CREATE TEMP TABLE _tq_old(K INTEGER,DATA TEXT);"#,
        )
        .unwrap();
        let mut stmt = db
            .prepare(&format!("SELECT new_DATA FROM ({sql}) ORDER BY new_K"))
            .unwrap();
        let rows: Vec<serde_json::Value> = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .map(|r| serde_json::from_str(&r.unwrap()).unwrap())
            .collect();
        assert_eq!(
            rows,
            vec![
                serde_json::json!({"device":{"id":9007199254740993_i64,"label":null},"key":{"id":1},"pair":[1,false]}),
                serde_json::json!({"device":null,"key":{"id":2},"pair":[2,false]})
            ]
        );
    }
}
