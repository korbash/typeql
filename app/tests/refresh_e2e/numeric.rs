//! SQLite distinguishes numeric storage classes in native casts, even
//! when the values identify the same fact. Compare the stored values and
//! the cast results with a complete calculation at the same input cut.
use super::{
    fixture::{rows, Case},
    revisioned::producer::Field,
};
use rusqlite::types::Value::{Integer, Real, Text};
use typeql_protocol::refresh::Action;

const USER: &str = r#"
local shop = tq.namespace("shop")
local dwh = tq.namespace("dwh")
tq.use(shop)
tq.set_default_namespace(shop)

shop.User = tq.dimension{key=tq.Integer}
local User = shop.User
User:declare("buyer", tq.Integer)
User:declare("amount", tq.Number)
"#;

const COLUMNS: &str = r#"
u.ID = User.id.key[1]
u.G = User.buyer
u.AMOUNT = User.amount
dwh.U = u
"#;

pub(super) fn managed_source() -> String {
    r#"
local shop = tq.namespace("shop")
local dwh = tq.namespace("dwh")
tq.use(shop)
tq.set_default_namespace(shop)

local history=tq.namespace("history")
local State=tq.history{id=tq.Integer,revision=tq.Integer}
local V=State(1)
V:declare("buyer", tq.Integer)
V:declare("whole", tq.Integer | nil)
V:declare("fractional", tq.Number | nil)
history.User=tq.one_of{V, State("deleted")}
local H=history.User
local h=H:materialized_as{database="dwh",table="U_HISTORY",changes={input={database="raw",table="U"}}}
h.id=H.key.id.key[1]
h.revision=H.revision
h.VERSION=H.version
h.GENERATION=H.batch.generation
h.BATCH_ID=H.batch.batch_id
h.G = H.buyer
h.WHOLE = H.whole
h.FRACTIONAL = H.fractional
dwh.U_HISTORY=h
shop.User=H:current()
local User=shop.User
User.amount = User.whole:coalesce(User.fractional)
local u = User:materialized_as{database="dwh",table="U",refresh={mode="incremental"}}
u.ID = User.id.key[1]
u.VERSION=User.version
u.G = User.buyer
u.AMOUNT = User.amount
dwh.U=u
"#.into()
}
fn unmanaged_source() -> String {
    USER.to_owned()
        + r#"
local u = User:materialized_as{database="dwh", table="U"}
"# + COLUMNS
}

const COPY: &str = r#"
local t = User:materialized_as{
    database="dwh",table="T",refresh={mode="incremental"}}
t.ID = User.id.key[1]
t.TXT = User.amount:to_string()
t.N = User.amount
dwh.T = t
"#;

const FIELDS: &[Field] = &[("G", "INTEGER", "buyer"), ("WHOLE", "INTEGER", "whole"), ("FRACTIONAL", "REAL", "fractional")];

pub(super) fn fixture(model: &str) -> Case {
    let c = Case::new(model);
    c.family("U", FIELDS);
    c
}

/// The same input with one more integer field.
fn extended(model: &str, column: &str) -> Case {
    let c = fixture(model);
    let name = column.to_lowercase();
    c.format("U", 1, &[FIELDS, &[(column, "INTEGER", &name)]].concat());
    c
}

pub(super) fn publish(c: &Case, batch: u64, values: &str) {
    publish_columns(c, batch, "ID,G,AMOUNT", values);
}

fn publish_columns(c: &Case, batch: u64, columns: &str, values: &str) {
    let extra = columns.strip_prefix("ID,G,AMOUNT").unwrap();
    c.raw.execute_batch(&format!("WITH incoming(_batch_id,{columns}) AS (VALUES {values}) INSERT INTO U_V1(_batch_id,id,G,WHOLE,FRACTIONAL{extra}) SELECT _batch_id,id,G,CASE WHEN typeof(AMOUNT)='integer' THEN AMOUNT END, CASE WHEN typeof(AMOUNT)='real' THEN AMOUNT END{extra} FROM incoming")).unwrap();
    c.publish("U", batch, false);
}

#[test]
fn sqlite_integer_sources_do_not_require_a_numeric_migration() {
    use typeql_protocol::refresh::RefreshSemantics;
    let c = Case::new(&managed_source().replace("tq.Number", "tq.Integer"));
    c.family("U", &[("G", "INTEGER", "buyer"), ("WHOLE", "INTEGER", "whole"), ("FRACTIONAL", "INTEGER", "fractional")]);
    for batch in 1..=2 {
        c.raw
            .execute(
                "INSERT INTO U_V1(_batch_id,id,G,WHOLE) VALUES(?1,1,77,?1)",
                [batch],
            )
            .unwrap();
        c.draft("U", batch, false);
        let source = c.run("U_HISTORY", &[]);
        assert_eq!(
            source.receipt.definition.refresh_semantics,
            Some(RefreshSemantics::V2)
        );
        assert_eq!(source.receipt.counters.inserted, 1);
        let derived = c.run("U", &[]);
        assert_eq!(derived.receipt.counters.updated, batch - 1);
        assert_eq!(
            rows(&c.dwh, "SELECT AMOUNT FROM U"),
            [vec![Integer(batch as i64)]]
        );
    }
    assert_eq!(c.run("U_HISTORY", &[]).plan.action, Action::Verify);
}

#[test]
fn skipped_versions_and_pending_batches_cancel_only_observationally_equal_endpoints() {
    let c = fixture(&(managed_source() + COPY));
    publish(&c, 1, "(1,1,77,1),(1,2,77,1.0),(1,3,77,9007199254740993)");
    c.run("U", &[]);
    c.run("T", &[]);
    publish(&c, 2, "(2,1,77,2),(2,2,77,2),(2,3,77,9007199254740992)");
    c.run("U", &[]);
    publish(&c, 3, "(3,1,77,1.0),(3,2,77,1.0)");
    c.run("U", &[]);
    let run = c.run("T", &[]);
    assert_eq!(run.position("U"), 3);
    assert_eq!(run.candidates(Some("N")), 2);
    assert_eq!(run.candidates(Some("TXT")), 2);
    assert_eq!(run.receipt.counters.updated, 2);
    assert_eq!(
        rows(&c.dwh, "SELECT ID,N,TXT FROM T ORDER BY ID"),
        [
            vec![Integer(1), Real(1.0), Text("1.0".into())],
            vec![Integer(2), Real(1.0), Text("1.0".into())],
            vec![
                Integer(3),
                Integer(9007199254740992),
                Text("9007199254740992".into())
            ],
        ]
    );
    assert_eq!(c.run("T", &["--full"]).receipt.counters.updated, 0);

    // In one ingestion run compose real -> 2 -> integer and real -> 2 -> real.
    publish(&c, 4, "(4,1,77,2),(4,2,77,2)");
    publish(&c, 5, "(5,1,77,1),(5,2,77,1.0)");
    let source = c.run("U", &[]);
    assert_eq!(source.receipt.counters.updated, 1);
    assert_eq!(
        rows(
            &c.dwh,
            "SELECT key_ID,old_AMOUNT,new_AMOUNT,changed_AMOUNT
             FROM U_CHANGES WHERE version=4"
        ),
        [vec![Integer(1), Real(1.0), Integer(1), Integer(1)]]
    );
    assert_eq!(c.run("T", &[]).receipt.counters.updated, 1);

    // A direct class-only transition changes the same two target slots.
    publish(&c, 6, "(6,1,77,1.0)");
    assert_eq!(c.run("U", &[]).receipt.counters.updated, 1);
    assert_eq!(c.run("T", &[]).receipt.counters.updated, 1);
    assert_eq!(
        rows(&c.dwh, "SELECT N,TXT FROM T WHERE ID=1"),
        [vec![Real(1.0), Text("1.0".into())]]
    );
}

#[test]
fn filtered_constant_group_appears_and_disappears() {
    let model = managed_source()
        + r#"
local F = User:filter(User.buyer:eq(77))
shop.F = F
local key = F.buyer
local Groups = key:image{"buyer_id"}
Groups.total = F.amount:sum{by=key}
Groups.mean = F.amount:avg{by=key}
shop.Groups = Groups
local t = shop.Groups:materialized_as{
    database="dwh",table="T",refresh={mode="incremental"}}
t.ID = shop.Groups.buyer_id
t.TOTAL = shop.Groups.total
t.MEAN = shop.Groups.mean
dwh.T = t
"#;
    let c = fixture(&model);
    publish(&c, 1, "(1,1,20,4)");
    c.run("U", &[]);
    assert_eq!(c.run("T", &[]).receipt.counters.rows_after, 0);

    publish(&c, 2, "(2,1,77,4),(2,2,77,5)");
    c.run("U", &[]);
    let run = c.run("T", &[]);
    assert_eq!(run.plan.action, Action::Incremental);
    assert_eq!(
        rows(&c.dwh, "SELECT ID,TOTAL,MEAN FROM T"),
        [vec![Integer(77), Integer(9), Real(4.5)]]
    );
    assert_eq!(c.run("T", &["--full"]).receipt.counters.updated, 0);

    publish(&c, 3, "(3,1,20,4),(3,2,20,5)");
    c.run("U", &[]);
    let run = c.run("T", &[]);
    assert_eq!(run.plan.action, Action::Incremental);
    assert_eq!(run.receipt.counters.deleted, 1);
    assert_eq!(c.run("T", &["--full"]).receipt.counters.rows_after, 0);
}

#[test]
fn full_and_incremental_sum_publish_the_numeric_observation_to_a_dependent_filter() {
    let model = managed_source()
        + r#"
local key = User.buyer
local Buyers = key:image{"buyer_id"}
Buyers.total = User.amount:sum{by=key}
shop.Buyers = Buyers
local totals = shop.Buyers:materialized_as{
    database="dwh",table="BUYER_TOTALS",refresh={mode="incremental"}}
totals.ID = shop.Buyers.buyer_id
totals.TOTAL = shop.Buyers.total
dwh.BUYER_TOTALS = totals

local Pos = shop.Buyers:filter(shop.Buyers.total:gt(0))
local t = Pos:materialized_as{
    database="dwh",table="T",refresh={mode="incremental"}}
t.ID = Pos.buyer_id
t.TXT = Pos.total:to_string()
dwh.T = t
"#;
    let c = fixture(&model);
    publish(&c, 1, "(1,1,77,1)");
    c.run("U", &[]);
    c.run("BUYER_TOTALS", &[]);
    assert_eq!(c.run("T", &[]).position("BUYER_TOTALS"), 1);

    for (batch, values, full, total) in [
        (2, "(2,1,77,0.5),(2,2,77,0.5)", true, Real(1.0)),
        (3, "(3,1,77,1),(3,2,77,0)", false, Integer(1)),
        (4, "(4,1,77,1.0)", false, Real(1.0)),
    ] {
        publish(&c, batch, values);
        c.run("U", &[]);
        let sums = c.run("BUYER_TOTALS", if full { &["--full"] } else { &[] });
        assert_eq!(sums.position("U"), batch);
        assert_eq!(sums.receipt.counters.updated, 1);
        let journal = format!(
            "SELECT new_TOTAL,changed_TOTAL FROM BUYER_TOTALS_CHANGES WHERE version={batch}"
        );
        assert_eq!(rows(&c.dwh, &journal), [vec![total, Integer(1)]]);
        let run = c.run("T", &[]);
        assert_eq!(run.plan.action, Action::Incremental);
        assert_eq!(run.receipt.positions.len(), 1);
        assert_eq!(run.position("BUYER_TOTALS"), batch);
        assert_eq!(run.receipt.counters.updated, 1);
        assert_eq!(
            rows(&c.dwh, "SELECT ID,TXT FROM T"),
            rows(
                &c.dwh,
                "SELECT G,CAST(SUM(AMOUNT) AS TEXT) FROM U GROUP BY G"
            )
        );
        assert_eq!(c.run("T", &["--full"]).receipt.counters.updated, 0);
    }
}

#[test]
fn numeric_key_observation_changes_without_replacing_the_fact() {
    let model = managed_source()
        + r#"
local K = User.amount:image{"value"}
shop.Keys=K
local keys=K:materialized_as{database="dwh",table="KEYS",refresh={mode="incremental"}}
keys.ID = K.value
dwh.KEYS=keys
local t=K:materialized_as{database="dwh",table="T",refresh={mode="incremental"}}
t.ID=K.value
t.TXT=K.value:to_string()
dwh.T=t
"#;
    let c = fixture(&model);
    publish(&c, 1, "(1,1,77,1)");
    c.run("U", &[]);
    c.run("KEYS", &[]);
    c.run("T", &[]);
    publish(&c, 2, "(2,1,77,1.0)");
    c.run("U", &[]);
    for table in ["KEYS", "T"] {
        let cts = c.run(table, &[]).receipt.counters;
        assert_eq!((cts.inserted, cts.deleted, cts.updated), (0, 0, 1));
        assert_eq!(
            rows(
                &c.dwh,
                &format!(
                    "SELECT key_ID,old_ID,new_ID,changed_ID FROM {table}_CHANGES WHERE version=2"
                )
            ),
            [vec![Integer(1), Integer(1), Real(1.0), Integer(1)]]
        );
    }
    assert_eq!(
        rows(&c.dwh, "SELECT ID,TXT FROM T"),
        [vec![Real(1.0), Text("1.0".into())]]
    );
    assert_eq!(c.run("T", &["--full"]).receipt.counters.updated, 0);
}

#[test]
fn reordered_equal_image_keys_keep_one_fact_and_refresh_its_observable_value() {
    let model = managed_source()
        + r#"
local key = User.amount
local Groups = key:image{"value"}
Groups.total = User.buyer:sum{by=key}
shop.Groups = Groups
local t = shop.Groups:materialized_as{
    database="dwh",table="T",refresh={mode="incremental"}}
t.ID = shop.Groups.value
t.TXT = shop.Groups.value:to_string()
t.TOTAL = shop.Groups.total
dwh.T = t
"#;
    let c = fixture(&model);
    publish(&c, 1, "(1,1,77,1),(1,2,77,1.0),(1,3,20,3)");
    c.run("U", &[]);
    c.run("T", &[]);
    let unchanged = rows(&c.dwh, "SELECT updated_at FROM T WHERE ID=3");
    assert_eq!(
        rows(&c.dwh, "SELECT ID,TXT FROM T WHERE ID=1"),
        [vec![Integer(1), Text("1".into())]]
    );

    // Updating only the measure moves the first observation past its
    // equal peer. Neither observation changed its own grouping key.
    publish(&c, 2, "(2,1,78,1)");
    c.run("U", &[]);
    let run = c.run("T", &[]);
    assert_eq!(run.plan.action, Action::Incremental);
    assert_eq!(run.candidates(None), 2);
    let counters = &run.receipt.counters;
    assert_eq!(
        (
            counters.inserted,
            counters.deleted,
            counters.updated,
            counters.written
        ),
        (0, 0, 1, 1)
    );
    assert_eq!(
        rows(&c.dwh, "SELECT updated_at FROM T WHERE ID=3"),
        unchanged
    );
    assert_eq!(
        rows(&c.dwh, "SELECT ID,TXT,TOTAL FROM T ORDER BY ID"),
        rows(
            &c.dwh,
            "SELECT AMOUNT, CAST(AMOUNT AS TEXT), SUM(G) FROM U GROUP BY AMOUNT ORDER BY AMOUNT"
        )
    );
    assert_eq!(
        rows(
            &c.dwh,
            "SELECT old_ID,new_ID,changed_ID,changed_TXT FROM T_CHANGES WHERE version=2"
        ),
        [vec![Integer(1), Real(1.0), Integer(1), Integer(1)]]
    );
    assert_eq!(c.run("T", &["--full"]).receipt.counters.updated, 0);
}

#[test]
fn reordered_equal_extrema_only_expand_their_consumers() {
    let model = managed_source()
        .replace(
            "history.User=",
            "V:declare(\"note\", tq.Integer)\nhistory.User=",
        )
        .replace("dwh.U_HISTORY=", "h.NOTE=H.note\ndwh.U_HISTORY=")
        .replace("u.ID =", "u.NOTE = User.note\nu.ID =")
        + r#"
local key = User.buyer
local Groups = key:image{"buyer_id"}
Groups.low = User.amount:min{by=key}
Groups.high = User.amount:max{by=key}
Groups.n = User:count{by=key}
shop.Groups = Groups

local t = shop.Groups:materialized_as{
    database="dwh",table="T",refresh={mode="incremental"}}
t.ID = shop.Groups.buyer_id
t.LOW = shop.Groups.low
t.TXT = shop.Groups.high:to_string()
t.N = shop.Groups.n
dwh.T = t
"#;
    let c = extended(&model, "NOTE");
    publish_columns(
        &c,
        1,
        "ID,G,AMOUNT,NOTE",
        "(1,1,77,1,1),(1,2,77,1.0,1),(1,3,20,3,1)",
    );
    c.run("U", &[]);
    c.run("T", &[]);
    assert_eq!(
        rows(&c.dwh, "SELECT LOW,TXT FROM T WHERE ID=77"),
        [vec![Integer(1), Text("1".into())]]
    );

    // NOTE is absent from every formula. The two observations remain
    // equal as numbers, but SQLite now reads the real observation first.
    publish_columns(&c, 2, "ID,G,AMOUNT,NOTE", "(2,1,77,1,2)");
    c.run("U", &[]);
    let run = c.run("T", &[]);
    assert_eq!(run.plan.action, Action::Incremental);
    assert_eq!(run.candidates(None), 0);
    assert_eq!(run.candidates(Some("N")), 0);
    assert_eq!(run.candidates(Some("LOW")), 2);
    assert_eq!(run.candidates(Some("TXT")), 2);
    assert_eq!(run.receipt.counters.written, 1);
    assert_eq!(
        rows(&c.dwh, "SELECT ID,LOW,TXT,N FROM T ORDER BY ID"),
        rows(
            &c.dwh,
            "SELECT G,MIN(AMOUNT),CAST(MAX(AMOUNT) AS TEXT),COUNT(*) FROM U GROUP BY G ORDER BY G"
        )
    );
    assert_eq!(
        rows(&c.dwh, "SELECT key_ID,old_LOW,new_LOW,changed_LOW,changed_TXT,changed_N FROM T_CHANGES WHERE version=2"),
        [vec![Integer(77),Integer(1), Real(1.0), Integer(1), Integer(1), Integer(0)]]
    );
    assert_eq!(c.run("T", &["--full"]).receipt.counters.updated, 0);
}

#[test]
fn sum_and_avg_use_fact_order_only_within_their_candidate_groups() {
    let model = managed_source()
        .replace(
            "history.User=",
            "V:declare(\"note\", tq.Integer)\nhistory.User=",
        )
        .replace("dwh.U_HISTORY=", "h.NOTE=H.note\ndwh.U_HISTORY=")
        .replace("u.ID =", "u.NOTE = User.note\nu.ID =")
        + r#"
local key = User.buyer
local Groups = key:image{"buyer_id"}
Groups.total = User.amount:sum{by=key}
Groups.mean = User.amount:avg{by=key}
Groups.n = User:count{by=key}
shop.Groups = Groups
local t = shop.Groups:materialized_as{
    database="dwh",table="T",refresh={mode="incremental"}}
t.ID = shop.Groups.buyer_id
t.TOTAL = shop.Groups.total
t.MEAN = shop.Groups.mean
t.N = shop.Groups.n
dwh.T = t
"#;
    let c = extended(&model, "NOTE");
    publish_columns(
        &c,
        1,
        "ID,G,AMOUNT,NOTE",
        "(1,1,77,1e34,1),(1,2,77,1e17,1),
         (1,3,77,1.0,1),(1,4,77,-1e17,1),
         (1,5,77,-1e34,1),(1,6,20,8.0,1)",
    );
    let verify = || {
        assert_eq!(
            rows(&c.dwh, "SELECT ID,TOTAL,MEAN,N FROM T ORDER BY ID"),
            rows(
                &c.dwh,
                "SELECT G,SUM(AMOUNT ORDER BY ID),AVG(AMOUNT ORDER BY ID),COUNT(*)
                           FROM U GROUP BY G ORDER BY G"
            )
        );
    };
    c.run("U", &[]);
    c.run("T", &[]);
    verify();

    // The adapter rewrites the row at the end. Native accumulation in
    // this new scan order would lose a different low-order contribution.
    publish_columns(&c, 2, "ID,G,AMOUNT,NOTE", "(2,3,77,1.0,2)");
    c.run("U", &[]);
    assert_eq!(
        rows(
            &c.dwh,
            "SELECT ID FROM U WHERE G=77 ORDER BY rowid DESC LIMIT 1"
        ),
        [vec![Integer(3)]]
    );
    let run = c.run("T", &[]);
    assert_eq!(run.plan.action, Action::Incremental);
    for slot in [None, Some("N"), Some("TOTAL"), Some("MEAN")] {
        assert_eq!(run.candidates(slot), 0);
    }
    assert_eq!(run.receipt.counters.written, 0);
    verify();
    assert_eq!(c.run("T", &["--full"]).receipt.counters.updated, 0);

    // Two skipped publications cancel on group 77. Only the other
    // group's contribution changes between the consumer's two cuts.
    publish_columns(&c, 3, "ID,G,AMOUNT,NOTE", "(3,1,77,2.0,1)");
    c.run("U", &[]);
    publish_columns(&c, 4, "ID,G,AMOUNT,NOTE", "(4,1,77,1e34,1),(4,6,20,12.0,1)");
    c.run("U", &[]);
    let run = c.run("T", &[]);
    assert_eq!(run.plan.action, Action::Incremental);
    assert_eq!(run.candidates(None), 0);
    assert_eq!(run.candidates(Some("N")), 0);
    assert_eq!(run.candidates(Some("TOTAL")), 1);
    assert_eq!(run.candidates(Some("MEAN")), 1);
    assert_eq!(run.receipt.counters.written, 1);
    verify();
    assert_eq!(c.run("T", &["--full"]).receipt.counters.updated, 0);
}

#[test]
fn sum_does_not_require_a_computed_key_that_sqlite_cannot_read() {
    let model = unmanaged_source()
        .replace("dimension{key=tq.Integer}", "dimension{key=tq.String}")
        .replace(r#"table="U""#, r#"table="U",key={"ID"}"#)
        .replace(
            "u.ID = User.id.key[1]",
            "local r = u:row{ID=tq.String}\nu[r.ID:lower()] = User.id.key[1]",
        )
        + r#"
local key = User.buyer
local Groups = key:image{"buyer_id"}
Groups.total = User.amount:sum{by=key}
shop.Groups = Groups
local t = shop.Groups:materialized_as{
    database="dwh",table="T",refresh={mode="incremental"}}
t.ID = shop.Groups.buyer_id
t.TXT = shop.Groups.total:to_string()
dwh.T = t
"#;
    let c = Case::new(&model);
    c.dwh
        .execute_batch(
            "CREATE TABLE U(ID TEXT, G INTEGER, AMOUNT);
             INSERT INTO U VALUES('A',77,1.0),('B',77,2.0);",
        )
        .unwrap();
    c.run("T", &[]);
    assert_eq!(
        rows(&c.dwh, "SELECT ID,TXT FROM T"),
        [vec![Integer(77), Text("3.0".into())]]
    );
    assert_eq!(c.run("T", &[]).plan.action, Action::Verify);
    assert_eq!(c.run("T", &["--full"]).receipt.counters.updated, 0);
}

#[test]
fn changing_only_a_filtered_facts_alternative_key_keeps_sums_in_sync() {
    let model = managed_source()
        .replace(
            "history.User=",
            "V:declare(\"alt\", tq.Integer)\nhistory.User=",
        )
        .replace("dwh.U_HISTORY=", "h.ALT=H.alt\ndwh.U_HISTORY=")
        .replace(r#"table="U","#, r#"table="U",key={"ID"},"#)
        .replace("u.ID =", "u.ALT = User.alt\nu.ID =")
        + r#"
shop.Alternative=tq.dimension{key=tq.Integer}
local User=shop.Alternative
User:declare("alt",tq.Integer,{inverse=true})
User:declare("buyer",tq.Integer)
User:declare("amount",tq.Number|nil)
local alias=User:materialized_as{database="dwh",table="U",key={"ID"}}
alias.ID = User.id.key[1]
alias.ALT = User.alt
alias.G=User.buyer
alias.AMOUNT=User.amount
dwh.ALIAS=alias
local F = User:filter(User.buyer:gt(0))
shop.F = F
local f = F:materialized_as{
    database="dwh",table="F",key={"ALT"},refresh={mode="incremental"}}
f.ALT = F.alt
f.G = F.buyer
f.AMOUNT = F.amount
dwh.F = f
local key = F.buyer
local Groups = key:image{"buyer_id"}
Groups.total = F.amount:sum{by=key}
Groups.mean = F.amount:avg{by=key}
Groups.n = User:count{by=User.buyer}
shop.Groups = Groups
local t = shop.Groups:materialized_as{
    database="dwh",table="T",refresh={mode="incremental"}}
t.ID = shop.Groups.buyer_id
t.TOTAL = shop.Groups.total
t.MEAN = shop.Groups.mean
t.N = shop.Groups.n
dwh.T = t
"#;
    // Both metrics are injective. Exercise both rankings of the two
    // declarations for U, while F supplies only the ALT column.
    let swapped = model
        .replace("alias.ALT = User.alt", "alias.ALT = User.id.key[1]")
        .replace("alias.ID = User.id.key[1]", "alias.ID = User.alt")
        .replace("f.ALT = F.alt", "f.ALT = F.id.key[1]");
    for model in [model, swapped] {
        let c = extended(&model, "ALT");
        publish_columns(
            &c,
            1,
            "ID,G,AMOUNT,ALT",
            "(1,1,77,1e34,1),(1,2,77,1e17,2),
             (1,3,77,1.0,3),(1,4,77,-1e17,4),
             (1,5,77,-1e34,5),(1,6,20,8.0,6)",
        );
        for table in ["U", "F", "T"] {
            c.run(table, &[]);
        }
        publish_columns(&c, 2, "ID,G,AMOUNT,ALT", "(2,3,77,1.0,8)");
        c.run("U", &[]);
        c.run("F", &[]);
        let run = c.run("T", &[]);
        assert_eq!(run.plan.action, Action::Incremental);
        assert!(run.candidates(Some("TOTAL")) > 0);
        assert!(run.candidates(Some("MEAN")) > 0);
        assert_eq!(c.run("T", &["--full"]).receipt.counters.updated, 0);
    }
}

#[test]
fn verify_checks_unmanaged_numeric_representatives_before_recording_success() {
    let model = unmanaged_source()
        + r#"
local key = User.buyer
local Groups = key:image{"buyer_id"}
Groups.low = User.amount:min{by=key}
shop.Groups = Groups
local t = shop.Groups:materialized_as{
    database="dwh",table="T",refresh={mode="incremental"}}
t.ID = shop.Groups.buyer_id
t.TXT = shop.Groups.low:to_string()
dwh.T = t
"#;
    let c = Case::new(&model);
    c.dwh
        .execute_batch(
            "CREATE TABLE U(ID INTEGER, G INTEGER, AMOUNT);
         INSERT INTO U VALUES(1,77,1),(2,77,1.0);",
        )
        .unwrap();
    let first = c.run("T", &[]);
    let state = || rows(&c.dwh, "SELECT ID,TXT,updated_at FROM T");
    let stored = state();
    assert_eq!(stored[0][1], Text("1".into()));

    let verified = c.run("T", &[]);
    assert_eq!(verified.plan.action, Action::Verify);
    assert_eq!(verified.plan.jobs.len(), 1);
    assert_eq!(
        verified.plan.jobs[0].role,
        typeql_protocol::refresh::JobRole::Check
    );
    assert_eq!(verified.receipt.publication, first.receipt.publication);
    assert_eq!(verified.receipt.counters.written, 0);
    assert_eq!(state(), stored);

    // Reordering preserves the ordinary table's content fingerprint.
    // Equal positions can no longer certify the old text projection.
    c.dwh
        .execute_batch("DELETE FROM U; INSERT INTO U VALUES(2,77,1.0),(1,77,1);")
        .unwrap();
    let error = c.reject("T", None);
    assert!(error.contains("use --full"), "{error}");
    assert!(!error.contains("old_TXT"), "{error}");
    assert_eq!(state(), stored);
    assert_eq!(
        rows(&c.dwh, "SELECT plan_id,(SELECT COUNT(*) FROM _tq_publications) FROM _tq_heads WHERE target='dwh.T'"),
        [vec![Text(verified.receipt.plan_id),Integer(1)]]
    );

    let refreshed = c.run("T", &["--full"]);
    assert_eq!(refreshed.receipt.positions, first.receipt.positions);
    assert_eq!(refreshed.receipt.counters.updated, 1);
    assert_eq!(state()[0][1], Text("1.0".into()));
    assert_eq!(
        c.run("T", &[]).receipt.publication,
        refreshed.receipt.publication
    );

    // The verification path remains read-only at the protocol boundary.
    let mut invalid = verified.plan;
    invalid.jobs[0].role = typeql_protocol::refresh::JobRole::Patch { batch: None };
    invalid.seal();
    assert!(invalid.validate().is_err());
}

#[test]
fn independent_observations_of_one_unmanaged_minimum_need_one_input_cut() {
    let model = unmanaged_source()
        + r#"
local key = User.buyer
local Groups = key:image{"buyer_id"}
local txt = User.amount:min{by=key}:to_string()
Groups.low = txt:eq("1")
Groups.high = txt:eq("1.0")
shop.Groups = Groups
local m = shop.Groups:materialized_as{
    database="dwh",table="M",refresh={mode="incremental"}}
m.ID = shop.Groups.buyer_id
m.LOW = shop.Groups.low
dwh.M = m
local t = shop.Groups:materialized_as{
    database="dwh",table="T",refresh={mode="incremental"}}
t.ID = shop.Groups.buyer_id
t.LOW_TXT = shop.Groups.low
t.HIGH_TXT = shop.Groups.high
dwh.T = t
"#;
    let c = Case::new(&model);
    c.dwh
        .execute_batch(
            "CREATE TABLE U(ID INTEGER, G INTEGER, AMOUNT);
         INSERT INTO U VALUES(1,77,1),(2,77,1.0);",
        )
        .unwrap();
    let m = c.run("M", &[]);
    assert!(!m.receipt.order_independent);
    assert_eq!(rows(&c.dwh, "SELECT LOW FROM M"), [vec![Integer(1)]]);

    // One expression cannot be equal to two different strings. A mixed
    // implementation using LOW from M and HIGH directly from U yields (1,1).
    c.dwh
        .execute_batch("DELETE FROM U; INSERT INTO U VALUES(2,77,1.0),(1,77,1);")
        .unwrap();
    assert!(c.reject("M", None).contains("use --full"));
    for (flags, action) in [
        (&[][..], Action::Initial),
        (&["--full"][..], Action::Full),
        (&[][..], Action::Verify),
    ] {
        let run = c.run("T", flags);
        assert_eq!(run.plan.action, action);
        assert_eq!(
            run.plan.read_strategy,
            typeql_protocol::refresh::ReadStrategy::BaseOnly
        );
        assert_eq!(run.receipt.positions, m.receipt.positions);
        assert_eq!(
            rows(&c.dwh, "SELECT ID, LOW_TXT, HIGH_TXT FROM T"),
            [vec![Integer(77), Integer(0), Integer(1)]]
        );
    }
}

#[test]
fn order_evidence_belongs_to_the_writing_run() {
    let model = unmanaged_source() + COPY;
    let c = Case::new(&model);
    c.dwh
        .execute_batch(
            "CREATE TABLE U(ID INTEGER, G INTEGER, AMOUNT);
         INSERT INTO U VALUES(1,77,1),(2,77,1.0);",
        )
        .unwrap();
    let first = c.run("T", &[]);
    assert!(first.receipt.order_independent);
    let mut invalid = first.receipt;
    invalid.order_independent = false;
    assert!(first.plan.accept(&invalid).is_err());
    let verified = c.run("T", &[]);
    assert_eq!(verified.plan.action, Action::Verify);
    assert!(verified.receipt.order_independent);

    // Neither Verify nor a partial migration can promote an unproven
    // predecessor, even if the current projection is independent of order.
    let reject_promotion = |mut plan: typeql_protocol::refresh::RefreshPlan| {
        let discovery = plan.request.discovery.as_mut().unwrap();
        discovery.previous.as_mut().unwrap().order_independent = false;
        plan.seal();
        assert!(plan.validate().is_err());
    };
    reject_promotion(verified.plan);
    c.revise(&model.replace("t.N = User.amount", "t.N = User.amount\nt.B = User.buyer"));
    let migrated = c.run("T", &[]).plan;
    assert_eq!(migrated.action, Action::Incremental);
    assert!(migrated.order_independent);
    reject_promotion(migrated);
}

#[test]
fn a_case_alias_cannot_circumvent_an_uninitialized_sqlite_writer() {
    let model = managed_source()
        + r#"

local alias = User:materialized_as{database="dwh", table="u"}
alias.ID = User.id.key[1]
alias.LABEL = User.amount
dwh.A = alias
local t = User:materialized_as{
    database="dwh",table="T",refresh={mode="incremental"}}
t.ID = User.id.key[1]
t.LABEL = User.amount
dwh.T = t
"#;
    let c = Case::new(&model);
    c.dwh
        .execute_batch(
            "CREATE TABLE u(ID INTEGER, G INTEGER, AMOUNT, LABEL REAL);
         INSERT INTO u VALUES(1,77,1,'unexpected');",
        )
        .unwrap();
    let plan = c.preview("T");
    assert_eq!(plan.action, Action::Unavailable);
    assert!(plan.jobs.is_empty());
    assert!(
        plan.diagnostics
            .iter()
            .any(|d| d.contains("aliases a SQLite writer")),
        "{plan:?}"
    );
}
