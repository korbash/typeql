use super::{example, initial};
use typeql_protocol::refresh::Action;

fn changed_rules() -> String {
    example::model()
        .replace("allow_delete = false", "allow_delete = true")
        .replace(
            "changes = {input =",
            "changes = {allow_delete = true, input =",
        )
}

#[test]
fn both_ends_of_a_reference_can_switch_transition_rules_in_either_order() {
    for order in [["USERS", "DEALS"], ["DEALS", "USERS"]] {
        let c = initial();
        let revised = changed_rules();
        // Even a check-only read must reject a different raw source.
        let old_input = format!("database = \"raw\", table = \"{}\"", order[1]);
        let new_input = format!("database = \"raw\", table = \"{}_V2\"", order[1]);
        c.revise(&revised.replace(&old_input, &new_input));
        let error = c.reject(order[0], None);
        assert!(error.contains("integrity input"), "{error}");

        c.revise(&revised);
        // Reading the values of DEALS still requires its exact contract.
        assert_eq!(c.preview("BUYER_TOTALS").action, Action::Unavailable);
        for target in order {
            let run = c.run(target, &[]);
            assert_eq!(run.plan.action, Action::Ingest);
            assert!(run.plan.migration.transitions);
            assert_eq!(run.position(target), 1);
            assert_eq!(run.receipt.publication.version, 2);
            assert_eq!(run.receipt.counters.written, 0);
            assert_eq!(run.receipt.positions.len(), 1);
        }
        c.run("BUYER_TOTALS", &[]);
        c.check_totals();
    }
}

#[test]
fn switching_rules_still_validates_the_sources_own_state() {
    let c = initial();
    // The existing pending deal is outside the proposed vertex set.
    c.revise(&changed_rules().replace("pending =", "draft ="));
    c.run("USERS", &[]);
    let error = c.reject("DEALS", None);
    assert!(error.contains("STATUS"), "{error}");
    c.revise(&changed_rules());
    assert_eq!(c.run("DEALS", &[]).receipt.publication.version, 2);
}
