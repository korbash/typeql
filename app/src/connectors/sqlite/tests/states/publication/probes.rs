//! Count VM work across discovery, checks, the physical patch and receipt writes.
use super::*;
use crate::{cli::refresh::saved_plan, model_builder::ModelBuilder, workspace::Workspace};
use std::fs;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
#[test]
fn one_row_acceptance_is_bounded_by_the_batch() -> Result<()> {
    let root = env::temp_dir().join(format!("typeql-vm-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root)?;
    fs::write(
        root.join("typeql.json"),
        serde_json::json!({"library":Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap()})
            .to_string(),
    )?;
    fs::write(
        root.join("events.lua"),
        r#"
local shop=tq.namespace("shop")
tq.set_default_namespace(shop)
tq.use(shop)
local family=tq.history{id=tq.Integer, revision=tq.Integer}
local live=family(1)
live:declare("value",tq.Integer,{inverse=true})
shop.Event=tq.one_of{live,family("deleted")}
local e=shop.Event
local t=e:materialized_as{database="dwh",table="T",changes={input={database="raw",table="EVENTS"}}}
t.id=e.id
t.revision=e.revision
t.FIRST_ID=e.batch.id
t.GEN=e.batch.generation
t.VER=e.version
t.V=e.value
shop.T=t
shop.Active=e:current()
local links=tq.history{id=tq.Integer, revision=tq.Integer}
local ref=links(1)
ref:declare("event",shop.Active)
shop.Links=tq.one_of{ref,links("deleted")}
local a=shop.Links
local b=a:materialized_as{database="dwh",table="LINKS",changes={input={database="raw",table="LINKS"}}}
b.id=a.id
b.revision=a.revision
b.FIRST_ID=a.batch.id
b.GEN=a.batch.generation
b.VER=a.version
b.V=a.event.id
shop.LINKS=b
"#,
    )?;
    let model = ModelBuilder::owned(Workspace::load(&root)?)?;
    let mut costs = Vec::new();
    for n in [1_000, 10_000, 100_000] {
        let (f, template) = fixture()?;
        let plan = saved_plan(&model, &template.request, false)?;
        let links = saved_plan(
            &model,
            &RefreshRequest {
                target: "shop.LINKS".into(),
                ..template.request.clone()
            },
            false,
        )?;
        assert!(links.current_fields().is_empty());
        assert!(!plan.current_fields().is_empty());
        let compile = |state| {
            saved_plan(
                &model,
                &RefreshRequest {
                    discovery: Some(state),
                    ..plan.request.clone()
                },
                false,
            )
        };
        use typeql_protocol::refresh::publish::{PublishReply, PublishRequest, RequestedPart};
        let send = |batch_id, version, expected_rows| {
            f.0.publish_batch(
                &PublishRequest {
                    source: "raw.EVENTS".into(),
                    generation: "initial".into(),
                    batch_id,
                    breaking: false,
                    parts: vec![RequestedPart {
                        version,
                        schema_version: if version == 0 { 8 } else { 4 },
                        expected_rows,
                    }],
                },
                "build",
                &plan,
                ("install", "release"),
                |state| compile(state).map_err(|e| e.to_string()),
            )
        };
        let link = |batch_id| -> Result<()> {
            let request = PublishRequest {
                source: "raw.LINKS".into(),
                generation: "initial".into(),
                batch_id,
                breaking: false,
                parts: vec![RequestedPart {
                    version: 1,
                    schema_version: 4,
                    expected_rows: 1,
                }],
            };
            let reply =
                f.0.publish_batch(&request, "build", &links, ("install", "release"), |state| {
                    saved_plan(
                        &model,
                        &RefreshRequest {
                            discovery: Some(state),
                            ..links.request.clone()
                        },
                        false,
                    )
                    .map_err(|e| e.to_string())
                })?;
            assert!(
                matches!(reply, PublishReply::Published { rows: 1, .. }),
                "{reply:?}"
            );
            Ok(())
        };
        f.current()?.execute_batch(
            "CREATE TABLE _tq_server_generation(singleton,installation,release);
            INSERT INTO _tq_server_generation VALUES(1,'install','release')",
        )?;
        f.source()?
            .execute_batch("DELETE FROM _TQ_DRAFTS; CREATE INDEX delivery ON LIVE(_batch_id)")?;
        f.source()?.execute_batch("CREATE TABLE REFS(V INTEGER NOT NULL,_batch_id INTEGER NOT NULL,revision INTEGER NOT NULL,id INTEGER NOT NULL);
        CREATE TABLE UNLINK(_batch_id INTEGER NOT NULL, revision INTEGER NOT NULL, id INTEGER NOT NULL);
        INSERT INTO SCHEMAS SELECT 'raw.LINKS',schema_version,version, CASE version WHEN 1 THEN 'REFS' ELSE 'UNLINK' END, layout,columns FROM SCHEMAS WHERE source='raw.EVENTS';
        INSERT INTO REFS VALUES(10,1,1,11),(10,2,2,11),(10,3,3,11);")?;
        // A live link can precede its target. It does not prevent deletion.
        link(1)?;
        let first = send(1, 1, 1)?;
        assert!(matches!(first, PublishReply::Published { .. }), "{first:?}");
        let db = connection()?;
        db.execute("ATTACH ? AS dwh", [f.0.path.to_str().unwrap()])?;
        db.execute(
            "ATTACH ? AS raw",
            [f.0.raw.as_ref().unwrap().to_str().unwrap()],
        )?;
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM dwh.sqlite_schema WHERE name IN ('T__typeql_keys','LINKS__typeql_keys')", [], |r| r.get::<_, i64>(0))?,
            0
        );
        // Seed accepted state and ledger indexes without executing n separate CLI processes.
        db.execute_batch(&format!("CREATE TEMP TABLE numbers AS WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM seq WHERE i<{n}) SELECT i FROM seq;
INSERT INTO dwh.T (id,revision,FIRST_ID,GEN,VER,V,updated_at)
 SELECT CASE WHEN i<={n}/2 THEN 10 ELSE 100+i END,i+2,i,'earlier',1,100+i,0 FROM numbers;
INSERT INTO raw.LIVE SELECT i+100,i+5,i+1,100+i FROM numbers;
INSERT INTO dwh._tq_batches SELECT 'old','earlier',i,'archived' FROM numbers;
INSERT INTO raw.GONE VALUES(2,{n}+3,10);
INSERT INTO raw.LIVE VALUES(70,3,2,10),(70,4,{n}+4,10);"))?;
        // A tombstone, late arrival and resurrection touch the same hot ID.
        for (id, version) in [(2, 0), (3, 1), (4, 1)] {
            let work = Arc::new(AtomicUsize::new(0));
            super::super::super::super::publication::VM_STEPS
                .with(|m| m.replace(Some(work.clone())));
            let result = send(id, version, 1);
            super::super::super::super::publication::VM_STEPS.with(|m| m.take());
            let reply = result?;
            assert!(
                matches!(reply, PublishReply::Published { rows: 1, .. }),
                "{reply:?}"
            );
            costs.push(work.load(Ordering::Relaxed));
            if id == 2 {
                link(2)?;
            } // The maximum revision is Deleted.
            if id == 4 {
                link(3)?;
            } // The target has returned.
            let (r, v): (i64, Option<i64>) = db.query_row(
                "SELECT revision,V FROM dwh.T WHERE id=10 ORDER BY revision DESC LIMIT 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            assert_eq!(
                (r, v),
                if id == 4 {
                    (n + 4, Some(70))
                } else {
                    (n + 3, None)
                }
            );
        }
        let late: i64 = db.query_row(
            "SELECT V FROM dwh.T WHERE id=10 AND revision=2",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(late, 70);
        // Conflicting ownership must roll back the append.
        db.execute_batch(&format!("INSERT INTO raw.LIVE VALUES(70,5,{n}+5,100+{n});"))?;
        let reject = send(5, 1, 1)?;
        assert!(
            matches!(reject, PublishReply::Rejected { .. }),
            "{reject:?}"
        );
        assert_eq!(
            db.query_row(
                "SELECT V FROM dwh.T WHERE id=? ORDER BY revision DESC LIMIT 1",
                [n + 100],
                |r| r.get::<_, i64>(0)
            )?,
            n + 100
        );
        // The same change is legal when both owners exchange values in this batch.
        db.execute_batch(&format!("INSERT INTO raw.LIVE VALUES(100+{n},5,{n}+5,10);"))?;
        let swap = send(5, 1, 2)?;
        assert!(
            matches!(swap, PublishReply::Published { rows: 2, .. }),
            "{swap:?}"
        );
        for (key, value) in [(10, n + 100), (n + 100, 70)] {
            assert_eq!(
                db.query_row(
                    "SELECT V FROM dwh.T WHERE id=? ORDER BY revision DESC LIMIT 1",
                    [key],
                    |r| { r.get::<_, i64>(0) }
                )?,
                value
            );
        }
        assert_eq!(
            db.query_row("SELECT COUNT(*) FROM dwh.LINKS", [], |r| r.get::<_, i64>(0))?,
            3
        );
    }
    model.shutdown();
    fs::remove_dir_all(root)?;
    for i in 0..3 {
        let meters = costs.iter().skip(i).step_by(3);
        assert!(
            meters.clone().max().unwrap() - meters.min().unwrap() < 2000,
            "{costs:?}"
        );
    }
    Ok(())
}
