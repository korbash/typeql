//! Catalog rows are checked when the table is published, even without
//! require_storage, a query, or any consumer running data-tests.
use super::{assert_errors, Model};

const SCHEMA: &str = r#"
local ns = tq.namespace('shop')
tq.use(ns)
tq.set_default_namespace(ns)
ns.Deal = tq.dimension()
local D = ns.Deal
D:declare('id', tq.Integer, {inverse = true})
D:declare('version', tq.Integer)
D:declare('fee', tq.Number, {when = D.version:gte(2)})
return true
"#;

const TABLE: &str = r#"
local shop = tq.use('shop')
local D = shop.Deal
local t = tq.catalog{schema=D, rows={{ID=1,V=1},{ID=2,V=2,F=0}}}
t.ID = D.id
t.F = D.fee
t.V = D.version
tq.namespace('store').DEALS = t
return true
"#;

#[test]
fn raw_values_must_match_both_sides_of_when_on_every_saved_build() {
    let model = Model::new(&[("schema.lua", SCHEMA), ("table.lua", TABLE)]);
    assert_errors(&model.rebuild(), &[]);
    let outside = "catalog row 1 violates when for column F, expected NULL";
    let missing = "catalog row 2 violates when for column F, expected a value";
    assert_errors(
        &model.save("table.lua", &TABLE.replace("V=1", "V=1,F=9")),
        &[outside],
    );
    assert_errors(
        &model.save("table.lua", &TABLE.replace(",F=0", "")),
        &[missing],
    );
    assert_errors(&model.save("table.lua", TABLE), &[]);
    assert_errors(
        &model.save("schema.lua", &SCHEMA.replace("gte(2)", "gte(3)")),
        &["catalog row 2 violates when for column F, expected NULL"],
    );
    assert_errors(&model.save("schema.lua", SCHEMA), &[]);
}

#[test]
fn missing_or_conflicting_operands_cannot_be_replaced_by_a_stored_predicate() {
    let other = TABLE
        .replace("t.V = D.version", "t.P = D.version:gte(2)")
        .replace("V=1", "P=false")
        .replace("V=2", "P=true");
    let model = Model::new(&[("schema.lua", SCHEMA), ("table.lua", &other)]);
    assert_errors(
        &model.rebuild(),
        &["catalog column F requires a direct binding of version for when"],
    );
    let empty = other.replace("{ID=1,P=false},{ID=2,P=true,F=0}", "");
    assert_errors(&model.save("table.lua", &empty), &[]);
    let conflict = TABLE
        .replace("t.V = D.version", "t.V = D.version\nt.W = D.version")
        .replace("V=1", "V=1,W=1")
        .replace("V=2", "V=2,W=1");
    assert_errors(
        &model.save("table.lua", &conflict),
        &["catalog row 2 has conflicting values for when argument in column W"],
    );
}

#[test]
fn membership_conjunction_null_and_field_comparisons_use_the_actual_row() {
    let source = r#"
local ns = tq.namespace('shop')
tq.set_default_namespace(ns)
tq.use(ns)
ns.Deal = tq.dimension()
local D = ns.Deal
local function v(n) return tq.value(tq.Integer, n) end
D:declare('version', v(1) | v(2) | nil)
D:declare('start', tq.Integer)
D:declare('country', tq.String | nil)
D:declare('active', tq.Bool | nil)
D:declare('fee', tq.Number, {when=D.version:gte(D.start):and_(D.country:is('DE', 'IT'))})
D:declare('note', tq.String | nil, {when=D.country:is_not('IT', nil)})
D:declare('flag', tq.Bool, {when=D.active})
local t = tq.catalog{schema=D, rows={
  {V=1,S=2,C='DE',A=true,B=false},
  {V=2,S=2,C='IT',A=false,F=0},
  {S=1,C='DE',N=''},
  {V=2,S=1},
}}
t.V=D.version
t.S=D.start
t.C=D.country
t.A=D.active
t.F=D.fee
t.N=D.note
t.B=D.flag
ns.Deals=t
return true
"#;
    let model = Model::new(&[("model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    for (old, new, diagnostic) in [
        (
            "F=0",
            "F=nil",
            "catalog row 2 violates when for column F, expected a value",
        ),
        (
            "N=''",
            "N='',F=0",
            "catalog row 3 violates when for column F, expected NULL",
        ),
        (
            "C='IT'",
            "C='IT',N=''",
            "catalog row 2 violates when for column N, expected NULL",
        ),
        (
            "A=false",
            "A=false,B=false",
            "catalog row 2 violates when for column B, expected NULL",
        ),
        (
            "V=2,S=1",
            "V=2,S=1,F=0",
            "catalog row 4 violates when for column F, expected NULL",
        ),
    ] {
        assert_errors(
            &model.save("model.lua", &source.replace(old, new)),
            &[diagnostic],
        );
    }
}

#[test]
fn a_typed_constant_can_supply_the_operand_but_unknown_order_is_diagnostic() {
    let constant = TABLE
        .replace("t.V = D.version", "t[tq.value(tq.Integer, 2)] = D.version")
        .replace("V=1", "F=9")
        .replace("V=2,", "");
    let model = Model::new(&[("schema.lua", SCHEMA), ("table.lua", &constant)]);
    assert_errors(&model.rebuild(), &[]);
    assert_errors(
        &model.save("table.lua", &constant.replace(",F=9", "")),
        &["catalog row 1 violates when for column F, expected a value"],
    );
    // The ordering of untyped strings depends on database collation.
    let schema = SCHEMA
        .replace("'version', tq.Integer", "'version', tq.String")
        .replace("gte(2)", "gte('M')");
    let table = TABLE.replace("V=1", "V='A'").replace("V=2", "V='Z'");
    let model = Model::new(&[("schema.lua", &schema), ("table.lua", &table)]);
    assert_errors(
        &model.rebuild(),
        &["catalog row 1 cannot prove when for column F"],
    );
}

#[test]
fn reference_presence_uses_the_physical_key_and_exact_temporal_operands() {
    let source = r#"
local ns = tq.namespace('shop')
tq.set_default_namespace(ns)
tq.use(ns)
ns.User = tq.dimension()
ns.User:declare('id', tq.Integer, {inverse = true})
local users = tq.catalog{schema=ns.User, rows={{ID=0}}}
users.ID = ns.User.id
ns.Users = users
ns.Deal = tq.dimension()
local D = ns.Deal
local function time(s) return tq.value(tq.Time, s) end
D:declare('at', tq.Time | nil)
D:declare('buyer', ns.User, {when=D.at:gte(time('2025-01-01T10:00:00Z'))})
local t = tq.catalog{schema=D, rows={
  {T=time('2025-01-01T09:59:59.999999999Z')},
  {T=time('2025-01-01T12:00:00+02:00'),U=0},
  {},
}}
t.T = D.at
t.U = D.buyer.id
ns.Deals = t
return true
"#;
    let model = Model::new(&[("model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    assert_errors(
        &model.save("model.lua", &source.replace(",U=0", "")),
        &["catalog row 2 violates when for column U, expected a value"],
    );
    assert_errors(
        &model.save("model.lua", &source.replace("  {},", "  {U=0},")),
        &["catalog row 3 violates when for column U, expected NULL"],
    );
}
