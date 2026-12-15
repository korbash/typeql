use super::violations;

#[test]
fn relation_cost_consumes_only_bounds_and_observations() {
    assert!(!violations("sql::relation::cost", "use crate::storage::Store;").is_empty());
}

#[test]
fn storage_and_logical_evaluation_do_not_own_physical_requests() {
    for module in [
        "storage",
        "storage::cells::manifest",
        "semantic_plan::evaluation",
    ] {
        for source in [
            "struct Store { plans: crate::sql::planner::PlanCache }",
            "use crate::sql::planner::QueryContext as Request;",
            "use crate::statistics::{Observation, PlanningOptions};",
        ] {
            assert!(!violations(module, source).is_empty(), "{module}: {source}");
        }
    }
}
