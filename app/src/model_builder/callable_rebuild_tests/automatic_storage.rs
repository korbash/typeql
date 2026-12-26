//! Run scoped requests over real published revisions. Fixtures have no Lua
//! return, so checking the model never implicitly checks the requested view.
use super::*;
use typeql_core::read_model::{
    CompiledProjection, ExplorerOutput, InventoryScope, SavedDisplayScope,
};
use typeql_core::{interrupt, CoreError, PublishedModel, ReadFailure};
use typeql_protocol::protocol::SavedAddress;

mod hidden_keys;
mod managed;
mod partition_keys;
mod qualified;
mod requirements;
mod tuple_keys;

const SCHEMA: &str = r#"
local n = tq.namespace('sales')
n.Deal = tq.dimension{key=tq.Integer}
local d = n.Deal:with_namespace(n)
d.identifier = d.id.key[1]
d:declare('amount', tq.Integer)
"#;

const STORAGE: &str = r#"
local d = tq.use('sales').Deal
local w = tq.namespace('warehouse')
local a = d:materialized_as{database='fixture', table='ARCHIVE'}
a.ID = a.id.key[1]
a.AMOUNT = a.amount
w.Archive = a
local b = d:materialized_as{database='fixture', table='RECENT', max_lag=tq.minutes(15)}
b.ID = b.id.key[1]
b.AMOUNT = b.amount
w.Recent = b
"#;

fn project(schema: &str, storage: &str) -> Project {
    let p = Project::new();
    p.write("schema.lua", Some(schema));
    p.write("storage.lua", Some(storage));
    p
}

fn build(p: &mut Project) -> PublishedModel {
    let builder = p.model();
    builder.wait(|| false).unwrap();
    builder.host.published().unwrap()
}

struct Reader {
    model: PublishedModel,
    path: String,
    cell: String,
}

impl Reader {
    fn open(p: &mut Project) -> Self {
        let model = build(p);
        let diagnostics = model.checked_diagnostics(None).unwrap();
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        let (_, _, deal) = model
            .names()
            .unwrap()
            .into_iter()
            .find(|(scope, name, _)| {
                scope == &InventoryScope::Namespace("sales".into()) && name == "Deal"
            })
            .unwrap();
        Self {
            model,
            path: crate::platform::normalized(&p.root.join("schema.lua")),
            cell: deal.cell.to_string(),
        }
    }

    fn request(&self, namespace: &str, max_lag: Option<u64>) -> ExplorerRequest {
        ExplorerRequest::Compile(DisplayRequest {
            selector: DisplayTarget::Name {
                saved: SavedAddress {
                    namespace: "sales".into(),
                    name: "Deal".into(),
                    domain: None,
                    cell: self.cell.clone(),
                },
            },
            scope: Some(SavedDisplayScope {
                path: Some(self.path.clone()),
                namespace: Some(namespace.into()),
                views: None,
            }),
            max_lag,
        })
    }

    fn compile(
        &self,
        namespace: &str,
        max_lag: Option<u64>,
    ) -> Result<Box<CompiledProjection>, CoreError> {
        let request = self.request(namespace, max_lag);
        let ExplorerOutput::Compiled(result) =
            interrupt::with_engine_work(|| self.model.explorer(request))?
        else {
            panic!("expected SQL")
        };
        Ok(result)
    }

    fn unavailable(&self, namespace: &str, lag: Option<u64>) {
        match self.compile(namespace, lag) {
            Err(CoreError::Invalid(_) | CoreError::Read(ReadFailure::SqlLowering { .. })) => {}
            Err(other) => panic!("unexpected failure: {other:?}"),
            Ok(result) => panic!(
                "unexpected SQL for {namespace} at {lag:?}: {}",
                result.query.sql
            ),
        }
    }

    fn sales(&self, lag: Option<u64>, table: &str) -> Value {
        let projection = self.compile("sales", lag).unwrap();
        // Install only the expected table. Reading a second table also fails.
        assert_eq!(
            rows(
                &projection,
                "amount",
                &format!(
                    "CREATE TABLE fixture.{table}(ID INTEGER, AMOUNT INTEGER);
                INSERT INTO fixture.{table} VALUES (2,11),(1,7);"
                )
            ),
            vec![(1, Some(7)), (2, Some(11))]
        );
        let inspection = json!(projection.inspection);
        json!([inspection["dimension"]["cell"], inspection["columns"]])
    }
}

fn rows(projection: &CompiledProjection, column: &str, setup: &str) -> Vec<(i64, Option<i64>)> {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("ATTACH ':memory:' AS fixture;").unwrap();
    db.execute_batch(setup).unwrap();
    let sql = crate::web::bind_sql(&json!(projection.query), &json!({"lim":"10"})).unwrap();
    let mut statement = db.prepare(&sql).unwrap_or_else(|e| panic!("{e}\n{sql}"));
    let mut rows = statement
        .query_map([], |row| Ok((row.get("identifier")?, row.get(column)?)))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    rows.sort_unstable();
    rows
}

#[test]
fn freshness_is_per_request_and_rechecked_when_only_physical_guarantees_change() {
    // At first only RECENT has a guarantee. Never assume a preference
    // between two eligible tables.
    let mut p = project(SCHEMA, STORAGE);
    let initial = Reader::open(&mut p);
    let columns = initial.sales(Some(900), "RECENT");
    initial.unavailable("sales", Some(899));
    assert_eq!(initial.sales(Some(900), "RECENT"), columns);
    let swapped = STORAGE
        .replace("'ARCHIVE'", "'ARCHIVE', max_lag=tq.minutes(0)")
        .replace("tq.minutes(15)", "tq.hours(1)");
    p.write("storage.lua", Some(&swapped));
    let current = Reader::open(&mut p);
    assert_eq!(current.sales(Some(900), "ARCHIVE"), columns);
    assert_eq!(current.sales(Some(0), "ARCHIVE"), columns);
    assert_eq!(initial.sales(Some(900), "RECENT"), columns);
    initial.unavailable("sales", Some(0));

    let moved = swapped
        .replace("ARCHIVE", "LIVE_ROWS")
        .replace("w.Archive", "w.Live");
    p.write("storage.lua", Some(&moved));
    let renamed = Reader::open(&mut p);
    assert_eq!(renamed.sales(Some(0), "LIVE_ROWS"), columns);
    assert_eq!(current.sales(Some(0), "ARCHIVE"), columns);
    drop((initial, current, renamed));
    p.restart();
    assert_eq!(Reader::open(&mut p).sales(Some(0), "LIVE_ROWS"), columns);
    p.write("storage.lua", None);
    Reader::open(&mut p).unavailable("sales", None);
    p.write("storage.lua", Some(STORAGE));
    assert_eq!(Reader::open(&mut p).sales(Some(900), "RECENT"), columns);
}

#[test]
fn local_storage_is_invisible_and_an_unknown_lag_only_allows_unbounded_requests() {
    let local = STORAGE.replace("w.Recent = b", "");
    let mut p = project(SCHEMA, &local);
    let reader = Reader::open(&mut p);
    let columns = reader.sales(None, "ARCHIVE");
    reader.unavailable("sales", Some(3600));
    assert_eq!(reader.sales(None, "ARCHIVE"), columns);
    p.write("storage.lua", Some(&local.replace("w.Archive = a", "")));
    Reader::open(&mut p).unavailable("sales", None);
}

fn requirement(p: &mut Project, body: &str) {
    p.write(
        "check.lua",
        Some(&format!(
            "local n=tq.use('sales')\nlocal w=tq.namespace('warehouse')\n{body}\n"
        )),
    );
}

fn rejected(p: &mut Project) {
    let errors = build(p).checked_diagnostics(None).unwrap();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors[0].to_string().contains("check.lua"), "{errors:?}");
}

#[test]
fn independent_checks_do_not_constrain_requests_or_borrow_unlisted_tables() {
    let tables = format!(
        "{STORAGE}\n{}",
        r#"
local keys = d:materialized_as{database='fixture', table='KEYS_ONLY'}
keys.ID = keys.id.key[1]
w.Keys = keys
"#
    );
    let mut p = project(SCHEMA, &tables);
    let valid = r#"
n.Deal:require_storage()
n.Deal:require_storage{from={w.Archive}}
n.Deal:require_storage{max_lag=tq.minutes(15)}
n.Deal:with_namespace(n:only{'identifier'}:rename{identifier='key'}):require_storage{from={w.Keys}}
"#;
    requirement(&mut p, valid);
    Reader::open(&mut p).sales(Some(900), "RECENT");
    // The declaration of the requirement has not changed. Its proof
    // must still observe a changed guarantee and its subsequent repair.
    p.write(
        "storage.lua",
        Some(&tables.replace("tq.minutes(15)", "tq.minutes(16)")),
    );
    rejected(&mut p);
    p.write("storage.lua", Some(&tables));
    Reader::open(&mut p).sales(Some(900), "RECENT");
    for invalid in [
        "n.Deal:require_storage{from={w.Keys}}",
        "n.Deal:require_storage{from={w.Archive}, max_lag=tq.hours(1)}",
        "n.Deal:require_storage{max_lag=tq.minutes(14)}",
    ] {
        requirement(&mut p, &format!("{valid}\n{invalid}"));
        rejected(&mut p);
    }
    requirement(&mut p, valid);
    Reader::open(&mut p).sales(Some(900), "RECENT");
}

#[test]
fn partial_coverage_is_a_valid_publication_but_cannot_enumerate_the_whole_set() {
    let mut p = project(
        SCHEMA,
        r#"
local d = tq.use('sales').Deal
local w = tq.namespace('warehouse')
local part = d:filter(d.amount:gt(0)):materialized_as{database='fixture',table='POSITIVE'}
part.ID = part.id.key[1]
part.AMOUNT = part.amount
w.Part = part
local extra = d:materialized_as{database='fixture',table='EXTRA', optional=true}
extra.ID = extra.id.key[1]
w.Extra = extra
"#,
    );
    Reader::open(&mut p).unavailable("sales", None);
    requirement(&mut p, "n.Deal:require_storage()");
    rejected(&mut p);
    requirement(
        &mut p,
        "n.Deal:with_namespace(n:only{'identifier'}):require_storage{from={w.Extra}}",
    );
    rejected(&mut p);
}

#[test]
fn optional_equations_apply_to_missing_rows_and_every_used_table_must_be_fresh() {
    let source = r#"
local d = tq.use('sales').Deal
local w = tq.namespace('warehouse')
local base = d:materialized_as{database='fixture', table='IDS', max_lag=tq.minutes(3)}
base.ID = base.id.key[1]
w.Ids = base
local extra = d:materialized_as{database='fixture', table='EXTRA', optional=true, max_lag=tq.minutes(5)}
local row = extra:row{AMOUNT=tq.Integer | nil}
extra.ID = extra.id.key[1]
extra[row.AMOUNT:coalesce(0)] = d.amount
w.Extra = extra
"#;
    let mut p = project(SCHEMA, source);
    requirement(&mut p, "n.Deal:require_storage{max_lag=tq.minutes(5)}");
    let reader = Reader::open(&mut p);
    let query = reader.compile("sales", Some(300)).unwrap();
    let data = "
        CREATE TABLE fixture.IDS(ID INTEGER);
        INSERT INTO fixture.IDS VALUES (1),(2),(3);
        CREATE TABLE fixture.EXTRA(ID INTEGER, AMOUNT INTEGER);
        INSERT INTO fixture.EXTRA VALUES (2,NULL),(1,9);";
    assert_eq!(
        rows(&query, "amount", data),
        vec![(1, Some(9)), (2, Some(0)), (3, Some(0))]
    );
    reader.unavailable("sales", Some(299));
    p.write("check.lua", None);
    p.write(
        "storage.lua",
        Some(&source.replace(", max_lag=tq.minutes(5)", "")),
    );
    let unknown = Reader::open(&mut p);
    assert_eq!(
        rows(&unknown.compile("sales", None).unwrap(), "amount", data),
        rows(&query, "amount", data)
    );
    unknown.unavailable("sales", Some(3600));
}

#[test]
fn reference_targets_participate_in_freshness_without_a_separate_requirement() {
    let schema = format!(
        "{SCHEMA}\n{}",
        r#"
n.User = tq.dimension{key=tq.Integer}
local u = n.User:with_namespace(n)
u:declare('rank', tq.Integer)
d:declare('buyer', n.User)
tq.use(n)
local report = n.Deal:with_namespace(tq.namespace('report'))
report.identifier = d.id.key[1]
report.score = d.buyer.rank
"#
    );
    let source = r#"
local n = tq.use('sales')
local w = tq.namespace('warehouse')
local u = n.User:materialized_as{database='fixture',table='PEOPLE',max_lag=tq.hours(1)}
u.ID = u.id.key[1]
u.BUYER_RANK = u.rank
w.People = u
local d = n.Deal:materialized_as{database='fixture', table='DEALS',max_lag=tq.minutes(5)}
d.ID = d.id.key[1]
d.BUYER = d.buyer.id.key[1]
d.AMOUNT = d.amount
w.Deals = d
"#;
    let mut p = project(&schema, source);
    requirement(
        &mut p,
        "n.Deal:require_storage{from={w.Deals}, max_lag=tq.hours(1)}",
    );
    let reader = Reader::open(&mut p);
    let query = reader.compile("report", Some(3600)).unwrap();
    assert_eq!(
        rows(
            &query,
            "score",
            "
        CREATE TABLE fixture.PEOPLE(ID INTEGER, BUYER_RANK INTEGER);
        INSERT INTO fixture.PEOPLE VALUES (10,6),(20,9);
        CREATE TABLE fixture.DEALS(ID INTEGER, BUYER INTEGER, AMOUNT INTEGER);
        INSERT INTO fixture.DEALS VALUES (1,20,11),(2,10,7),(3,10,5);"
        ),
        vec![(1, Some(9)), (2, Some(6)), (3, Some(6))]
    );
    reader.unavailable("report", Some(3599));
    requirement(
        &mut p,
        "n.Deal:require_storage{from={w.Deals}, max_lag=tq.minutes(59)}",
    );
    rejected(&mut p);
}

#[test]
fn a_stored_sum_can_serve_another_publication_but_not_a_different_measure() {
    let schema = format!(
        "{SCHEMA}\n{}",
        r#"
n.Sale = tq.dimension{key=tq.Integer}
local s = n.Sale:with_namespace(n)
s:declare('deal', n.Deal)
s:declare('price', tq.Integer)
d.total = s.price:sum{by=s.deal}
local report = n.Deal:with_namespace(tq.namespace('report'))
report.identifier = d.id.key[1]
report.score = s.price:sum{by=s.deal}
local other = n.Deal:with_namespace(tq.namespace('other'))
other.identifier = d.id.key[1]
other.score = s.price:max{by=s.deal}
"#
    );
    let mut p = project(
        &schema,
        r#"
local n = tq.use('sales')
local w = tq.namespace('warehouse')
local t = n.Deal:materialized_as{database='fixture', table='TOTALS', max_lag=tq.minutes(5)}
t.ID = t.id.key[1]
t.REVENUE = t.total
w.Revenue = t
"#,
    );
    let reader = Reader::open(&mut p);
    let query = reader.compile("report", Some(300)).unwrap();
    assert_eq!(
        rows(
            &query,
            "score",
            "
        CREATE TABLE fixture.TOTALS(ID INTEGER, REVENUE INTEGER);
        INSERT INTO fixture.TOTALS VALUES (1,12),(2,NULL);"
        ),
        vec![(1, Some(12)), (2, None)]
    );
    reader.unavailable("other", None);
    reader.unavailable("report", Some(299));
}

#[test]
fn independent_copies_of_filtered_branches_can_form_one_complete_partition() {
    let schema = format!("{SCHEMA}\nd:declare('paid', tq.Bool)");
    let mut p = project(
        &schema,
        r#"
local d = tq.use('sales').Deal
local w = tq.namespace('warehouse')
local function publish(name, paid, with_amount)
    local t = d:filter(d.paid:is(paid)):materialized_as{
        database='fixture', table=name, max_lag=tq.minutes(5)
    }
    t.ID = t.id.key[1]
    if with_amount then t.AMOUNT = t.amount end
    w[name] = t
end
publish('A1', true, false)
publish('A2', true, true)
publish('B1', false, false)
publish('B2', false, true)
"#,
    );
    requirement(
        &mut p,
        "n.Deal:with_namespace(n:only{'identifier','amount'}):require_storage()",
    );
    let reader = Reader::open(&mut p);
    // Only the second copy of each branch has the requested column.
    let query = reader.compile("sales", Some(300)).unwrap();
    assert_eq!(
        rows(
            &query,
            "amount",
            "CREATE TABLE fixture.A2(ID INTEGER, AMOUNT INTEGER);
             INSERT INTO fixture.A2 VALUES (1,7);
             CREATE TABLE fixture.B2(ID INTEGER, AMOUNT INTEGER);
             INSERT INTO fixture.B2 VALUES (2,11);"
        ),
        vec![(1, Some(7)), (2, Some(11))]
    );
    reader.unavailable("sales", Some(299));
}
