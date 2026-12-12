//! Two returns share a saved formula. A compile must make its own source
//! decision even when another projection has already analysed the formula.
use super::*;
use typeql_core::read_model::{CompiledProjection, ExplorerOutput};
use typeql_core::{interrupt, CoreError, PublishedModel};

const SCHEMA: &str = r#"
local n = tq.namespace('sales')
n.User = tq.dimension()
n.User:with_namespace(n):declare('id', tq.Integer, {inverse=true})
n.Deal = tq.dimension()
local d = n.Deal:with_namespace(n)
d:declare('id', tq.Integer, {inverse=true})
d:declare('amount', tq.Integer)
d:declare('fee', tq.Integer | nil)
d:declare('buyer', n.User)
d:declare('seller', n.User)
"#;

const STORAGE: &str = r#"
local n = tq.use('sales')
local w = tq.namespace('warehouse')
local u = n.User:materialized_as{database='fixture', table='PEOPLE'}
u.ID = u.id
w.Users = u
local a = n.Deal:materialized_as{database='fixture', table='PRICES'}
a.ID = a.id
a.AMOUNT = a.amount
a.BUYER = a.buyer.id
a.SELLER = a.seller.id
w.Prices = a
local b = n.Deal:materialized_as{database='fixture', table='CHARGES'}
b.ID = b.id
b.FEE = b.fee
w.Charges = b
n.Deal:require_storage{from={w.Prices, w.Charges}}
"#;

const COMBINED: &str = r#"
local n = tq.use('sales')
local w = tq.namespace('warehouse')
local c = n.Deal:materialized_as{database='fixture', table='COMBINED'}
c.ID = c.id
c.AMOUNT = c.amount
c.FEE = c.fee
c.BUYER = c.buyer.id
c.SELLER = c.seller.id
"#;

fn view(name: &str, factor: i64, filter: &str) -> String {
    format!(
        r#"
local d = tq.use('sales').User
tq.use('metrics')
local out = d:with_namespace(tq.namespace('{name}'))
out.id = d.id
out.score = d.prefix * {factor}
return d{filter}:with_namespace(tq.namespace('{name}'))
"#
    )
}

fn fixture(depth: i64) -> Project {
    let p = Project::new();
    p.write("schema.lua", Some(SCHEMA));
    p.write("storage.lua", Some(STORAGE));
    p.write("combined.lua", Some(COMBINED));
    p.write(
        "prefix.lua",
        Some(&format!(
            r#"
local u = tq.use('sales').User
local d = tq.use('sales').Deal
local x = d.amount + d.fee
for i = 1, {depth} do x = x + i end
u:with_namespace(tq.namespace('metrics')).prefix = x:sum{{by=d.buyer}}
u:with_namespace(tq.namespace('metrics')).sold = x:sum{{by=d.seller}}
"#
        )),
    );
    p.write("a.lua", Some(&view("first", 2, "")));
    p.write("b.lua", Some(&view("second", 3, "")));
    p
}

struct Snapshot {
    root: PathBuf,
    model: PublishedModel,
}

impl Snapshot {
    fn new(project: &mut Project) -> Self {
        let root = project.root.clone();
        let builder = project.model();
        builder.wait(|| false).unwrap();
        assert_eq!(builder.diagnostics().unwrap(), json!([]));
        Self {
            root,
            model: builder.host.published().unwrap(),
        }
    }

    fn compile(&self, file: &str) -> Result<Box<CompiledProjection>, CoreError> {
        self.compile_with_lag(file, None)
    }

    fn compile_with_lag(
        &self,
        file: &str,
        max_lag: Option<u64>,
    ) -> Result<Box<CompiledProjection>, CoreError> {
        let path = crate::platform::normalized(&self.root.join(file));
        let request = ExplorerRequest::Compile(DisplayRequest {
            max_lag,
            selector: DisplayTarget::File { path },
            scope: None,
        });
        let ExplorerOutput::Compiled(projection) =
            interrupt::with_work_budget(|| self.model.explorer(request))?
        else {
            panic!("expected a compiled projection")
        };
        Ok(projection)
    }

    fn measure(&self, file: &str, phase: &str) -> (Value, WorkCounters) {
        let work = WorkCounters::with_cells();
        let _scope = work.enter();
        let projection = self.compile(file).unwrap();
        let cells = work.take_cells();
        assert_eq!(cells.evaluations, 0);
        let counts = [
            WorkKind::SqlTranslations,
            WorkKind::SqlDemandNodes,
            WorkKind::SqlTypeIdentities,
            WorkKind::SqlTypeRestrictions,
            WorkKind::SqlInternRequests,
            WorkKind::SqlNodes,
            WorkKind::SqlPlanSteps,
            WorkKind::SqlPrintedNodes,
        ]
        .map(|kind| work.count(kind));
        eprintln!("{phase} {file} translations/demand/types/restrictions/intern/nodes/plan/printed {counts:?}");
        eprintln!(
            "{phase} {file} depths/accesses/origins/groups {:?}, hits/stores {:?}, temporary {}",
            properties(&work),
            plans(&work),
            work.count(WorkKind::TemporaryEvaluations)
        );
        assert!(work.count(WorkKind::SqlPrintedNodes) > 0);
        (observe(&projection), work)
    }
}

fn properties(work: &WorkCounters) -> [u64; 4] {
    [
        WorkKind::StageDepths,
        WorkKind::CellAccesses,
        WorkKind::MetricOrigins,
        WorkKind::GroupRecipes,
    ]
    .map(|kind| work.count(kind))
}

fn plans(work: &WorkCounters) -> (u64, u64) {
    (
        work.count(WorkKind::SqlPlanHits),
        work.count(WorkKind::SqlPlanStores),
    )
}

fn assert_built(work: &WorkCounters) {
    assert_eq!(plans(work), (0, 1));
    assert!(work.count(WorkKind::SqlDemandNodes) > 0);
    assert!(work.count(WorkKind::SqlTranslations) > 0);
    assert!(work.count(WorkKind::SqlNodes) > 0);
}

fn assert_reprinted(work: &WorkCounters) {
    assert_eq!(plans(work), (1, 0));
    assert_eq!(work.count(WorkKind::SqlDemandNodes), 0);
    assert_eq!(work.count(WorkKind::SqlTranslations), 0);
    assert_eq!(work.count(WorkKind::SqlNodes), 0);
    assert_eq!(properties(work), [0; 4]);
    assert!(work.count(WorkKind::SqlPrintedNodes) > 0);
}

fn observe(projection: &CompiledProjection) -> Value {
    let query = &projection.query;
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("
        ATTACH ':memory:' AS fixture;
        CREATE TABLE fixture.PEOPLE(ID INTEGER);
        INSERT INTO fixture.PEOPLE VALUES (10),(20),(30);
        CREATE TABLE fixture.PRICES(ID INTEGER, AMOUNT INTEGER, BUYER INTEGER, SELLER INTEGER);
        INSERT INTO fixture.PRICES VALUES (1,8,10,20),(2,13,20,10),(3,7,10,20);
        CREATE TABLE fixture.CHARGES(ID INTEGER, FEE INTEGER);
        INSERT INTO fixture.CHARGES VALUES (3,NULL),(1,3),(2,2);
        CREATE TABLE fixture.COMBINED AS SELECT * FROM fixture.PRICES JOIN fixture.CHARGES USING(ID);
    ").unwrap();
    let sql = crate::web::bind_sql(&json!(query), &json!({"lim":"10"})).unwrap();
    let mut statement = db
        .prepare(&sql)
        .unwrap_or_else(|e| panic!("{e}\n{}", query.sql));
    let mut rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, i64>("id")?,
                row.get::<_, Option<i64>>("score")?,
            ))
        })
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    rows.sort_unstable();
    let inspection = json!(projection.inspection);
    let columns = inspection["columns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|column| {
            json!([
                column["name"],
                column["cell"],
                column["type"],
                column["nullable"]
            ])
        })
        .collect::<Vec<_>>();
    json!({"query":query,"columns":columns,"rows":rows})
}

impl Snapshot {
    fn read(&self, file: &str) -> Value {
        observe(&self.compile(file).unwrap())
    }

    fn assert_cold_and_repeat(&self, a: &Value, b: &Value) {
        let mut cold = Project::new();
        for file in [
            "schema.lua",
            "storage.lua",
            "combined.lua",
            "prefix.lua",
            "a.lua",
            "b.lua",
        ] {
            fs::copy(self.root.join(file), cold.root.join(file)).unwrap();
        }
        let fresh = Snapshot::new(&mut cold);
        // Reverse the order in a different store. Neither query can depend on
        // the other display being read first.
        for (file, expected) in [("b.lua", b), ("a.lua", a)] {
            assert_eq!(fresh.read(file), *expected, "cold {file}");
            assert_eq!(self.read(file), *expected, "repeat {file}");
        }
    }

    fn assert_choices(&self, file: &str, ordinary: &Value) {
        let listing = WorkCounters::listing_choices();
        let alternatives = {
            let _scope = listing.enter();
            let listed = self.compile(file).unwrap();
            assert_built(&listing);
            assert_eq!(listed.query.materializations.len(), 1);
            listed.query.materializations[0].alternatives
        };
        assert_eq!(alternatives, 2);
        let mut reads = BTreeSet::new();
        for choice in 0..alternatives {
            let work = WorkCounters::forcing_choice(choice);
            let _scope = work.enter();
            let projection = self.compile(file).unwrap();
            assert_built(&work);
            assert!(projection.query.materializations[0].forced);
            let forced = observe(&projection);
            assert_eq!(forced["rows"], ordinary["rows"]);
            assert_eq!(forced["columns"], ordinary["columns"]);
            reads.insert(is_combined(&forced));
        }
        assert_eq!(reads, BTreeSet::from([false, true]));
        let (again, work) = self.measure(file, "ordinary after forced");
        assert_reprinted(&work);
        assert_eq!(again, *ordinary);
    }
}

fn is_combined(result: &Value) -> bool {
    let sql = result["query"]["sql"].as_str().unwrap();
    let combined = sql.contains("COMBINED");
    assert_eq!(sql.contains("CHARGES"), !combined, "{sql}");
    assert_eq!(sql.contains("PRICES"), !combined, "{sql}");
    combined
}

#[test]
fn single_identity_group_translates_only_the_requested_choice() {
    let mut project = Project::new();
    project.write(
        "choices.lua",
        Some(
            r#"
local n = tq.namespace("items")
tq.set_default_namespace(n)
tq.use(n)
n.Item = tq.dimension()
local d = n.Item
d:declare("id", tq.Integer, {inverse=true})
d:declare("x", tq.Integer)
local w = tq.namespace("warehouse")
for i = 1, 8 do
    local name = "ITEMS_" .. i
    local t = d:materialized_as{database="fixture", table=name}
    t.ID = t.id
    t.X = t.x
    w[name] = t
end
return d:with_namespace(n:only{"x"})
"#,
        ),
    );
    let snapshot = Snapshot::new(&mut project);
    let compile = |work: WorkCounters| {
        let _scope = work.enter();
        let query = snapshot.compile("choices.lua").unwrap().query;
        let translations = work.count(WorkKind::SqlTranslations);
        assert!(translations > 0);
        (query, translations)
    };
    let (ordinary, once) = compile(WorkCounters::default());
    let (listing, translations) = compile(WorkCounters::listing_choices());
    assert_eq!(listing.sql, ordinary.sql);
    assert_eq!(translations, once);
    assert_eq!(listing.materializations[0].alternatives, 8);
    for index in [0, 3, 7] {
        let (choice, translations) = compile(WorkCounters::forcing_choice(index));
        assert_eq!(translations, once);
        assert_eq!(choice.materializations[0].alternatives, 8);
        assert!(
            choice.sql.contains(&format!("ITEMS_{}", index + 1)),
            "{}",
            choice.sql
        );
    }
}

#[test]
fn forced_choices_span_only_usable_identity_groups() {
    let mut project = Project::new();
    project.write(
        "choices.lua",
        Some(
            r#"
local n = tq.namespace("items")
tq.set_default_namespace(n)
tq.use(n)
n.Item = tq.dimension()
local d = n.Item
d:declare("a", tq.Integer, {inverse=true})
d:declare("b", tq.Integer, {inverse=true})
d:declare("c", tq.Integer, {inverse=true})
d:declare("x", tq.Integer)
local w = tq.namespace("warehouse")
local a = d:materialized_as{database="fixture", table="FIRST_KEY", max_lag=tq.minutes(1)}
a.ID = a.a
a.X = a.x
w.A = a
local duplicate = d:materialized_as{database="fixture", table="SAME_KEY"}
duplicate.ID = duplicate.a
duplicate.X = duplicate.x
w.A2 = duplicate
local b = d:materialized_as{database="fixture", table="SECOND_KEY", max_lag=tq.minutes(2)}
b.ID = b.b
b.X = b.x
w.B = b
local c = d:materialized_as{database="fixture", table="NO_VALUE", max_lag=tq.minutes(1)}
c.ID = c.c
w.C = c
return d:with_namespace(n:only{"x"})
"#,
        ),
    );
    let snapshot = Snapshot::new(&mut project);
    let compile = |limit, work: WorkCounters| {
        let _scope = work.enter();
        snapshot
            .compile_with_lag("choices.lua", limit)
            .unwrap()
            .query
    };
    for (limit, expected) in [
        (Some(120), vec!["FIRST_KEY", "SECOND_KEY"]),
        (None, vec!["FIRST_KEY", "SECOND_KEY", "SAME_KEY"]),
        (Some(60), vec!["FIRST_KEY"]),
    ] {
        let ordinary = compile(limit, WorkCounters::default());
        let listed = compile(limit, WorkCounters::listing_choices());
        assert_eq!(ordinary.sql, listed.sql);
        let count = listed
            .materializations
            .iter()
            .map(|m| m.alternatives)
            .product::<usize>();
        assert_eq!(count, expected.len(), "{:?}", listed.materializations);
        let mut selected = BTreeSet::new();
        for index in 0..count {
            let forced = compile(limit, WorkCounters::forcing_choice(index));
            assert!(!forced.sql.contains("NO_VALUE"), "{}", forced.sql);
            assert!(forced.materializations.iter().all(|m| m.forced));
            let reads = expected
                .iter()
                .copied()
                .filter(|name| forced.sql.contains(*name))
                .collect::<Vec<_>>();
            assert_eq!(reads.len(), 1, "{}", forced.sql);
            selected.insert(reads[0]);
            // Only the selected table exists. Different key values must
            // produce the same bag of x, including its duplicate.
            let db = rusqlite::Connection::open_in_memory().unwrap();
            let table = reads[0];
            let base = if table == "SECOND_KEY" { 100 } else { 1 };
            db.execute_batch(&format!(
                "ATTACH ':memory:' AS fixture;
                 CREATE TABLE fixture.{table}(ID INTEGER, X INTEGER);
                 INSERT INTO fixture.{table} VALUES ({base},7),({base}+1,7),({base}+2,9);"
            ))
            .unwrap();
            let mut statement = db.prepare(&forced.sql).unwrap();
            let mut values = statement
                .query_map([], |row| row.get::<_, i64>("x"))
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap();
            values.sort_unstable();
            assert_eq!(values, [7, 7, 9]);
        }
        assert_eq!(selected, expected.into_iter().collect());
        assert_eq!(compile(limit, WorkCounters::default()).sql, ordinary.sql);
    }
}

#[test]
fn shared_prefix() {
    let [(short, short_tails), (long, long_tails)] = [8, 16].map(|depth| {
        let mut project = fixture(depth);
        let original = Snapshot::new(&mut project);
        let (a, first) = original.measure("a.lua", "first");
        let (b, next) = original.measure("b.lua", "next");
        assert_built(&first);
        assert_built(&next);
        let delta = depth * (depth + 1) / 2;
        let expected = |factor: i64| {
            json!([
                [10, (11 + delta) * factor],
                [20, (15 + delta) * factor],
                [30, null]
            ])
        };
        assert_eq!(a["rows"], expected(2));
        assert_eq!(b["rows"], expected(3));
        original.assert_cold_and_repeat(&a, &b);

        project.write("b.lua", Some(&view("second", 4, "")));
        let edited = Snapshot::new(&mut project);
        let (b2, edit) = edited.measure("b.lua", "edit");
        assert_built(&edit);
        let (again, repeat) = edited.measure("a.lua", "repeat");
        assert_reprinted(&repeat);
        assert_eq!(again, a);
        assert_eq!(b2["rows"], expected(4));
        assert_ne!(b2["query"]["sql"], b["query"]["sql"]);
        edited.assert_cold_and_repeat(&a, &b2);
        assert_eq!(original.read("b.lua"), b);

        project.write("b.lua", Some(&view("second", 3, "")));
        let restored = Snapshot::new(&mut project);
        restored.assert_cold_and_repeat(&a, &b);
        drop((original, edited, restored));
        project.restart();
        let reopened = Snapshot::new(&mut project);
        assert_eq!(reopened.read("a.lua"), a);
        assert_eq!(reopened.read("b.lua"), b);
        for tail in [&next, &edit] {
            assert_eq!(tail.count(WorkKind::StageDepths), 0);
            assert!(tail.count(WorkKind::CellAccesses) < first.count(WorkKind::CellAccesses));
        }
        (first, [properties(&next), properties(&edit)])
    });
    // The longer aggregate needs more depth and scalar-access derivations on
    // A. B and its changed multiplier require new plans but only a fixed tail
    // of new properties. No bound on physical assembly or printing is implied.
    for kind in [WorkKind::StageDepths, WorkKind::CellAccesses] {
        assert!(long.count(kind) > short.count(kind));
    }
    assert_eq!(short_tails, long_tails);
}

#[test]
fn readers_recheck_roles_and_newly_published_sources() {
    let mut project = fixture(8);
    let initial = Snapshot::new(&mut project);
    let a = initial.read("a.lua");
    let b = initial.read("b.lua");
    assert!(!is_combined(&a) && !is_combined(&b));

    let filtered = view(
        "second",
        3,
        ":filter(d.id:gt(tq.Integer:parameter('lim', 'minimum ID')))",
    );
    project.write("b.lua", Some(&filtered));
    let subset = Snapshot::new(&mut project);
    let (by_buyer, filter_work) = subset.measure("b.lua", "filter");
    assert_built(&filter_work);
    assert_eq!(by_buyer["rows"], json!([[20, 153], [30, null]]));
    assert_eq!(by_buyer["query"]["parameters"][0]["name"], "lim");
    subset.assert_cold_and_repeat(&a, &by_buyer);

    project.write("b.lua", Some(&filtered.replace("d.prefix", "d.sold")));
    let changed = Snapshot::new(&mut project);
    let (by_seller, role_work) = changed.measure("b.lua", "role");
    assert_built(&role_work);
    assert!(role_work.count(WorkKind::StageDepths) > 0);
    assert!(!is_combined(&by_seller));
    assert_eq!(by_seller["rows"], json!([[20, 141], [30, null]]));
    changed.assert_cold_and_repeat(&a, &by_seller);

    // The local table becomes a candidate solely through publication.
    // The static requirement over Prices and Charges remains unchanged.
    project.write("combined.lua", Some(&format!("{COMBINED}w.Combined = c\n")));
    let admitted = Snapshot::new(&mut project);
    let cancel = Arc::new(AtomicBool::new(true));
    interrupt::install(cancel.clone());
    let cancelled = admitted.compile("a.lua");
    cancel.store(false, Ordering::Release);
    assert!(matches!(cancelled, Err(CoreError::Limit(message)) if message == interrupt::CANCELLED));

    let (wide_a, admit_a) = admitted.measure("a.lua", "admit");
    let (wide_b, admit_b) = admitted.measure("b.lua", "admit");
    assert_built(&admit_a);
    assert_built(&admit_b);
    for (file, wide, split) in [("a.lua", &wide_a, &a), ("b.lua", &wide_b, &by_seller)] {
        assert!(is_combined(wide));
        assert_eq!(wide["rows"], split["rows"]);
        assert_eq!(wide["columns"], split["columns"]);
        admitted.assert_choices(file, wide);
        assert_eq!(changed.read(file), *split);
    }
    admitted.assert_cold_and_repeat(&wide_a, &wide_b);

    project.write("combined.lua", Some(COMBINED));
    let revoked = Snapshot::new(&mut project);
    for (file, split) in [("a.lua", &a), ("b.lua", &by_seller)] {
        let (current, work) = revoked.measure(file, "revoke");
        assert_built(&work);
        assert_eq!(current, *split);
    }
    revoked.assert_cold_and_repeat(&a, &by_seller);
    assert_eq!(admitted.read("a.lua"), wide_a);
    assert_eq!(admitted.read("b.lua"), wide_b);
}
