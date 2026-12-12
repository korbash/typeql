//! A query may have no affordable or admissible plan. Its semantic projection
//! and the editor's visible metrics must still be complete on that same version.
use super::*;
use typeql_core::read_model::{ExpressionRead, Namespace, Reference};

const KNOWN: &str = r#"
local shop = tq.use("shop")
shop.WithChannel = shop.Deal.channel:defined()
return shop.WithChannel:with_namespace(shop:only{"id", "channel"})
"#;

fn publish(project: &mut Project) -> PublishedModel {
    project.write("known.lua", Some(KNOWN));
    let builder = project.model();
    builder.wait(|| false).unwrap();
    assert_eq!(builder.diagnostics().unwrap(), json!([]));
    builder.host.published().unwrap()
}

fn column<'a>(view: &'a Value, name: &str, ty: &str, nullable: bool) -> &'a Value {
    let columns = view["columns"].as_array().unwrap();
    assert_eq!(columns.len(), 2);
    let col = columns.iter().find(|c| c["name"] == name).unwrap();
    assert_eq!(col["type"]["name"], ty);
    assert_eq!(col["nullable"], nullable);
    assert_eq!(col["applicability"], "full");
    assert_eq!(col["cell"], col["binding"]["cell"]);
    assert!(!col["expression"].is_null());
    assert!(!col["value"]["type"].is_null());
    col
}

fn types(root: &Path, saved: &PublishedModel, stats: Option<&StatisticsSnapshot>) -> Value {
    let work = WorkCounters::default();
    let _scope = work.enter();
    let display = |file: &str| {
        let request = ExplorerRequest::Display(DisplayRequest {
            selector: DisplayTarget::File {
                path: crate::platform::normalized(&root.join(file)),
            },
            scope: None,
            max_lag: stats.map(|_| 0),
        });
        let result = interrupt::with_engine_work(|| match stats {
            None => saved.explorer(request),
            Some(snapshot) => saved.explorer_with_cost(
                request,
                PlanningOptions {
                    snapshot: snapshot.clone(),
                    budget_ms: 0,
                },
            ),
        })
        .unwrap();
        let ExplorerOutput::Dimension(view) = result else {
            panic!("expected display")
        };
        json!(view)
    };
    let paid = display("paid.lua");
    column(&paid, "id", "Integer", false);
    column(&paid, "country", "Null | String", true);
    let known = display("known.lua");
    column(&known, "id", "Integer", false);
    let narrowed = column(&known, "channel", "String", false);
    let completion = |set: &str, ty: &str| {
        let request = ExpressionRead {
            path: crate::platform::normalized(&root.join("known.lua")),
            expression: format!("shop.{set}"),
            declaration: None,
            reference: Some(Reference::Namespace {
                namespace: Namespace::Global("shop".into()),
                members: vec![set.into()],
                qualification: None,
            }),
            sdk_callables: vec![],
            sdk_exports: vec![],
        };
        let view = interrupt::with_engine_work(|| saved.expression(request))
            .unwrap()
            .unwrap();
        let view = json!(view);
        let metric = view["metrics"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["name"] == "channel")
            .unwrap();
        assert_eq!(metric["binding"]["cell"], narrowed["cell"]);
        assert_eq!(metric["typeLabel"], ty);
        assert_eq!(metric["applicability"], "full");
        view
    };
    let broad = completion("Deal", "Null | String");
    let refined = completion("WithChannel", "String");
    use WorkKind::*;
    assert_eq!(
        [
            SqlPlanSteps,
            SqlPlanHits,
            SqlPlanStores,
            SqlTranslations,
            SqlNodes,
            SqlPrintedNodes,
            SqlDemandNodes
        ]
        .map(|kind| work.count(kind)),
        [0; 7]
    );
    json!({"paid":paid,"known":known,"broad":broad,"refined":refined})
}

#[test]
fn full_types_survive_timeout_price_reversal_and_lag_exclusion() {
    let mut p = shop(MODEL);
    let saved = publish(&mut p);
    // Even the SQL for statistics has not been requested at this point.
    let before = types(&p.root, &saved, None);
    let model = Model::from_saved(p.root.clone(), saved);
    let measured = model.snapshot(Some(20_000), 1_500_000, 7);
    let unchanged = |stats| assert_eq!(types(&p.root, &model.saved, Some(stats)), before);
    unchanged(&measured);
    match model.compile_with_budget("paid.lua", &measured, None, 0) {
        Err(
            CoreError::Invalid(message)
            | CoreError::Read(typeql_core::ReadFailure::SqlLowering { message, .. }),
        ) => assert!(message.contains("search_incomplete"), "{message}"),
        Err(other) => panic!("unexpected failure: {other:?}"),
        Ok(plan) => panic!("unexpected winner: {}", plan.query.sql),
    }
    unchanged(&measured);
    let cheap_wide = model.snapshot(Some(20_000), 1_050_000, 7);
    for (stats, path, cost) in [
        (&measured, PathChoice::Lookup, 2_220_000),
        (&cheap_wide, PathChoice::Wide, 2_100_000),
    ] {
        let plan = model.compile("paid.lua", stats, None).unwrap();
        verify(&plan, path, cost, PAID_ROWS);
        assert_eq!(json!(plan.inspection), before["paid"]);
        unchanged(stats);
    }
    assert!(matches!(
        model.compile("paid.lua", &cheap_wide, Some(5)),
        Err(CoreError::Invalid(_) | CoreError::Read(typeql_core::ReadFailure::SqlLowering { .. }))
    ));
    unchanged(&cheap_wide);
}

#[test]
fn full_types_without_any_physical_publication() {
    let (logical, _) = MODEL.split_once("local d = Deal:materialized_as").unwrap();
    let mut p = Project::new();
    p.write("model.lua", Some(logical));
    p.write("paid.lua", Some(PAID));
    let saved = publish(&mut p);
    assert!(interrupt::with_engine_work(|| saved.schema())
        .unwrap()
        .is_empty());
    let before = types(&p.root, &saved, None);
    assert_eq!(
        types(&p.root, &saved, Some(&StatisticsSnapshot::default())),
        before
    );
}
