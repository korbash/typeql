//! Stable identity across physical history branches and incremental current().
use super::{fixture::Run, revisioned::producer, rows, Action, Case, Integer, Null};
use rusqlite::types::Value::Text;
use typeql_protocol::refresh::SingleRow;

fn family(id: &str, history_key: &str, current_key: &str, columns: &str) -> Case {
    let c = Case::empty(&format!(
        r#"
local n = tq.namespace("stock")
local db = tq.namespace("dwh")
tq.use(n)
tq.set_default_namespace(n)
local state = tq.history{{id={id}, revision=tq.Integer}}
local first, second = state(1), state(2)
first:declare("quantity", tq.Integer)
second:declare("quantity", tq.Integer)
n.History = tq.one_of{{second, state("deleted"), first}}
local H = n.History
local h = H:materialized_as{{
    database="dwh", table="STATES",
    changes={{input={{database="raw", table="ENTRIES"}}}}
}}
{history_key}
h.revision = H.revision
h.V = H.version
h.G = H.batch.generation
h.B = H.batch.batch_id
h.QTY = H.quantity
db.STATES = h

n.Current = H:current()
local C = n.Current
local t = C:materialized_as{{
    database="dwh", table="STOCK", refresh={{mode="incremental"}}
}}
{current_key}
t.V = C.version
t.QTY = C.quantity
db.STOCK = t
"#
    ));
    producer::registry(&c.raw);
    for (version, name) in [(0, "REMOVED"), (1, "FIRST_ROWS"), (2, "SECOND_ROWS")] {
        let payload = if version == 0 {
            ""
        } else {
            ", QTY INTEGER NOT NULL"
        };
        c.raw
            .execute_batch(&format!(
                "CREATE TABLE {name}(_batch_id INTEGER NOT NULL, {columns}
                 revision INTEGER NOT NULL{payload}) STRICT"
            ))
            .unwrap();
        c.register_schema("ENTRIES", version + 1, version, name, None);
    }
    c
}

fn stock() -> Case {
    // Both the raw columns and the equations put sku first. The ID layout
    // follows the canonical role order (shop, sku), even in diagnostics.
    family(
        "tq.product{sku=tq.Integer, shop=tq.String}",
        "h.ITEM = H.key.id.key.sku\nh.SITE = H.key.id.key.shop",
        "t.ITEM = C.id.key.sku\nt.SITE = C.id.key.shop",
        "ITEM INTEGER NOT NULL, SITE TEXT NOT NULL,",
    )
}

fn stage(c: &Case, batch: i64, statements: &str) {
    c.raw.execute_batch(statements).unwrap();
    producer::manifest(&c.raw, "ENTRIES", batch, false, &[0, 1, 2]);
}

fn ingest(c: &Case, batch: i64, statements: &str) -> Run {
    stage(c, batch, statements);
    let run = c.run("STATES", &[]);
    assert_eq!(run.position("ENTRIES"), batch as u64);
    run
}

#[test]
fn current_tracks_each_product_key_across_versions_deletions_and_late_rows() {
    let c = stock();
    let first = ingest(
        &c,
        1,
        "INSERT INTO FIRST_ROWS VALUES(1,7,'east',1,10),(1,8,'east',1,20);
         INSERT INTO SECOND_ROWS VALUES(1,7,'west',1,30);",
    );
    let definition = &first.plan.definition;
    assert_eq!(definition.history.as_ref().unwrap().key, ["SITE", "ITEM"]);
    assert_eq!(definition.key, ["SITE", "ITEM", "revision"]);
    c.run("STOCK", &[]);
    c.assert_rows(
        "STOCK",
        "SITE,ITEM,V,QTY",
        2,
        &[
            vec![Text("east".into()), Integer(7), Integer(1), Integer(10)],
            vec![Text("east".into()), Integer(8), Integer(1), Integer(20)],
            vec![Text("west".into()), Integer(7), Integer(2), Integer(30)],
        ],
    );

    ingest(
        &c,
        2,
        "INSERT INTO SECOND_ROWS VALUES(2,7,'east',5,11);
         INSERT INTO REMOVED VALUES(2,8,'east',5);
         INSERT INTO FIRST_ROWS VALUES(2,8,'west',5,40);",
    );
    let delta = c.run("STOCK", &[]);
    assert_eq!(delta.plan.action, Action::Incremental);
    let counters = &delta.receipt.counters;
    assert_eq!(
        (counters.inserted, counters.updated, counters.deleted),
        (1, 1, 1)
    );
    let check = || {
        c.assert_rows(
            "STOCK",
            "SITE,ITEM,V,QTY",
            2,
            &[
                vec![Text("east".into()), Integer(7), Integer(2), Integer(11)],
                vec![Text("west".into()), Integer(7), Integer(2), Integer(30)],
                vec![Text("west".into()), Integer(8), Integer(1), Integer(40)],
            ],
        )
    };
    check();
    let late = ingest(
        &c,
        3,
        "INSERT INTO FIRST_ROWS VALUES(3,7,'east',3,90),(3,8,'east',3,91);
         INSERT INTO REMOVED VALUES(3,8,'west',3);",
    );
    assert_eq!(late.receipt.counters.rows_after, 9);
    assert_eq!(
        rows(
            &c.dwh,
            "SELECT revision,V,QTY,B FROM STATES WHERE SITE='east' AND ITEM=8 ORDER BY revision"
        ),
        [
            vec![Integer(1), Integer(1), Integer(20), Integer(1)],
            vec![Integer(3), Integer(1), Integer(91), Integer(3)],
            vec![Integer(5), Null, Null, Integer(2)],
        ]
    );
    assert_eq!(c.run("STOCK", &[]).receipt.counters.written, 0);
    check();
}

#[test]
fn repeated_product_revision_rejects_the_whole_delivery_across_branches() {
    for bad in [
        "INSERT INTO SECOND_ROWS VALUES(2,7,'east',1,20)",
        "INSERT INTO REMOVED VALUES(2,7,'east',1)",
        "INSERT INTO SECOND_ROWS VALUES(2,7,'east',2,20);
         INSERT INTO REMOVED VALUES(2,7,'east',2)",
    ] {
        let c = stock();
        ingest(&c, 1, "INSERT INTO FIRST_ROWS VALUES(1,7,'east',1,10)");
        c.raw
            .execute_batch("INSERT INTO FIRST_ROWS VALUES(2,7,'west',1,30)")
            .unwrap();
        stage(&c, 2, bad);
        let before = rows(&c.dwh, "PRAGMA data_version");
        let error = c.reject("STATES", None);
        for witness in ["repeated history pair", r#"id=["east",7]"#, "new_batch=2"] {
            assert!(error.contains(witness), "{error}");
        }
        assert_eq!(before, rows(&c.dwh, "PRAGMA data_version"));
        assert_eq!(
            rows(&c.raw, "SELECT batch_id FROM BATCHES"),
            [vec![Integer(1)]]
        );
    }
}

#[test]
fn deleted_requires_each_product_slot_mapped_by_its_exact_name() {
    let c = stock();
    stage(
        &c,
        1,
        "INSERT INTO FIRST_ROWS VALUES(1,7,'east',1,10);
         INSERT INTO REMOVED VALUES(1,7,'east',2);",
    );
    // SQLite itself would resolve the lowercase spelling. Both malformed
    // mappings must fail before the live part of the batch can be admitted.
    for columns in [r#"{"ITEM":"ITEM"}"#, r#"{"ITEM":"ITEM","SITE":"site"}"#] {
        c.raw
            .execute("UPDATE SCHEMAS SET columns=? WHERE version=0", [columns])
            .unwrap();
        c.reject("STATES", None);
        assert!(rows(&c.raw, "SELECT batch_id FROM BATCHES").is_empty());
    }
    c.raw
        .execute(
            "UPDATE SCHEMAS SET columns=? WHERE version=0",
            [r#"{"ITEM":"ITEM","SITE":"SITE"}"#],
        )
        .unwrap();
    assert_eq!(c.run("STATES", &[]).receipt.counters.rows_after, 2);
}

#[test]
fn unit_history_has_one_stream_and_no_physical_id_column() {
    let c = family("tq.Unit", "", "", "");
    let first = ingest(&c, 1, "INSERT INTO FIRST_ROWS VALUES(1,1,10),(1,3,20)");
    let definition = &first.plan.definition;
    assert!(definition.history.as_ref().unwrap().key.is_empty());
    assert_eq!(definition.key, ["revision"]);
    let current = c.run("STOCK", &[]);
    assert!(current.plan.definition.key.is_empty());
    assert_eq!(
        current.plan.definition.single_row,
        Some(SingleRow::Optional)
    );
    c.assert_rows("STOCK", "V,QTY", 0, &[vec![Integer(1), Integer(20)]]);
    ingest(
        &c,
        2,
        "INSERT INTO REMOVED VALUES(2,5);
         INSERT INTO SECOND_ROWS VALUES(2,4,30)",
    );
    assert_eq!(c.run("STOCK", &[]).receipt.counters.deleted, 1);
    c.assert_rows("STOCK", "V,QTY", 0, &[]);
    ingest(&c, 3, "INSERT INTO SECOND_ROWS VALUES(3,6,40)");
    assert_eq!(c.run("STOCK", &[]).receipt.counters.inserted, 1);
    c.assert_rows("STOCK", "V,QTY", 0, &[vec![Integer(2), Integer(40)]]);
    stage(&c, 4, "INSERT INTO REMOVED VALUES(4,6)");
    let error = c.reject("STATES", None);
    assert!(
        error.contains("repeated history pair") && error.contains("id=[]"),
        "{error}"
    );
}

#[test]
fn shared_history_key_witnesses_a_known_object_before_its_first_delivery() {
    let c = Case::empty(
        r#"
local n=tq.namespace("yard")
local db=tq.namespace("dwh")
tq.use(n)
tq.set_default_namespace(n)
local function stored(h,name)
    local t=h:materialized_as{database="dwh",table=name.."_HISTORY",
        changes={input={database="raw",table=name}}}
    t.revision=h.revision
    t.V=h.version
    t.G=h.batch.generation
    t.B=h.batch.batch_id
    return t
end
local route=tq.history{id=tq.Integer,revision=tq.Integer}
n.Routes=tq.one_of{route(1),route("deleted")}
local a=stored(n.Routes,"ROUTES")
a.id=n.Routes.key.id.key[1]
db.ROUTES_HISTORY=a
n.Route=n.Routes:known()

local visit=tq.history{id=tq.product{route=tq.Integer,stop=tq.Integer},revision=tq.Integer}
local live=visit(1)
live:declare("route",n.Route)
n.Visits=tq.one_of{live,visit("deleted")}
local h=n.Visits
local t=stored(h,"VISITS")
local raw=t:row{R=tq.Integer}
t[raw.R]=h.route.id.key[1]
t.R=h.key.id.key.route
t.S=h.key.id.key.stop
db.VISITS_HISTORY=t

local p=n.Route
p.code=p:case{{p.latest:is(),0},{p.latest.version:is(),-1},default=p.latest.version}
local catalog=p:materialized_as{database="dwh",table="CATALOG",refresh={mode="full"}}
catalog.K=p.id.key[1]
catalog.CODE=p.code
db.CATALOG=catalog
"#,
    );
    producer::registry(&c.raw);
    for suffix in ["", "_DELETED"] {
        c.raw.execute_batch(&format!(
            "CREATE TABLE ROUTES{suffix}(_batch_id INTEGER NOT NULL, id INTEGER NOT NULL, revision INTEGER NOT NULL) STRICT;
             CREATE TABLE VISITS{suffix}(_batch_id INTEGER NOT NULL, R INTEGER NOT NULL, S INTEGER NOT NULL, revision INTEGER NOT NULL) STRICT;"
        )).unwrap();
    }
    c.raw
        .execute_batch(
            "INSERT INTO VISITS VALUES(1,7,10,1),(1,7,20,1);
         INSERT INTO VISITS_DELETED VALUES(1,8,90,3);",
        )
        .unwrap();
    c.publish("ROUTES", 1, false);
    c.publish("VISITS", 1, false);
    let verify = |code| {
        c.run("CATALOG", &[]);
        c.assert_rows("CATALOG", "K,CODE", 1, &[vec![Integer(7), Integer(code)]]);
    };
    verify(0);
    c.raw
        .execute_batch("INSERT INTO VISITS_DELETED VALUES(2,7,10,2),(2,7,20,2);")
        .unwrap();
    c.publish("VISITS", 2, false);
    verify(0);
    c.raw
        .execute_batch("INSERT INTO ROUTES VALUES(2,7,9);")
        .unwrap();
    c.publish("ROUTES", 2, false);
    verify(1);
    c.raw
        .execute_batch("INSERT INTO ROUTES_DELETED VALUES(3,7,10);")
        .unwrap();
    c.publish("ROUTES", 3, false);
    verify(-1);
}

/// known() reads every key witness, repeated across revisions, branches,
/// fields and sources. Grouping keeps exactly one row per key.
#[test]
fn known_keys_appear_once_across_revisions_fields_and_sources() {
    const ROUTES: &str = r#"
local n=tq.namespace("yard")
local db=tq.namespace("dwh")
tq.use(n)
tq.set_default_namespace(n)
local function stored(h,name)
    local t=h:materialized_as{database="dwh",table=name.."_HISTORY",
        changes={input={database="raw",table=name}}}
    t.revision=h.revision
    t.V=h.version
    t.G=h.batch.generation
    t.B=h.batch.batch_id
    t.id=h.key.id.key[1]
    return t
end
local route=tq.history{id=tq.Integer,revision=tq.Integer}
n.Routes=tq.one_of{route(1),route("deleted")}
db.ROUTES_HISTORY=stored(n.Routes,"ROUTES")
n.Route=n.Routes:known()
"#;
    const CATALOG: &str = r#"
local p=n.Route
local catalog=p:materialized_as{database="dwh",table="CATALOG",refresh={mode="full"}}
catalog.K=p.id.key[1]
db.CATALOG=catalog
"#;
    const VISITS: &str = r#"
local visit=tq.history{id=tq.Integer,revision=tq.Integer}
local live=visit(1)
live:declare("origin",n.Route)
live:declare("target",n.Route)
n.Visits=tq.one_of{live,visit("deleted")}
local h=n.Visits
local t=stored(h,"VISITS")
t.O=h.origin.id.key[1]
t.T=h.target.id.key[1]
db.VISITS_HISTORY=t
"#;
    let keys = |c: &Case, expected: &[i64]| {
        c.run("CATALOG", &[]);
        let expected = expected.iter().map(|k| vec![Integer(*k)]).collect::<Vec<_>>();
        c.assert_rows("CATALOG", "K", 1, &expected);
    };
    let tables = |c: &Case, name: &str, payload: &str| {
        c.raw
            .execute_batch(&format!(
                "CREATE TABLE {name}(_batch_id INTEGER NOT NULL, id INTEGER NOT NULL, revision INTEGER NOT NULL{payload}) STRICT;
                 CREATE TABLE {name}_DELETED(_batch_id INTEGER NOT NULL, id INTEGER NOT NULL, revision INTEGER NOT NULL) STRICT;"
            ))
            .unwrap();
    };

    // One source with one field: repeated revisions and a deletion.
    let single = Case::empty(&format!("{ROUTES}{CATALOG}"));
    producer::registry(&single.raw);
    tables(&single, "ROUTES", "");
    single
        .raw
        .execute_batch(
            "INSERT INTO ROUTES VALUES(1,7,1),(1,7,2),(1,8,1),(1,9,1);
             INSERT INTO ROUTES_DELETED VALUES(1,8,3);",
        )
        .unwrap();
    single.publish("ROUTES", 1, false);
    keys(&single, &[7, 8, 9]);

    // Several sources and fields with overlapping keys.
    let shared = Case::empty(&format!("{ROUTES}{VISITS}{CATALOG}"));
    producer::registry(&shared.raw);
    tables(&shared, "ROUTES", "");
    tables(&shared, "VISITS", ", O INTEGER NOT NULL, T INTEGER NOT NULL");
    shared
        .raw
        .execute_batch(
            "INSERT INTO ROUTES VALUES(1,7,1),(1,7,2);
             INSERT INTO VISITS VALUES(1,1,1,7,8),(1,1,2,8,7),(1,2,1,8,8),(1,3,1,9,7);
             INSERT INTO VISITS_DELETED VALUES(1,3,2);",
        )
        .unwrap();
    shared.publish("ROUTES", 1, false);
    shared.publish("VISITS", 1, false);
    keys(&shared, &[7, 8, 9]);
}
