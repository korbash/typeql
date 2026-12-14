use super::{catalog_fk, example, initial, Case, Deal};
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

#[test]
fn integrity_witness_uses_only_projected_source_columns_and_can_retry_an_alias() {
    let model = example::model();
    let (users, deals) = model.split_once("shop.Deal =").unwrap();
    let c = Case::new(users);
    c.users(7..=7);
    let deals = deals
        .split_once("local Paid =")
        .unwrap()
        .0
        .replace("Deal.buyer.id", "Deal.buyer.code");
    let source = |witness: &str| {
        format!(
            r#"{users}
User:declare("code",tq.Integer,{{inverse=true}})
User:declare("unused",tq.String)
{witness}
shop.Deal ={deals}"#
        )
    };
    let bad = r#"
local alias=User:materialized_as{database="dwh",table="USERS"}
alias.ID=User.id
alias.CODE=User.code
dwh.BAD=alias
"#;
    c.revise(&source(bad));
    let plan = c.preview("DEALS");
    assert_eq!(plan.action, Action::Unavailable);
    assert!(
        plan.diagnostics.iter().any(|d| d.contains("CODE")),
        "{:?}",
        plan.diagnostics
    );

    // Alternate names use the writer's actual SQLite pin. UNUSED is
    // absent from the source, but this witness never projects it.
    let good = r#"
local alias=User:materialized_as{database="DWH",table="users"}
alias.ID=User.code
alias.UNUSED=User.unused
dwh.GOOD=alias
"#;
    c.revise(&source(good).replace(
        "User:declare(\"code\",tq.Integer",
        "User:declare(\"code\",tq.String",
    ));
    assert_eq!(c.preview("DEALS").action, Action::Unavailable);

    c.revise(&source(&format!("{bad}{good}")));
    c.ingest(1, "snapshot", false, &[Deal(17, 7, Some(12), "paid")]);
    let plan = c.preview("DEALS");
    assert_eq!(plan.action, Action::Verify);
    assert_eq!(plan.check_definitions[0].target, "dwh.USERS");
    c.run("USERS", &[]);
}

#[test]
fn ordinary_alias_cannot_use_a_derived_copy_as_an_integrity_witness() {
    let model = example::model();
    let (users, deals) = model.split_once("shop.Deal =").unwrap();
    let c = Case::new(users);
    c.users(7..=7);
    // COPY has no head. A preexisting ordinary table with a matching row
    // cannot supply its proof, even under a different SQLite spelling.
    c.dwh
        .execute_batch("CREATE TABLE copy(ID INTEGER); INSERT INTO copy VALUES(7)")
        .unwrap();
    let deals = deals
        .split_once("local Paid =")
        .unwrap()
        .0
        .replace("Deal.buyer.id", "Deal.buyer.code");
    c.revise(&format!(
        r#"{users}
User:declare("code",tq.Integer,{{inverse=true}})
local copy=User:materialized_as{{database="dwh",table="COPY",refresh={{mode="full"}}}}
copy.ID=User.id
dwh.COPY=copy
local alias=User:materialized_as{{database="dwh",table="copy"}}
alias.ID=User.code
dwh.ALIAS=alias
shop.Deal ={deals}"#
    ));
    c.stage(1, &[Deal(17, 7, Some(12), "paid")]);
    c.publish("DEALS", 1, "snapshot", false);
    assert_eq!(c.preview("DEALS").action, Action::Unavailable);
    c.reject("DEALS", None);
}

#[test]
fn an_uninitialized_source_has_no_ordinary_witness_under_another_spelling() {
    let (before, catalog) = catalog_fk::MODEL.split_once("local users =").unwrap();
    let (_, after) = catalog.split_once("users.ID =").unwrap();
    let model = format!(
        r#"{before}
shop.Account = tq.dimension()
local Account = shop.Account
Account:declare("id",tq.Integer,{{inverse=true}})
Account:declare("version", tq.Integer)
Account:declare("ingested_at", tq.Time)
local accounts=Account:materialized_as{{database="dwh",table="U",
    changes={{input={{database="raw",table="U"}}}}}}
accounts.ID=Account.id
accounts.VERSION = Account.version
accounts.INGESTED_AT = Account.ingested_at
dwh.ACCOUNTS=accounts
local users=User:materialized_as{{database="dwh",table="u"}}
users.ID ={after}"#
    );
    let c = Case::new(&model);
    c.dwh
        .execute_batch("CREATE TABLE u(ID INTEGER,CODE TEXT); INSERT INTO u VALUES(7,'east')")
        .unwrap();
    c.stage(1, &[Deal(17, 7, None, "east")]);
    c.publish("DEALS", 1, "snapshot", false);
    let error = c.reject("DEALS", None);
    assert!(error.contains("integrity input"), "{error}");
}
