//! Compare every independent counterexample and summary on the full and
//! changed populations. The previous snapshot satisfies all row promises.
use super::*;

const DEALS: &str = r#"
local n = tq.namespace("shop")
local w = tq.namespace("dwh")
tq.use(n)
tq.set_default_namespace(n)
n.Deal = tq.dimension()
local Deal = n.Deal
Deal:declare("id", tq.Number, {inverse = true})
Deal:declare("tier", tq.Number | nil)
local eligible = Deal.tier:gte(2)
Deal:declare("discount", tq.Number, {when = eligible})
Deal:declare("gift", tq.String | nil, {when = eligible})
local d = Deal:materialized_as{database = "dwh", table = "DEALS"}
d.ID = Deal.id
d.TIER = Deal.tier
d.CACHED = eligible
d.DISCOUNT = Deal.discount
d.GIFT = Deal.gift
w.DEALS = d
"#;

fn deals() -> Connection {
    let db = fixture_database();
    db.execute_batch(
        "ATTACH ':memory:' AS dwh;
         ATTACH ':memory:' AS earlier;
         CREATE TABLE dwh.DEALS(ID INTEGER, TIER INTEGER, DISCOUNT INTEGER, GIFT TEXT, CACHED INTEGER);
         INSERT INTO dwh.DEALS VALUES
           (1,1,NULL,NULL,0), (2,2,0,NULL,1), (3,3,5,'yes',1),
           (4,NULL,NULL,NULL,NULL), (5,2,0,NULL,1), (6,3,8,'x',1), (7,1,NULL,NULL,0);
         CREATE TABLE earlier.DEALS AS SELECT * FROM dwh.DEALS;",
    ).unwrap();
    db
}

fn checked<'a>(manifest: &'a StatisticsManifest, kind: CheckKind, column: &str) -> &'a Check {
    manifest
        .checks
        .iter()
        .find(|c| c.kind == kind && c.guarantee.contains(column))
        .unwrap_or_else(|| panic!("missing {kind:?} for {column}"))
}

#[test]
fn checking_a_product_never_parses_a_variant_string_as_a_second_document() {
    let source = r#"
local n=tq.namespace("instrument")
local w=tq.namespace("dwh")
local R=tq.dimension()
n.Record=R
local E=n.Record:with_namespace(n)
E:declare("id",tq.Integer,{inverse=true})
E:declare("doc",tq.product{units=tq.String(tq.Integer)})
local t=n.Record:materialized_as{database="dwh",table="MEASUREMENTS",key={"K"}}
t.K=E.id
t.DOC=E.doc
w.Measurements=t
"#;
    let (_project, model) = table_model(source);
    let tests = interrupt::with_engine_work(|| model.saved.data_tests()).unwrap();
    let test = tests
        .iter()
        .find(|t| t.id.ends_with(":DOC") && t.id.starts_with("value_type:"))
        .unwrap();
    let sql = test.sql.as_deref().unwrap();
    let db = fixture_database();
    db.execute_batch(
        r#"ATTACH ':memory:' AS dwh;
        CREATE TABLE dwh.MEASUREMENTS(K INTEGER, DOC);
        INSERT INTO dwh.MEASUREMENTS VALUES
            (1, '{"units":"7","more":false}'),
            (2, TO_VARIANT(PARSE_JSON('{"units":"7","other":[1]}'))),
            (3, TO_VARIANT('{"units":"7"}')),
            (4, TO_VARIANT(PARSE_JSON('[7]'))),
            (5, 'null'), (6, '{'), (7, '{"units":7}'),
            (8, '{"units":"x"}'), (9, '{"units":"0.25"}');"#,
    )
    .unwrap();
    let mut ids = rows(&db, sql)
        .into_iter()
        .map(|r| match r[0] {
            Cell::Integer(id) => id,
            _ => panic!("missing key"),
        })
        .collect::<Vec<_>>();
    ids.sort_unstable();
    assert_eq!(ids, [3, 4, 5, 6, 7, 8, 9]);
}

#[test]
fn product_checks_keep_string_kind_and_filter_on_raw_nested_roles() {
    let source = r#"
local n=tq.namespace("instrument")
local w=tq.namespace("dwh")
tq.use(n)
tq.set_default_namespace(n)
n.Reading=tq.dimension()
local R=n.Reading
R:declare("id",tq.Integer,{inverse=true})
R:declare("detail",tq.product{
    code=tq.Integer,
    info=tq.product{units=tq.String(tq.Integer), rate=tq.String(tq.Number)|nil}
})
local t=R:materialized_as{database="dwh",table="MEASUREMENTS",json={DOC="text"}}
t.ID=R.id
t.DOC=R.detail
t:with_inverse(function(r) return r:filter(r.DOC.code:eq(1)) end)
w.Measurements=t
R:require_storage()
"#;
    let (_project, model) = table_model(source);
    let tests = interrupt::with_engine_work(|| model.saved.data_tests()).unwrap();
    let test = tests
        .iter()
        .find(|t| t.id.ends_with(":DOC") && t.id.starts_with("value_type:"))
        .unwrap();
    let sql = test.sql.as_deref().unwrap();
    assert!(
        sql.contains("GET_PATH") && sql.contains("TRY_TO_DECFLOAT")
            && sql.contains("TRY_PARSE_JSON") && !sql.contains("SYSTEM$TYPEOF"),
        "{sql}"
    );
    let db = fixture_database();
    db.execute_batch(
        r#"ATTACH ':memory:' AS dwh;
        CREATE TABLE dwh.MEASUREMENTS(ID INTEGER, DOC TEXT);
        INSERT INTO dwh.MEASUREMENTS VALUES
            (1,'{"code":1,"info":{"units":"7","rate":"0.25","debug":false}}'),
            (2,'{"code":1,"info":{"units":"7"}}'),
            (3,'{"code":1,"info":{"units":"0.25"}}'),
            (4,'{"code":1,"info":{"units":7}}'),
            (5,'{"code":1,"info":{"units":"7","rate":"xyz"}}'),
            (6,'{"code":1,"info":{"units":null}}'),
            (7,'{"code":1,"info":{}}'),
            (8,'{"code":2}'), (9,'{'), (10,'{"code":"1"}'),
            (11,'{"code":1.25}'), (12,'{"code":1,"info":{"units":"7","rate":null}}');"#,
    )
    .unwrap();
    let mut ids = rows(&db, sql)
        .into_iter()
        .map(|r| match r[0] {
            Cell::Integer(id) => id,
            _ => panic!("missing key"),
        })
        .collect::<Vec<_>>();
    ids.sort_unstable();
    assert_eq!(ids, [3, 4, 5, 6, 7]);
}

#[test]
fn conditional_checks_recompute_the_guard_on_each_physical_row() {
    let (_project, model) = table_model(DEALS);
    let db = deals();
    let (partial, scoped) = plan(&model, &["DEALS"]);
    assert!(!scoped.is_empty());
    assert!(verify(&model, &db, &partial).values().all(|n| *n == 0));

    // Enter, leave and lose eligibility without changing the property or
    // stored flag. Also change just the property, and duplicate a bad row.
    db.execute_batch(
        "UPDATE dwh.DEALS SET TIER=2 WHERE ID=1;
         UPDATE dwh.DEALS SET TIER=1 WHERE ID=2;
         UPDATE dwh.DEALS SET TIER=NULL WHERE ID=3;
         INSERT INTO dwh.DEALS SELECT * FROM dwh.DEALS WHERE ID=3;
         UPDATE dwh.DEALS SET GIFT='' WHERE ID=4;
         UPDATE dwh.DEALS SET DISCOUNT=NULL, GIFT=NULL WHERE ID=6;
         UPDATE dwh.DEALS SET DISCOUNT=1 WHERE ID=7;",
    )
    .unwrap();
    let counts = verify(&model, &db, &partial);
    let tests = interrupt::with_engine_work(|| model.saved.data_tests()).unwrap();
    for (column, expected) in [
        ("DISCOUNT", vec![1, 2, 3, 3, 6, 7]),
        ("GIFT", vec![3, 3, 4]),
    ] {
        let claim = checked(&partial, CheckKind::When, column);
        let sql = evidence(claim).expect("an independent predicate");
        assert!(sql.contains("earlier"), "{sql}");
        assert_eq!(counts[&claim.id], expected.len());
        let test = tests.iter().find(|t| t.fingerprint == claim.id).unwrap();
        assert_eq!(test.id, format!("when:dwh.DEALS:{column}"));
        assert_eq!(test.columns, ["TIER", column]);
        let bad = rows(&db, test.sql.as_deref().unwrap());
        assert_eq!(bad, rows(&db, sql));
        let ids = bad.iter().map(|row| row[0].clone()).collect::<Vec<_>>();
        assert_eq!(
            ids,
            expected.into_iter().map(Cell::Integer).collect::<Vec<_>>()
        );
        if column == "DISCOUNT" {
            assert_eq!(
                bad[1],
                [Cell::Integer(2), Cell::Integer(1), Cell::Integer(0)]
            );
        }
    }
}

#[test]
fn full_equation_is_evaluated_on_physical_nulls() {
    let source = DEALS.replace(
        "d.DISCOUNT = Deal.discount",
        r#"
local row = d:row{DISCOUNT = tq.Number | nil, BACKUP = tq.Number | nil}
d[row.DISCOUNT:coalesce(row.BACKUP)] = Deal.discount"#,
    );
    let (_project, model) = table_model(&source);
    let db = deals();
    db.execute_batch(
        "ALTER TABLE earlier.DEALS ADD COLUMN BACKUP INTEGER;
         ALTER TABLE dwh.DEALS ADD COLUMN BACKUP INTEGER;
         UPDATE dwh.DEALS SET BACKUP=0 WHERE ID=1;
         UPDATE dwh.DEALS SET DISCOUNT=NULL, BACKUP=0 WHERE ID=2;",
    )
    .unwrap();
    let (partial, _) = plan(&model, &["DEALS"]);
    let counts = verify(&model, &db, &partial);
    let check = checked(&partial, CheckKind::When, "BACKUP");
    assert_eq!(counts[&check.id], 1);
    assert_eq!(rows(&db, evidence(check).unwrap())[0][0], Cell::Integer(1));
}

#[test]
fn missing_operand_cannot_be_substituted_by_a_saved_predicate() {
    let (_project, model) = table_model(&DEALS.replace("d.TIER = Deal.tier", ""));
    for column in ["GIFT", "DISCOUNT"] {
        let check = checked(&model.manifest, CheckKind::When, column);
        assert!(matches!(&check.evidence, Evidence::NoEvidence{reason} if !reason.is_empty()));
    }
}

#[test]
fn a_new_condition_requires_a_new_baseline_even_on_identical_rows() {
    let (_old_project, old) = table_model(DEALS);
    let (_project, model) = table_model(&DEALS.replace(":gte(2)", ":gte(3)"));
    let before = checked(&old.manifest, CheckKind::When, "DISCOUNT");
    let after = checked(&model.manifest, CheckKind::When, "DISCOUNT");
    assert_ne!(before.id, after.id);
    let db = deals();
    assert!(rows(&db, evidence(before).unwrap()).is_empty());
    assert_eq!(rows(&db, evidence(after).unwrap()).len(), 2);
    let stale = interrupt::with_engine_work(|| {
        model.saved.scoped_data_tests(
            &old.manifest,
            &BTreeMap::from([("dwh.DEALS".into(), ("earlier".into(), "DEALS".into()))]),
            &old.manifest.jobs.iter().map(|j| j.id.clone()).collect(),
        )
    });
    assert!(matches!(stale, Err(CoreError::InputConflict(_))));
}

#[test]
fn conditional_reference_checks_presence_even_for_valid_foreign_keys() {
    let source = DEALS
        .replace(
            "local d = Deal:materialized_as",
            r#"
n.User = tq.dimension()
local User = n.User
User:declare("id", tq.Number, {inverse = true})
local u = User:materialized_as{database = "dwh", table = "USERS"}
u.ID = User.id
w.USERS = u
Deal:declare("buyer", User, {when = eligible})
local d = Deal:materialized_as"#,
        )
        .replace("w.DEALS = d", "d.BUYER_ID = Deal.buyer.id\nw.DEALS = d");
    let (_project, model) = table_model(&source);
    let db = deals();
    db.execute_batch(
        "CREATE TABLE dwh.USERS(ID INTEGER);
         INSERT INTO dwh.USERS VALUES (100);
         ALTER TABLE dwh.DEALS ADD COLUMN BUYER_ID INTEGER;
         UPDATE dwh.DEALS SET BUYER_ID=100 WHERE TIER>=2;
         CREATE TABLE earlier.USERS AS SELECT * FROM dwh.USERS;
         DROP TABLE earlier.DEALS;
         CREATE TABLE earlier.DEALS AS SELECT * FROM dwh.DEALS;
         UPDATE dwh.DEALS SET BUYER_ID=100 WHERE ID=1;
         UPDATE dwh.DEALS SET BUYER_ID=NULL WHERE ID=2;",
    )
    .unwrap();
    let (partial, _) = plan(&model, &["DEALS", "USERS"]);
    let check = checked(&partial, CheckKind::When, "BUYER_ID");
    let counts = verify(&model, &db, &partial);
    assert_eq!(counts[&check.id], 2);
}

#[test]
fn an_alternative_publication_cannot_hide_a_violation() {
    let source = format!(
        r#"{DEALS}
local a = Deal:materialized_as{{database = "dwh", table = "ALTERNATE"}}
a.ID = Deal.id
a.TIER = Deal.tier
a.DISCOUNT = Deal.discount
a.GIFT = Deal.gift
w.ALTERNATE = a
"#
    );
    let (_project, model) = table_model(&source);
    let db = deals();
    db.execute_batch(
        "CREATE TABLE dwh.ALTERNATE AS SELECT * FROM dwh.DEALS;
         UPDATE dwh.DEALS SET DISCOUNT=42 WHERE ID=1;",
    )
    .unwrap();
    let checks = interrupt::with_engine_work(|| model.saved.data_tests()).unwrap();
    for (table, count) in [("DEALS", 1), ("ALTERNATE", 0)] {
        let test = checks
            .iter()
            .find(|c| c.id == format!("when:dwh.{table}:DISCOUNT"))
            .unwrap();
        assert_eq!(rows(&db, test.sql.as_deref().unwrap()).len(), count);
    }
}

#[test]
fn eligibility_evidence_is_required_only_for_measurements_using_the_property() {
    let source = DEALS.replace("w.DEALS = d", "d.ZERO = Deal.discount:eq(0)\nw.DEALS = d");
    let (_project, model) = table_model(&source);
    let manifest = &model.manifest;
    let discount = checked(manifest, CheckKind::When, "DISCOUNT");
    let gift = checked(manifest, CheckKind::When, "GIFT");
    let mut used = false;
    for counter in manifest.jobs.iter().flat_map(|job| &job.columns) {
        if let CounterSource::Observation { prerequisites, .. } = &counter.source {
            assert!(!prerequisites.contains(&gift.id));
            used |= prerequisites.contains(&discount.id);
        }
    }
    assert!(used, "the zero-discount observation must be checked");
}

const OPTIONAL: &str = r#"
local n = tq.namespace("shop")
local w = tq.namespace("dwh")
tq.use(n)
tq.set_default_namespace(n)
n.Deal = tq.dimension()
local D = n.Deal
D:declare("id", tq.Number, {inverse = true})
D:declare("flag", tq.Bool | nil)
D:declare("fee", tq.Number, {when = D.flag:is(nil)})
local all = D:materialized_as{database = "dwh", table = "DEALS"}
all.ID = D.id
w.DEALS = all
local extra = D:materialized_as{database = "dwh", table = "FEES", optional = true}
extra.ID = D.id
extra.FLAG = D.flag
extra.FEE = D.fee
w.FEES = extra
"#;

fn optional_data() -> Connection {
    let db = fixture_database();
    db.execute_batch(
        "ATTACH ':memory:' AS dwh;
         ATTACH ':memory:' AS earlier;
         CREATE TABLE dwh.DEALS(ID INTEGER);
         CREATE TABLE dwh.FEES(ID INTEGER, FLAG INTEGER, FEE INTEGER);
         INSERT INTO dwh.DEALS VALUES (1), (2), (3);
         INSERT INTO dwh.FEES VALUES (1,NULL,0), (2,NULL,7), (3,NULL,4);
         CREATE TABLE earlier.DEALS AS SELECT * FROM dwh.DEALS;
         CREATE TABLE earlier.FEES AS SELECT * FROM dwh.FEES;
         DELETE FROM dwh.FEES WHERE ID=1;
         UPDATE dwh.FEES SET FEE=NULL WHERE ID=2;
         INSERT INTO dwh.DEALS VALUES (4);",
    )
    .unwrap();
    db
}

#[test]
fn missing_optional_checks_see_deletions_and_new_facts_in_both_snapshots() {
    let (_project, model) = table_model(OPTIONAL);
    let db = optional_data();
    let (partial, scoped) = plan(&model, &["DEALS", "FEES"]);
    let counts = verify(&model, &db, &partial);
    let claims = interrupt::with_engine_work(|| model.saved.data_tests()).unwrap();
    for (name, ids) in [
        ("when:dwh.FEES:FEE", vec![2]),
        ("when:dwh.FEES:FEE:missing:dwh.DEALS", vec![1, 4]),
    ] {
        let detail = claims.iter().find(|test| test.id == name).unwrap();
        let bad = rows(&db, detail.sql.as_deref().unwrap());
        assert_eq!(
            bad.iter().map(|row| row[0].clone()).collect::<Vec<_>>(),
            ids.into_iter().map(Cell::Integer).collect::<Vec<_>>()
        );
        assert_eq!(counts[&detail.fingerprint], bad.len());
        let job = partial
            .jobs
            .iter()
            .find(|job| {
                job.columns.iter().any(|c| match &c.source {
                    CounterSource::Violations { checks } => checks.contains(&detail.fingerprint),
                    CounterSource::Observation { .. } => false,
                })
            })
            .unwrap();
        assert!(scoped.contains(&job.id));
        if name.contains(":missing") {
            assert_eq!(job.inputs.len(), 2);
            assert!(job.sql.contains("earlier"), "{}", job.sql);
        }
    }
}

#[test]
fn missing_optional_equation_computes_coalesce_on_the_all_null_row() {
    let source = OPTIONAL.replace(
        "extra.FEE = D.fee",
        r#"
local row = extra:row{FEE = tq.Number | nil}
extra[row.FEE:coalesce(0)] = D.fee"#,
    );
    let (_project, model) = table_model(&source);
    let db = optional_data();
    let checks = interrupt::with_engine_work(|| model.saved.data_tests()).unwrap();
    let missing = checks
        .iter()
        .find(|test| test.id.contains(":missing:"))
        .unwrap();
    assert!(rows(&db, missing.sql.as_deref().unwrap()).is_empty());
}

#[test]
fn an_alias_of_the_optional_table_cannot_certify_missing_facts() {
    let source = OPTIONAL.replace("table = \"DEALS\"", "table = \"FEES\"");
    let (_project, model) = table_model(&source);
    let checks = interrupt::with_engine_work(|| model.saved.data_tests()).unwrap();
    let missing = checks
        .iter()
        .find(|test| test.id.ends_with(":missing"))
        .unwrap();
    assert_eq!(missing.outcome, "no_evidence");
    assert!(missing
        .reason
        .as_ref()
        .is_some_and(|s| s.contains("optional")));
    assert!(model
        .manifest
        .checks
        .iter()
        .any(|c| c.id == missing.fingerprint && matches!(c.evidence, Evidence::NoEvidence { .. })));
}

#[test]
fn partially_applicable_when_must_not_disappear_from_the_manifest() {
    let source = DEALS.replace(
        "d.ID = Deal.id",
        r#"
n.Child = tq.dimension(Deal)
local Child = n.Child
Child:declare("fee", tq.Number, {when = Deal.tier:gte(2)})
d.ID = Deal.id
d.FEE = Deal.fee"#,
    );
    let (_project, model) = table_model(&source);
    let claim = checked(&model.manifest, CheckKind::When, "FEE");
    assert!(matches!(&claim.evidence, Evidence::NoEvidence { reason } if !reason.is_empty()));
}

#[test]
fn recover_when_operand_from_literal_arithmetic_without_using_the_checked_slot() {
    let source = DEALS.replace("d.TIER = Deal.tier", "d.TIER_PLUS = Deal.tier + 1");
    let (_project, model) = table_model(&source);
    let db = deals();
    db.execute_batch(
        "ALTER TABLE earlier.DEALS RENAME COLUMN TIER TO TIER_PLUS;
         ALTER TABLE dwh.DEALS RENAME COLUMN TIER TO TIER_PLUS;
         UPDATE earlier.DEALS SET TIER_PLUS=TIER_PLUS+1;
         UPDATE dwh.DEALS SET TIER_PLUS=TIER_PLUS+1;
         UPDATE dwh.DEALS SET TIER_PLUS=3 WHERE ID=1;
         UPDATE dwh.DEALS SET TIER_PLUS=2 WHERE ID=2;",
    )
    .unwrap();
    let (partial, _) = plan(&model, &["DEALS"]);
    let claim = checked(&partial, CheckKind::When, "DISCOUNT");
    let details = rows(&db, evidence(claim).expect("TIER_PLUS determines the tier"));
    assert_eq!(details.len(), 2);
    assert_eq!(details[0][0], Cell::Integer(1));
    assert_eq!(details[1][0], Cell::Integer(2));
    let counts = verify(&model, &db, &partial);
    assert_eq!(counts[&claim.id], 2);
    // Both unequal flags are counterexamples. Equal flags, including
    // NULL/NULL, must still be excluded when the query shares "expected".
    let cached = checked(&model.manifest, CheckKind::Equation, "CACHED");
    assert_eq!(counts[&cached.id], 2);
    assert_eq!(
        rows(&db, evidence(cached).unwrap()),
        [
            vec![Cell::Integer(1), Cell::Integer(0), Cell::Integer(1)],
            vec![Cell::Integer(2), Cell::Integer(1), Cell::Integer(0)],
        ]
    );

    let circular = DEALS.replace(
        "d.TIER = Deal.tier",
        r#"
local row = d:row{DISCOUNT = tq.Number | nil}
d[row.DISCOUNT + 2] = Deal.tier + 1"#,
    );
    let (_project, model) = table_model(&circular);
    let claim = checked(&model.manifest, CheckKind::When, "DISCOUNT");
    assert!(matches!(&claim.evidence, Evidence::NoEvidence { reason } if !reason.is_empty()));
}
