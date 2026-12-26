//! A pointwise read on a union should reuse the row found by the reference.
//! Its presence and applicability are independent of nullable projected fields.
use super::*;

const QUERY: &str = r#"
local n=tq.namespace("items")
local db=tq.namespace("warehouse")
local p=tq.namespace("fields")
local function catalog(name)
    n[name]=tq.dimension{key=tq.Integer}
    local d=n[name]:with_namespace(n)
    d:declare("title",tq.String|nil)
    d:declare("active",tq.Bool|nil)
    local t=n[name]:materialized_as{database="lab",table=name}
    t.K=d.id.key[1]
    t.T=d.title
    t.A=d.active
    db[name]=t
    return d
end
local book=catalog("Books")
local game=catalog("Games")
local disc=catalog("Discs")
local books=BOOK_DOMAIN
local discs=n.Discs:filter(disc.active)
n.Stock=tq.one_of{books,n.Games,discs}
local S=n.Stock
local s=S:with_namespace(p)
s.label=S:case{{S:is(books),books:with_namespace(n).title},
    {S:is(n.Games),game.title},{S:is(discs),discs:with_namespace(n).title}}
s.caption=s.label:coalesce("?")
n.Line=tq.dimension{key=tq.Integer}
local line=n.Line:with_namespace(n)
line:declare("number",tq.Integer|nil)
line.item=book.id.key[1]:inverse(line.number)
local t=n.Line:materialized_as{database="lab",table="Lines"}
t.P=line.id.key[1]
t.K=line.number
db.Lines=t
local out=n.Line:with_namespace(tq.file_namespace())
local item=line.item:with_namespace(p)
out.pos=line.id.key[1]
out.label=item.label
out.caption=item.caption
return out
"#;

fn check(domain: &str, expected: Value) {
    let source = QUERY.replace("BOOK_DOMAIN", domain);
    check_query(&source, 1, expected)
}

fn check_query(source: &str, joins: usize, expected: Value) {
    check_output(source, Some(joins), expected)
}

fn check_output(source: &str, joins: Option<usize>, expected: Value) {
    let model = Model::new(&[("report.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let query = aggregate_sql(&model, "report.lua");
    let sql = query["sql"].as_str().unwrap();
    let mut tables = json!([
        {"database":"lab","name":"Lines","fields":[{"name":"P","kind":"integer"},{"name":"K","kind":"integer"}],
            "rows":[{"P":1,"K":7},{"P":2,"K":7},{"P":3,"K":8},{"P":4,"K":9},{"P":5,"K":10},{"P":6}]},
        {"database":"lab","name":"Books","fields":[{"name":"K","kind":"integer"},{"name":"T","kind":"string"},{"name":"A","kind":"boolean"}],
            "rows":[{"K":7,"T":"red","A":false},{"K":8,"A":true},{"K":9,"T":"blue"}]}
    ]);
    if source.contains("t.K=line.item.id.key[1]") {
        // A stored composition requires every non-null key to identify a fact.
        tables[0]["rows"][4]["K"] = Value::Null;
    }
    assert_eq!(
        sql_execution::check(
            &json!({"tables":tables,
            "queries":[{"name":"found row","sql":sql,"parameters":query["parameters"],
                "expected":expected}]}),
            false
        ),
        1,
        "{sql}"
    );
    if let Some(joins) = joins {
        let profile = sql_execution::profile(sql);
        assert_eq!(profile.occurrences("join:left"), joins, "{sql}");
    }
}

#[test]
fn a_published_check_observes_its_null_argument_and_retains_the_fact() {
    let source = r#"
local A=tq.Empty|nil
local n=tq.namespace("domains")
n.OnlyNull=A
local checks=n.OnlyNull:with_namespace(tq.file_namespace("checks"))
local missing=A:is()
checks.missing=missing
local report=tq.Unit:with_namespace(tq.file_namespace("answer"))
report.direct=missing:at(nil)
report.by_name=checks.missing:at(nil)
report.observations=checks.missing:defined():count()
report.negative=A:is_not():at(nil)
report.empty=A:filter(A:is_not()):count()
return report
"#;
    check_output(
        source,
        None,
        json!([{"direct":true,"by_name":true,"observations":1,"negative":false,"empty":null}]),
    );
}

#[test]
fn dynamic_membership_uses_rows_even_when_their_only_key_is_null() {
    let source = QUERY.replace("BOOK_DOMAIN", "n.Books").replace(
        "return out",
        r#"
local A=tq.Empty|nil
local p=A:is()
local report=n.Line:with_namespace(tq.file_namespace("answer"))
report.position=line.id.key[1]
report.in_defined=line.number:is(p:defined())
report.in_empty=line.number:is(A:filter(A:is_not()))
report.applied=p:at(line.number)
return report
"#,
    );
    check_output(
        &source,
        None,
        json!([
            {"position":1,"in_defined":false,"in_empty":false,"applied":null},
            {"position":2,"in_defined":false,"in_empty":false,"applied":null},
            {"position":3,"in_defined":false,"in_empty":false,"applied":null},
            {"position":4,"in_defined":false,"in_empty":false,"applied":null},
            {"position":5,"in_defined":false,"in_empty":false,"applied":null},
            {"position":6,"in_defined":true,"in_empty":false,"applied":true}
        ]),
    );
}

#[test]
fn applying_checks_to_the_unit_literal_keeps_their_boolean_result() {
    let source = r#"
local report=tq.Unit:with_namespace(tq.file_namespace())
report.missing=tq.Unit:is():at(tq.unit)
report.present=tq.Unit:is_not():at(tq.unit)
return report
"#;
    check_output(source, None, json!([{"missing":false, "present":true}]));
}

#[test]
fn preimage_of_null_keeps_absent_references_missing_profiles_and_null_fields() {
    let source = QUERY.replace("BOOK_DOMAIN", "n.Books").replace(
        "return out",
        r#"
n.Missing=n.Line:filter(item.label:is())
local report=n.Missing:with_namespace(tq.file_namespace("missing"))
report.position=line.id.key[1]
report.has_key=line.number:is_not()
report.has_profile=line.item:is_not()
return report
"#,
    );
    check_output(
        &source,
        None,
        json!([
            {"position":3,"has_key":true,"has_profile":true},
            {"position":5,"has_key":true,"has_profile":false},
            {"position":6,"has_key":false,"has_profile":false}
        ]),
    );
}

#[test]
fn a_shadowing_arm_still_excludes_its_rows_when_it_misses_the_target() {
    let source = QUERY.replace("BOOK_DOMAIN", "n.Books").replace(
        "return out",
        r#"
local pos=line.id.key[1]
local selected=n.Line:case{{item.label:eq("red"),"excluded"},
                           {pos:gte(1),"included"},
                           {pos:gte(5),"unreachable"},default="other"}
n.Selected=n.Line:filter(selected:is("included"))
local report=n.Selected:with_namespace(tq.file_namespace("selected"))
report.position=pos
return report
"#,
    );
    // Missing titles give SQL NULL for the first condition, so fall through.
    check_output(
        &source,
        None,
        json!([{"position":3},{"position":4},{"position":5},{"position":6}]),
    );
}

#[test]
fn preimage_of_a_sum_is_evaluated_after_grouping_each_key_once() {
    let source = QUERY.replace("BOOK_DOMAIN", "n.Books").replace(
        "return out",
        r#"
local groups=line.number:image{"number"}
groups.total=line.id.key[1]:sum{by=line.number}
groups.observations=n.Line:count{by=line.number}
n.Totals=groups:filter(groups.total:is(3))
local report=n.Totals:with_namespace(tq.file_namespace("totals"))
report.number=groups.number
report.observations=groups.observations
return report
"#,
    );
    // No single row contributes 3 to key 7. Both observations are required.
    check_output(
        &source,
        None,
        json!([{"number":7,"observations":2},{"number":8,"observations":1}]),
    );
}

#[test]
fn unrelated_union_filter_preserves_found_rows() {
    check(
        "n.Books",
        json!([
            {"pos":1,"label":"red","caption":"red"},
            {"pos":2,"label":"red","caption":"red"},
            {"pos":3,"label":null,"caption":"?"},
            {"pos":4,"label":"blue","caption":"blue"},
            {"pos":5,"label":null,"caption":null},
            {"pos":6,"label":null,"caption":null}
        ]),
    );
}

#[test]
fn filtered_union_target_still_requires_the_predicate() {
    check(
        "n.Books:filter(book.active)",
        json!([
            {"pos":1,"label":null,"caption":null},
            {"pos":2,"label":null,"caption":null},
            {"pos":3,"label":null,"caption":"?"},
            {"pos":4,"label":null,"caption":null},
            {"pos":5,"label":null,"caption":null},
            {"pos":6,"label":null,"caption":null}
        ]),
    );
}

#[test]
fn same_type_overlapping_filters_do_not_bind_siblings_as_members() {
    // Red books and active books may overlap. The name "Stock" includes both,
    // yet only its active members satisfy the first arm.
    let source = QUERY
        .replace("BOOK_DOMAIN", "n.Books:filter(book.active)")
        .replace(
            "tq.one_of{books,n.Games,discs}",
            r#"books | n.Books:filter(book.title:eq("red")) | n.Games | discs"#,
        )
        .replace(
            r#"S:case{{S:is(books),books:with_namespace(n).title},
    {S:is(n.Games),game.title},{S:is(discs),discs:with_namespace(n).title}}"#,
            r#"S:case{{S:is(books),"active"},default="other"}"#,
        );
    check_query(
        &source,
        1,
        json!([
            {"pos":1,"label":"other","caption":"other"},
            {"pos":2,"label":"other","caption":"other"},
            {"pos":3,"label":"active","caption":"active"},
            {"pos":4,"label":null,"caption":null},
            {"pos":5,"label":null,"caption":null},
            {"pos":6,"label":null,"caption":null}
        ]),
    );
}

#[test]
fn two_paths_to_the_same_book_catalog_keep_two_lookups() {
    let source = QUERY.replace("BOOK_DOMAIN", "n.Books").replace(
        "out.caption=item.caption",
        "out.caption=book.id.key[1]:inverse(line.id.key[1] + 5):with_namespace(p).caption",
    );
    check_query(
        &source,
        2,
        json!([
            {"pos":1,"label":"red","caption":null},
            {"pos":2,"label":"red","caption":"red"},
            {"pos":3,"label":null,"caption":"?"},
            {"pos":4,"label":"blue","caption":"blue"},
            {"pos":5,"label":null,"caption":null},
            {"pos":6,"label":null,"caption":null}
        ]),
    );
}

#[test]
fn bound_reference_reuses_the_same_row_as_an_explicit_lookup() {
    let source = QUERY
        .replace("BOOK_DOMAIN", "n.Books")
        .replace(
            "line:declare(\"number\",tq.Integer|nil)\nline.item=book.id.key[1]:inverse(line.number)",
            "line:declare(\"item\",n.Books|nil)",
        )
        .replace("t.K=line.number", "t.K=line.item.id.key[1]");
    assert!(source.contains("line:declare(\"item\",n.Books|nil)"));
    check_query(
        &source,
        1,
        json!([
            {"pos":1,"label":"red","caption":"red"},
            {"pos":2,"label":"red","caption":"red"},
            {"pos":3,"label":null,"caption":"?"},
            {"pos":4,"label":"blue","caption":"blue"},
            {"pos":5,"label":null,"caption":null},
            {"pos":6,"label":null,"caption":null}
        ]),
    );
}

#[test]
fn an_inline_membership_predicate_keeps_its_own_formula_inputs() {
    // All titled books are inactive or have an unknown flag. The only
    // active book has no title. A match would produce a non-null caption.
    let source = QUERY.replace(
        "BOOK_DOMAIN",
        "book.title:defined() & n.Books:filter(book.active)",
    );
    check_output(
        &source,
        None,
        json!([
            {"pos":1,"label":null,"caption":null},
            {"pos":2,"label":null,"caption":null},
            {"pos":3,"label":null,"caption":null},
            {"pos":4,"label":null,"caption":null},
            {"pos":5,"label":null,"caption":null},
            {"pos":6,"label":null,"caption":null}
        ]),
    );
}
