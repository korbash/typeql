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
live:declare("value",tq.Integer)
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
"#,
    )?;
    let model = ModelBuilder::owned(Workspace::load(&root)?)?;
    let mut costs = Vec::new();
    for n in [1_000, 10_000, 100_000] {
        let (f, template) = fixture()?;
        let plan = saved_plan(&model, &template.request, false)?;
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
        f.execute(compile(f.discover(plan.clone())?)?)?;
        let mut db = connection()?;
        db.execute("ATTACH ? AS dwh", [f.0.path.to_str().unwrap()])?;
        db.execute(
            "ATTACH ? AS raw",
            [f.0.raw.as_ref().unwrap().to_str().unwrap()],
        )?;
        // Seed accepted state and ledger indexes without executing n separate CLI processes.
        db.execute_batch(&format!("CREATE TEMP TABLE numbers AS WITH RECURSIVE seq(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM seq WHERE i<{n}) SELECT i FROM seq;
INSERT INTO dwh.T (id,revision,FIRST_ID,GEN,VER,V,updated_at) SELECT i+100,1,i,\x27earlier\x27,1,7,0 FROM numbers;
INSERT INTO raw.BATCHES SELECT \x27raw.OLD\x27,i,0,i,1,\x27hash\x27 FROM numbers;
INSERT INTO dwh._tq_batches SELECT \x27old\x27,\x27earlier\x27,i,\x27archived\x27 FROM numbers;
INSERT INTO raw.LIVE SELECT 7,i+2,1,i+100 FROM numbers;
INSERT INTO raw.LIVE VALUES(70,2,2,10);"))?;
        db.execute(
            "INSERT INTO raw._TQ_DRAFTS VALUES(\x27raw.EVENTS\x27,2,0,2,1,?)",
            [combined(&[hash(&[&[70, 2, 10, 2]])])],
        )?;
        let work = Arc::new(AtomicUsize::new(0));
        let measured = work.clone();
        db.progress_handler(
            100,
            Some(move || measured.fetch_add(100, Ordering::Relaxed) > 100_000),
        )?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let discovery = pins::discover(&tx, &plan, &f.0, now()?.as_secs())?;
        let incoming = compile(discovery)?;
        let receipt = f.0.accept_in_transaction(&tx, &incoming, Instant::now())?;
        assert_eq!(receipt.counters.inserted, 1);
        tx.commit()?;
        costs.push(work.load(Ordering::Relaxed));
    }
    model.shutdown();
    fs::remove_dir_all(root)?;
    assert!(
        costs.iter().max().unwrap() - costs.iter().min().unwrap() < 2000,
        "{costs:?}"
    );
    Ok(())
}
