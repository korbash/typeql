//! Family descriptors are local Lua handles. Their fields and guards are
//! resolved by the saved model even without a namespace or a physical input.
use super::*;

#[test]
fn local_families_expose_states_and_nullable_object_references() {
    let mut p = Project::new();
    let source = r#"
local Account = tq.family{
    name = "crm.Account", key = tq.String, revision = tq.Integer,
    versions = {-1, 2, 1, -2, -3, -4, 0},
}
local H = Account.states
local v = H.version
H:declare("deleted", tq.True, {when = v:eq(-1)})
H:declare("label", tq.String, {when = v:gt(0)})
H:declare("region", tq.String, {when = v:gte(2)})
H:declare("legacy_label", tq.Number, {from = "label", when = v:eq(-2)})
H:declare("raw_region", tq.String, {from = "region", when = v:eq(-3)})
local Invoice = tq.family{name = "crm.Invoice", key = tq.String, revision = tq.Integer}
Invoice.states:declare("owner", Account.objects | nil)
return Invoice.states
"#;
    p.write("project.lua", Some(source));
    let invoice = display(&mut p, "project.lua");
    types(&invoice, &[("version", "1")]);
    assert_eq!(column(&invoice, "owner")["nullable"], true);

    p.write(
        "project.lua",
        Some(&source.replace("return Invoice.states", "return H")),
    );
    let account = display(&mut p, "project.lua");
    types(
        &account,
        &[
            ("version", "-1 | 2 | 1 | -2 | -3 | -4"),
            ("region", "String | Null"),
            ("legacy_label", "Number | Null"),
        ],
    );
    p.write(
        "project.lua",
        Some(&source.replace("return Invoice.states", "return Account.objects")),
    );
    let known = display(&mut p, "project.lua");
    types(&known, &[("version", "-1 | 2 | 1 | -2 | -3 | -4 | 0")]);
    assert_eq!(column(&known, "latest")["nullable"], true);
}

#[test]
fn version_guards_partition_one_field_and_key_sources_are_direct_projections() {
    let mut p = Project::new();
    p.write(
        "project.lua",
        Some(
            r#"
local Owner = tq.family{name = "demo.Owner", key = tq.String, revision = tq.Integer}
local H = tq.family{
    name = "demo.Balance", key = tq.String, revision = tq.Integer, versions = {3, 2, 1},
}.states
local v = H.version
H:declare("owner", Owner.objects, {from = H.key.id.key[1]})
local newer = v:is({2,3}):and_(v:lte(1):not_())
H:declare("amount", tq.Integer, {when = newer})
H:declare("amount", tq.String, {when = v:is_not(2,3):or_(v:lt(1))})
return H
"#,
        ),
    );
    let balance = display(&mut p, "project.lua");
    assert_eq!(column(&balance, "owner")["nullable"], false);
    types(&balance, &[("amount", "Integer | String")]);
}

#[test]
fn version_guards_cannot_depend_on_other_inputs_even_in_a_dead_operand() {
    let mut p = Project::new();
    for invalid in [
        "H.revision:eq(1)",
        "H.version:gt(0):or_(H.revision:eq(1))",
        "Other.states.version:eq(1)",
        "H:filter(H.revision:eq(7)).version:eq(1)",
        "H.version:eq(1.5)",
    ] {
        let source = format!(
            r#"
local H = tq.family{{name = "demo.H", key = tq.Integer, revision = tq.Integer}}.states
local Other = tq.family{{name = "demo.Other", key = tq.Integer, revision = tq.Integer}}
H:declare("value", tq.String, {{when = {invalid}}})
return H
"#
        );
        p.write("project.lua", Some(&source));
        rejected(&mut p, "project.lua", "when");
    }
}

#[test]
fn malformed_family_keeps_the_cause_on_both_handles() {
    let mut p = Project::new();
    p.write("project.lua", Some(r#"
local F = tq.family{name = "demo.Invalid", key = tq.Integer, revision = tq.Integer, versions = {0, 1}}
local state_version = F.states.version
local object_version = F.objects.version
return F.objects
"#));
    let diagnostics = saved(&mut p).diagnostics(None).unwrap();
    assert!(!diagnostics.is_empty());
    for diagnostic in diagnostics {
        assert!(
            !diagnostic.message.contains("unresolved graph reference"),
            "{diagnostic}"
        );
    }
}
