//! JSON is a physical column choice. Exercise the generated statements
//! against rows, including values outside the declared projection.
use super::{accepted, request, Project};
use rusqlite::{params, Connection};
use typeql_protocol::refresh::{
    fingerprint, Capabilities, Discovery, Interval, JobRole, Position, SchemaProfile,
};

#[test]
fn branch_checks_every_document_before_append() {
    let source = r#"
local n=tq.namespace("sensor")
local dwh=tq.namespace("dwh")
tq.use(n)
tq.set_default_namespace(n)
local states=tq.history{id=tq.Integer, revision=tq.Integer}
local v=states(1)
v:declare("device",tq.product{id=tq.Integer, label=tq.String|nil, meta=tq.product{ok=tq.Bool}|nil})
n.Events=tq.one_of{v,states("deleted")}
local e=n.Events
local t=e:materialized_as{database="dwh",table="USER_HISTORY",changes={input={database="raw",table="USERS"}}}
t.id=e.id
t.revision=e.revision
t.V=e.version
t.G=e.batch.generation
t.B=e.batch.id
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
                check.contains("GET_PATH(") && check.contains("'meta.ok'"),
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
n.Event=tq.dimension()
local e=n.Event
e:declare("id",tq.Integer,{inverse=true})
e:declare("device",tq.product{id=tq.Integer,label=tq.String|nil}|nil)
local t=e:materialized_as{database="raw",table="EVENTS"}
t.K=e.id
t.DOC=e.device
dwh.RAW=t
local u=e:materialized_as{database="dwh",table="RESULT",refresh={mode="full"}}
u.K=e.id
u.DATA=tq.tuple{device=e.device, key=tq.tuple{id=e.id}, pair=tq.tuple(e.id,false)}
dwh.RESULT=u
"#,
        ),
    );
    for dialect in [SchemaProfile::Sqlite, SchemaProfile::Snowflake] {
        let mut req = request(dialect);
        req.target = "dwh.RESULT".into();
        let model = accepted(&mut p);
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
        let plan = model.refresh_plan(&req).unwrap();
        let sql = &plan
            .jobs
            .iter()
            .find(|j| matches!(j.role, JobRole::Patch { batch: None }))
            .unwrap_or_else(|| panic!("{:?}", plan.diagnostics))
            .sql;
        assert!(!sql.contains("FLATTEN(") && !sql.contains("json_each("));
        if dialect == SchemaProfile::Snowflake {
            assert!(
                sql.contains("OBJECT_CONSTRUCT_KEEP_NULL(") && sql.contains("ARRAY_CONSTRUCT("),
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
