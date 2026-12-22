//! Rebuild from the raw cut on both sides of a definition change. The
//! consumer has its own keys and observes the published upstream journal.
use super::{
    example,
    fixture::{rows, Case, Deal},
    BEFORE,
};
use rusqlite::{
    functions::{Aggregate, Context, FunctionFlags},
    types::Value::{self, Integer, Real},
};
use std::sync::{Arc, Mutex};
use typeql_protocol::refresh::{Action, JobRole};

const LEDGER: &str = r#"
local ref = shop.PayingBuyers.buyer_id + 100
local invoices = ref:image{"number"}
invoices.balance = shop.PayingBuyers.total:sum{by=ref}
shop.Invoices = invoices
local ledger = shop.Invoices:materialized_as{
    database="dwh", table="LEDGER", refresh={mode="incremental"}}
ledger.NUMBER = shop.Invoices.number
ledger.BALANCE = shop.Invoices.balance
dwh.LEDGER = ledger
"#;

pub(super) fn source() -> String {
    example::model()
        .replace(
            "local Paid = ",
            "local plain, doubled = tq.namespace('plain'), tq.namespace('doubled')
Deal:with_namespace(plain).credited = Deal.amount
Deal:with_namespace(doubled).credited = Deal.amount * 2
tq.use(plain)
shop.Included = ",
        )
        .replace("local key = ", "local Paid = shop.Included\nlocal key = ")
        .replace("Paid.amount:sum", "Paid.credited:sum")
        + LEDGER
}

fn verify_change(c: &Case, before: &str, after: &str, membership: bool) {
    let totals = c.run("BUYER_TOTALS", &[]);
    assert_eq!(totals.plan.action, Action::Incremental);
    assert_eq!(totals.plan.migration.membership, membership);
    assert!(totals
        .plan
        .migration
        .backfill
        .iter()
        .any(|name| name == "TOTAL"));
    assert_eq!(totals.position("DEALS"), 1);
    let ledger = c.run("LEDGER", &[]);
    assert_eq!(ledger.plan.action, Action::Incremental);
    assert_eq!(
        ledger.position("BUYER_TOTALS"),
        totals.receipt.publication.version
    );
    c.compare("BUYER_TOTALS", "BUYER_ID,TOTAL,DEALS", 1, after);
    c.compare(
        "LEDGER",
        "NUMBER,BALANCE",
        1,
        &format!("SELECT id+100, amount FROM ({after})"),
    );

    // Join by the actual scalar image, not the ordinal in either cut.
    // The full join sees old-only, new-only and common keys. A surviving
    // key with an equal value must have no downstream change record.
    let delta = format!(
        "WITH a AS ({before}), b AS ({after})
         SELECT COALESCE(a.id,b.id),a.id IS NOT NULL,b.id IS NOT NULL,
                a.amount,b.amount
         FROM a FULL OUTER JOIN b USING (id)
         WHERE a.id IS NULL OR b.id IS NULL OR a.amount IS NOT b.amount"
    );
    let expected = rows(&c.raw, &format!("{delta} ORDER BY 1"));
    assert!(!expected.is_empty());
    for (table, key, slot, offset, run) in [
        ("BUYER_TOTALS", "BUYER_ID", "TOTAL", 0, &totals),
        ("LEDGER", "NUMBER", "BALANCE", 100, &ledger),
    ] {
        let version = run.receipt.publication.version;
        let actual = rows(
            &c.dwh,
            &format!(
                "SELECT COALESCE(old_{key},new_{key})-{offset},was_present,is_present,
                    old_{slot},new_{slot}
             FROM {table}_CHANGES WHERE version={version} ORDER BY 1"
            ),
        );
        assert_eq!(actual, expected, "{table}");
        let counters = &run.receipt.counters;
        // Deletes have no physical replacement row.
        assert_eq!(counters.written + counters.deleted, expected.len() as u64);
        let retry = c.preview(table);
        assert!(retry.migration.backfill.is_empty());
        assert!(!retry.migration.membership);
    }
}

#[test]
fn filter_definition_and_grouping_changes_propagate_without_an_input_event() {
    let original = source();
    let c = Case::new(&original);
    c.users(7..=12);
    let mut deals = BEFORE.to_vec();
    // Buyer 12 contributes equal values on both sides of the filter
    // change. Buyer 7 survives with a different value. Buyer 10 enters.
    deals.extend([
        Deal(24, 12, Some(90), "paid"),
        Deal(25, 12, Some(90), "pending"),
    ]);
    c.ingest(1, false, &deals);
    let initial = c.run("BUYER_TOTALS", &[]);
    c.check_totals();
    let downstream = c.run("LEDGER", &[]);
    assert_eq!(
        downstream.position("BUYER_TOTALS"),
        initial.receipt.publication.version
    );
    let paid = "SELECT BUYER_ID id,SUM(AMOUNT) amount,COUNT(*) n
                FROM live_deals WHERE STATUS='paid' GROUP BY BUYER_ID";
    c.compare(
        "LEDGER",
        "NUMBER,BALANCE",
        1,
        &format!("SELECT id+100, amount FROM ({paid})"),
    );
    let other = "SELECT BUYER_ID id,SUM(AMOUNT) amount,COUNT(*) n
                 FROM live_deals WHERE STATUS<>'paid' GROUP BY BUYER_ID";
    let filtered = original.replace("status:eq", "status:ne");
    c.revise(&filtered);
    verify_change(&c, paid, other, true);

    let moved = filtered.replace(
        "local key = Paid.buyer.id.key[1]",
        "local key = Paid.buyer.id.key[1] + 3",
    );
    c.revise(&moved);
    let shifted = "SELECT BUYER_ID+3 id,SUM(AMOUNT) amount,COUNT(*) n
                   FROM live_deals WHERE STATUS<>'paid' GROUP BY BUYER_ID";
    verify_change(&c, other, shifted, true);

    // The use site Paid.credited:sum{by=key} and both definitions keep their
    // text. Only the import that selects between the two namespaces
    // declaring `credited` changes. The plan must see the stored totals as
    // stale, and the refreshed totals must follow the new selection.
    let switched = moved.replace("tq.use(plain)", "tq.use(doubled)");
    assert_ne!(switched, moved);
    c.revise(&switched);
    let pending = c.invoke("BUYER_TOTALS", &["--plan"], None);
    let pending: serde_json::Value = serde_json::from_slice(&pending.stdout).unwrap();
    let stale = pending["plan"]["migration"]["backfill"].as_array().unwrap();
    assert!(stale.iter().any(|name| name == "TOTAL"), "{stale:?}");
    c.run("BUYER_TOTALS", &["--full"]);
    c.run("LEDGER", &["--full"]);
    let doubled = "SELECT BUYER_ID+3 id,SUM(AMOUNT*2) amount,COUNT(*) n
                   FROM live_deals WHERE STATUS<>'paid' GROUP BY BUYER_ID";
    c.compare("BUYER_TOTALS", "BUYER_ID,TOTAL,DEALS", 1, doubled);
    c.compare(
        "LEDGER",
        "NUMBER,BALANCE",
        1,
        &format!("SELECT id+100, amount FROM ({doubled})"),
    );
}

// Execute the bound patch again on its exact inputs with observed SQLite
// aggregate steps. An unused COUNT in an empty scope is harmless. A COUNT
// over even one observation or a SUM of an unrelated group is not.
#[derive(Clone, Default)]
struct Observations(Arc<Mutex<Vec<Option<f64>>>>);

impl Aggregate<Option<f64>, Option<f64>> for Observations {
    fn init(&self, _: &mut Context<'_>) -> rusqlite::Result<Option<f64>> {
        Ok(None)
    }

    fn step(&self, ctx: &mut Context<'_>, sum: &mut Option<f64>) -> rusqlite::Result<()> {
        let value = if ctx.is_empty() {
            Some(1.0)
        } else {
            ctx.get::<Option<f64>>(0)?
        };
        self.0.lock().unwrap().push(value);
        if let Some(value) = value {
            *sum = Some(sum.unwrap_or_default() + value);
        }
        Ok(())
    }

    fn finalize(
        &self,
        _: &mut Context<'_>,
        result: Option<Option<f64>>,
    ) -> rusqlite::Result<Option<f64>> {
        Ok(result.flatten())
    }
}

#[test]
fn amount_only_patch_observes_every_deal_of_one_buyer_and_never_counts() {
    let c = super::initial();
    c.ingest(2, false, &[Deal(22, 11, Some(25), "paid")]);
    let run = c.run("BUYER_TOTALS", &[]);
    assert_eq!(run.plan.action, Action::Incremental);
    assert_eq!(run.candidates(None), 0);
    assert_eq!(run.candidates(Some("DEALS")), 0);
    assert_eq!(run.candidates(Some("TOTAL")), 1);
    assert_eq!(run.receipt.counters.written, 1);
    c.check_totals();
    let db = super::candidates::stage(&c, &run);
    let observed = Observations::default();
    let counted = Observations::default();
    let flags = FunctionFlags::SQLITE_UTF8;
    db.create_aggregate_function(c"sum", 1, flags, observed.clone())
        .unwrap();
    for arity in [0, 1] {
        db.create_aggregate_function(c"count", arity, flags, counted.clone())
            .unwrap();
    }
    let patch = run
        .plan
        .jobs
        .iter()
        .find(|job| matches!(job.role, JobRole::Patch { batch: None }))
        .unwrap();
    // Execute the entire statement without an outer projection which
    // could allow SQLite to prune a measure before we observe it.
    let columns = [
        "new_BUYER_ID",
        "old_TOTAL",
        "new_TOTAL",
        "old_DEALS",
        "new_DEALS",
        "changed_TOTAL",
        "changed_DEALS",
    ];
    let applied = db
        .prepare(&patch.sql)
        .unwrap()
        .query_map([], |row| {
            columns
                .iter()
                .map(|name| row.get::<_, Value>(*name))
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(
        applied,
        [vec![
            Integer(11),
            Real(60.),
            Real(65.),
            Integer(2),
            Integer(2),
            Integer(1),
            Integer(0)
        ]]
    );
    let mut values = observed.0.lock().unwrap().clone();
    values.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(
        values,
        [Some(25.), Some(40.)],
        "changed and unchanged contributions"
    );
    assert!(counted.0.lock().unwrap().is_empty());
}

const CUBE: &str = r#"
local detail = tq.tuple{level="status",axis=Deal.status}
local by_status = detail:image()
by_status.n = Deal:count{by=detail}
local grand = tq.tuple{level="",axis=tq.unit}
local all_statuses = grand:image()
all_statuses.n = Deal:count():at(tq.unit)
local levels = tq.one_of{by_status, all_statuses}
for _, name in ipairs{"level","axis","n"} do
    levels[name] = levels:case{
        {levels:is(by_status), by_status[name]},
        {levels:is(all_statuses), all_statuses[name]},
    }
end
shop.Levels = levels
local counts = shop.Levels:materialized_as{
    database="dwh", table="LEVELS", refresh={mode="incremental"}}
counts.LEVEL = shop.Levels.level
counts.AXIS = shop.Levels.axis
counts.N = shop.Levels.n
dwh.LEVELS = counts
"#;

#[test]
fn sqlite_rejects_an_untagged_cube_axis_before_publishing_a_display_key() {
    // The string "all" and Unit are distinct facts, with the same display.
    // The current SQLite writer has no carrier for this tagged union.
    let model = example::model().replace("refunded = {},", "refunded = {}, all = {},") + CUBE;
    let c = Case::new(&model);
    c.users(7..=7);
    c.ingest(
        1,
        false,
        &[Deal(1, 7, Some(5), "all"), Deal(2, 7, Some(7), "paid")],
    );
    let plan = c.preview("LEVELS");
    assert!(plan.diagnostics.iter().any(|d| d.contains("AXIS")), "{:?}", plan.diagnostics);
    assert_eq!(plan.action, Action::Unavailable);
    assert!(plan.jobs.is_empty());
    c.reject("LEVELS", None);
    assert!(rows(
        &c.dwh,
        "SELECT name FROM sqlite_schema WHERE name IN ('LEVELS','LEVELS_CHANGES')"
    )
    .is_empty());
}

#[test]
fn only_selected_inline_catalog_revisions_reopen_the_published_result() {
    let source = r#"
local shop=tq.namespace("shop")
local dwh=tq.namespace("dwh")
tq.use(shop)
tq.set_default_namespace(shop)

local function catalog(name,rows)
    shop[name]=tq.dimension{key=tq.String}
    local D=shop[name]
    D:declare("code",tq.String,{inverse=true})
    D:declare("label",tq.String)
    local contents=tq.catalog{schema=D,rows=rows}
    contents.code=D.code
    contents.label=D.label
    dwh[name]=contents
    return D
end

local Europe=catalog("Europe",{{code="DE", label="Germany"},{code="FR", label="France"}})
catalog("Asia",{{code="JP", label="Japan"}})
local copy=Europe:materialized_as{
    database="dwh", table="COUNTRIES", refresh={mode="incremental"}}
copy.CODE=Europe.code
copy.LABEL=Europe.label
dwh.COUNTRIES=copy
"#;
    let c = Case::new(source);
    let initial = c.run("COUNTRIES", &[]);
    assert_eq!(initial.plan.action, Action::Initial);
    assert!(initial.receipt.positions.is_empty());
    assert_eq!(initial.receipt.definition.catalogs.len(), 1);
    c.compare(
        "COUNTRIES",
        "CODE,LABEL",
        1,
        "SELECT 'DE','Germany' UNION ALL SELECT 'FR','France'",
    );

    let unrelated = source.replace("Japan", "Nippon");
    c.revise(&unrelated);
    let verified = c.run("COUNTRIES", &[]);
    assert_eq!(verified.plan.action, Action::Verify);
    assert_eq!(
        verified.receipt.definition.catalogs,
        initial.receipt.definition.catalogs
    );

    // All column formulas and all adapter positions stayed identical.
    // Membership changed, as did a value of a surviving key.
    let revised = unrelated
        .replace("Germany", "Deutschland")
        .replace("FR", "ES")
        .replace("France", "Spain");
    c.revise(&revised);
    let refresh = c.run("COUNTRIES", &[]);
    assert_eq!(refresh.plan.action, Action::Incremental);
    assert_ne!(
        refresh.receipt.definition.catalogs,
        initial.receipt.definition.catalogs
    );
    assert_eq!(
        refresh.receipt.definition.slots,
        initial.receipt.definition.slots
    );
    assert_eq!(refresh.receipt.positions, initial.receipt.positions);
    assert!(refresh.plan.migration.membership);
    assert_eq!(refresh.plan.migration.backfill, ["LABEL"]);
    let counts = refresh.receipt.counters;
    assert_eq!((counts.inserted, counts.deleted, counts.updated), (1, 1, 1));
    c.compare(
        "COUNTRIES",
        "CODE,LABEL",
        1,
        "SELECT 'DE','Deutschland' UNION ALL SELECT 'ES','Spain'",
    );
    assert_eq!(c.preview("COUNTRIES").action, Action::Verify);
}

#[test]
fn ordinary_dimension_without_history_widens_only_its_slot() {
    let model = example::model()
        + r#"
shop.Reader=tq.dimension{key=tq.Integer}
local Deal=shop.Reader
Deal:declare("amount",tq.Number | nil)
local alias=Deal:materialized_as{database="dwh",table="DEALS"}
alias.ID=Deal.id.key[1]
alias.AMOUNT=Deal.amount
dwh.ALIAS=alias
Deal:declare("country", tq.String | nil)
local geography = Deal:materialized_as{
    database="dwh", table="GEOGRAPHY", optional=true}
geography.ID = Deal.id.key[1]
geography.COUNTRY = Deal.country
dwh.GEOGRAPHY = geography

local report = Deal:materialized_as{
    database="dwh", table="REPORT", refresh={mode="incremental"}}
report.ID = Deal.id.key[1]
report.AMOUNT = Deal.amount
report.COUNTRY = Deal.country
dwh.REPORT = report

local selected = Deal:filter(Deal.id.key[1]:gt(0))
local child = selected:materialized_as{
    database="dwh", table="CHILD", refresh={mode="incremental"}}
child.ID = selected.id.key[1]
child.AMOUNT = selected.amount
child.COUNTRY = selected.country
dwh.CHILD = child
"#;
    let c = Case::new(&model);
    c.dwh
        .execute_batch(
            "CREATE TABLE GEOGRAPHY(ID INTEGER PRIMARY KEY, COUNTRY TEXT);
         INSERT INTO GEOGRAPHY VALUES (17,'GB'),(18,'ES');",
        )
        .unwrap();
    c.users(7..=12);
    c.ingest(1, false, BEFORE);
    assert_eq!(c.run("REPORT", &[]).plan.action, Action::Initial);
    let first = c.run("CHILD", &[]);
    assert_eq!(first.plan.action, Action::Initial);
    assert_eq!(first.position("REPORT"), 1);

    // The ordinary table has no journal. Removing its row should store
    // NULL without resumming or rereading every unrelated deal amount.
    c.dwh
        .execute_batch("DELETE FROM GEOGRAPHY WHERE ID=17")
        .unwrap();
    c.ingest(2, false, &[Deal(22, 11, Some(25), "paid")]);
    let result = c.run("REPORT", &[]);
    assert_eq!(result.plan.action, Action::Incremental);
    assert_eq!(result.plan.migration.backfill, ["COUNTRY"]);
    assert_eq!(result.plan.migration.missing_history.len(), 1);
    let (source, slots) = &result.plan.migration.missing_history[0];
    assert_eq!(source.table, "GEOGRAPHY");
    assert_eq!(slots, &["COUNTRY"]);
    let estimates = &result.plan.estimates;
    assert_eq!(estimates.incremental_rows, None);
    let partial = estimates.incremental.as_ref().unwrap();
    assert_eq!(partial.written_rows.max, None);
    assert_eq!(partial.compared_keys.max, None);
    assert_eq!(result.candidates(None), 0);
    assert_eq!(result.candidates(Some("AMOUNT")), 1);
    assert_eq!(result.candidates(Some("COUNTRY")), BEFORE.len() as u64);
    assert_eq!(result.receipt.counters.written, 2);
    assert_eq!(
        rows(
            &c.dwh,
            "SELECT ID,AMOUNT,COUNTRY FROM REPORT WHERE ID IN (17,18,22) ORDER BY ID"
        ),
        [
            vec![Integer(17), Real(100.), Value::Null],
            vec![Integer(18), Real(40.), Value::Text("ES".into())],
            vec![Integer(22), Real(25.), Value::Null],
        ]
    );
    assert_eq!(c.run("REPORT", &[]).plan.action, Action::Verify);

    // The change to GEOGRAPHY is now visible in REPORT's own journal.
    // Its hash remains in the pinned lineage without resetting CHILD.
    let child = c.run("CHILD", &[]);
    assert_eq!(child.plan.action, Action::Incremental);
    assert_eq!(child.position("REPORT"), result.receipt.publication.version);
    assert_eq!(
        child.receipt.publication.generation,
        first.receipt.publication.generation
    );
    assert!(child.plan.migration.backfill.is_empty());
    assert_eq!(child.receipt.counters.written, 2);
    assert!(child
        .receipt
        .ancestors
        .iter()
        .any(|p| p.address.table == "GEOGRAPHY"));
    assert_eq!(
        rows(&c.dwh, "SELECT ID,AMOUNT,COUNTRY FROM CHILD ORDER BY ID"),
        rows(&c.dwh, "SELECT ID,AMOUNT,COUNTRY FROM REPORT ORDER BY ID")
    );
    assert_eq!(c.run("CHILD", &[]).plan.action, Action::Verify);
}
